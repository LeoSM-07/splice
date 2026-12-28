// Browser playback for Splice (Web).
//
// One detached <video> per play: direct plays get the original file's URL, transcoded streams get
// Jellyfin's HLS through hls.js (loaded lazily from a pinned CDN build) or Safari's native HLS.
// Every decoded frame is pushed into the player's Rune NativeSurface, so the canvas draws the
// video and the desktop player chrome sits over it, and the Rust side polls this module for the
// snapshot the chrome shows (time, duration, pause, volume, buffered range, errors).
//
// No tokens travel through here: the Rust side puts api_key= into every URL, since a media
// element cannot send an Authorization header.

// `scripts/web-build.sh` vendors the pinned hls.js light build beside the app in its
// content-hashed directory: same origin, no runtime CDN dependency, and a strict CSP needs no
// third-party script-src entry. Resolve it against the asset directory the page advertises
// (the snippet itself lives under /v/<hash>/snippets/, not beside app.js).
const ASSET_BASE = new URL(globalThis.__SPLICE_ASSET_BASE__ || './', document.baseURI).href;
const HLS_URL = new URL('hls.light.min.js', ASSET_BASE).href;

const players = new Map();
let nextId = 1;
let hlsPromise = null;

function ensureHls() {
    if (globalThis.Hls) return Promise.resolve(globalThis.Hls);
    if (hlsPromise) return hlsPromise;
    hlsPromise = new Promise((resolve, reject) => {
        const script = document.createElement('script');
        script.src = HLS_URL;
        script.async = true;
        script.onload = () => {
            if (globalThis.Hls) resolve(globalThis.Hls);
            else reject(new Error('hls.js loaded but exports no Hls'));
        };
        script.onerror = () => {
            hlsPromise = null;
            reject(new Error('hls.js could not be fetched'));
        };
        document.head.append(script);
    });
    return hlsPromise;
}

function mixedHint() {
    if (location.protocol !== 'https:') return '';
    return ' The page is served over HTTPS, so an http:// Jellyfin server is blocked as mixed content; use an https:// server address.';
}

function describeMediaError(p) {
    const v = p.video;
    const e = v.error;
    // The element's own error says more than a play() rejection ("no supported source" is
    // Chrome's generic text for a 404, a CORS block and a mixed-content block alike).
    if (!e) return p.error || '';
    switch (e.code) {
        case 1: return 'Playback was aborted.';
        case 2: return 'The video could not be loaded from the server. It may be unreachable, or the server may not allow cross-origin media.' + mixedHint();
        case 3: return 'The browser could not decode this video.';
        case 4: return 'This video is not playable in this browser: its format is unsupported, the server blocked the request, or the page is mixed content.' + mixedHint();
        default: return e.message || 'Playback failed.';
    }
}

// ── Labs audio modes: Web Audio on the <video> ───────────────────────────────────────
// Created lazily the first time a mode is switched on: routing a media element through a
// MediaElementAudioSourceNode takes its audio away from the default output, so an untouched
// player never builds a graph (and toggling both modes off rewires source → destination).
// Jellyfin answers with CORS headers and videoCreate sets crossOrigin="anonymous" (required
// anyway for the canvas surface), so the source isn't CORS-tainted.
function audioContextCtor() {
    return globalThis.AudioContext || globalThis.webkitAudioContext;
}

function ensureAudio(p) {
    if (p.audio) return p.audio;
    const Ctx = audioContextCtor();
    if (typeof Ctx !== 'function') return null;
    try {
        const ctx = new Ctx();
        const source = ctx.createMediaElementSource(p.video);
        // Night mode: compressor with a gentle makeup gain (+4 dB), mirroring the desktop's
        // acompressor settings (threshold -24 dB, ratio 4, 10 ms attack, 300 ms release).
        const comp = ctx.createDynamicsCompressor();
        comp.threshold.value = -24;
        comp.knee.value = 18;
        comp.ratio.value = 4;
        comp.attack.value = 0.010;
        comp.release.value = 0.300;
        const makeup = ctx.createGain();
        makeup.gain.value = Math.pow(10, 4 / 20);
        // Dialogue boost: slight low cut and +4 dB presence peak over the speech band.
        const hp = ctx.createBiquadFilter();
        hp.type = 'highpass';
        hp.frequency.value = 120;
        hp.Q.value = 0.707;
        const peak = ctx.createBiquadFilter();
        peak.type = 'peaking';
        peak.frequency.value = 2500;
        peak.Q.value = 0.7;
        peak.gain.value = 4;
        source.connect(ctx.destination);
        p.audio = { ctx, source, comp, makeup, hp, peak, night: false, dialogue: false };
        return p.audio;
    } catch (e) {
        // No Web Audio for this element: report the failure rather than silencing playback.
        return null;
    }
}

function setAudioModes(p, night, dialogue) {
    if (!night && !dialogue && !p.audio) return '';
    const a = ensureAudio(p);
    if (!a) return 'Audio modes are not available in this browser.';
    if (a.ctx.state === 'suspended') {
        const r = a.ctx.resume();
        if (r && typeof r.catch === 'function') r.catch(() => {});
    }
    a.night = !!night;
    a.dialogue = !!dialogue;
    for (const node of [a.source, a.comp, a.makeup, a.hp, a.peak]) {
        try { node.disconnect(); } catch (e) {}
    }
    let tail = a.source;
    if (a.night) {
        tail.connect(a.comp);
        a.comp.connect(a.makeup);
        tail = a.makeup;
    }
    if (a.dialogue) {
        tail.connect(a.hp);
        a.hp.connect(a.peak);
        tail = a.peak;
    }
    tail.connect(a.ctx.destination);
    return '';
}

function pushFrame(p) {
    if (!p || p.disposed) return;
    const v = p.video;
    if (v.readyState < 2 || !v.videoWidth || !v.videoHeight) return;
    try {
        globalThis.rune.surface(p.surfaceId).push(v);
    } catch (e) {
        // The surface may not be registered yet, or the app may have moved on; the next frame
        // tries again. A CORS-tainted frame would throw here too: the Rust error text explains.
    }
}

function pump(p) {
    if (!p || p.disposed) return;
    pushFrame(p);
    if (p.video.paused || p.video.ended) {
        p.pumping = false;
        return;
    }
    // One frame loop per video: begin(), the `playing` event and a resumed command all ask for
    // one, but only the first arms the callback.
    if (p.pumping) return;
    p.pumping = true;
    const again = () => {
        p.pumping = false;
        pump(p);
    };
    if (typeof p.video.requestVideoFrameCallback === 'function') {
        p.rvfc = p.video.requestVideoFrameCallback(again);
    } else {
        p.rvfc = requestAnimationFrame(again);
    }
}

function applyStart(p) {
    if (p.appliedStart || p.start <= 1) return;
    const v = p.video;
    const duration = v.duration;
    if (Number.isFinite(duration) && duration > 0 && p.start >= duration - 1) {
        p.appliedStart = true;
        return;
    }
    try {
        if (v.seekable && v.seekable.length) {
            const end = v.seekable.end(v.seekable.length - 1);
            if (p.start <= end + 1) {
                v.currentTime = p.start;
                p.appliedStart = true;
            }
        } else if (Number.isFinite(duration) && duration > p.start) {
            v.currentTime = p.start;
            p.appliedStart = true;
        }
    } catch (e) {
        // The stream may not have a seekable range yet; the retry below tries again.
    }
}

function begin(p) {
    if (p.disposed) return;
    const v = p.video;
    applyStart(p);
    // An HLS transcode's timeline and seekable range settle a little after metadata; keep
    // trying for a few seconds, then leave playback where the server started it.
    let tries = 0;
    const retry = () => {
        if (p.disposed || p.appliedStart || tries++ >= 12) return;
        applyStart(p);
        if (!p.appliedStart) setTimeout(retry, 400);
    };
    if (!p.appliedStart) setTimeout(retry, 300);
    const play = () => {
        let promise;
        try {
            promise = v.play();
        } catch (e) {
            p.error = String(e && e.message ? e.message : e);
            return;
        }
        if (promise && typeof promise.catch === 'function') {
            promise.catch((err) => {
                // A blocked autoplay is not an error: the chrome shows Play, and pressing it
                // (a user gesture) starts the stream.
                if (err && (err.name === 'NotAllowedError' || err.name === 'AbortError')) return;
                p.error = err && err.message ? err.message : String(err);
            });
        }
    };
    play();
    pump(p);
}

function clearHls(p) {
    if (!p.hls) return;
    try { p.hls.destroy(); } catch (e) {}
    p.hls = null;
}

function clampRate(value) {
    const rate = Number(value);
    if (!Number.isFinite(rate)) return null;
    return Math.min(4, Math.max(0.25, rate));
}

// The chosen playback speed is both the default rate and the current rate, so loading or
// retrying the media (video.load(), HLS recovery, a source reset) keeps it instead of falling
// back to 1x. Transient corrections (Watch Together) change only playbackRate via 'rate'.
function applyBaseRate(p) {
    const v = p.video;
    v.defaultPlaybackRate = p.baseRate;
    v.playbackRate = p.baseRate;
}

export function videoCreate(surfaceId) {
    const id = 'splice-video-' + nextId++;
    const video = document.createElement('video');
    // Set crossOrigin before any src so a cross-origin stream uploads to WebGPU/WebGL2 without
    // tainting; Jellyfin answers Access-Control-Allow-Origin: *.
    video.crossOrigin = 'anonymous';
    video.preload = 'auto';
    video.controls = false;
    video.playsInline = true;
    video.setAttribute('playsinline', '');
    const p = {
        id, surfaceId, video, hls: null, error: '', start: 0, appliedStart: false,
        disposed: false, rvfc: 0, pumping: false, mediaRecovered: false, baseRate: 1,
    };
    video.addEventListener('loadedmetadata', () => applyStart(p));
    video.addEventListener('loadeddata', () => pushFrame(p));
    video.addEventListener('seeked', () => { pushFrame(p); });
    // A resume after a pause re-arms the frame pump: the loop stops while paused.
    video.addEventListener('playing', () => {
        if (p.audio && p.audio.ctx.state === 'suspended') {
            const r = p.audio.ctx.resume();
            if (r && typeof r.catch === 'function') r.catch(() => {});
        }
        pump(p);
    });
    video.addEventListener('ended', () => pushFrame(p));
    video.addEventListener('error', () => { p.error = describeMediaError(p); });
    // Labs Picture in Picture: report enter/leave (including the browser's own close button)
    // back to Rust so the player screen and state stay in step.
    video.addEventListener('enterpictureinpicture', () => notifyPip(p.id, true));
    video.addEventListener('leavepictureinpicture', () => notifyPip(p.id, false));
    video.addEventListener('webkitpresentationmodechanged', () => {
        if (video.webkitPresentationMode === 'picture-in-picture') notifyPip(p.id, true);
        else notifyPip(p.id, false);
    });
    players.set(id, p);
    // Test hooks only: the automation mirror has no handle on a detached <video>, so an
    // automated browser can still read the element it is exercising.
    if (globalThis.RUNE_AUTOMATION) {
        globalThis.__spliceVideo = video;
        globalThis.__splicePlayer = p;
    }
    return id;
}

export function videoLoad(id, url, hls, start, baseRate) {
    const p = players.get(id);
    if (!p) return;
    p.url = url;
    p.start = Number(start) || 0;
    p.error = '';
    p.appliedStart = false;
    const rate = clampRate(baseRate);
    if (rate !== null) p.baseRate = rate;
    applyBaseRate(p);
    if (!hls) {
        p.video.src = url;
        p.video.load();
        applyBaseRate(p);
        begin(p);
        return;
    }
    const native = p.video.canPlayType('application/vnd.apple.mpegurl') || p.video.canPlayType('application/x-mpegURL');
    if (native) {
        p.video.src = url;
        p.video.load();
        applyBaseRate(p);
        begin(p);
        return;
    }
    ensureHls().then((Hls) => {
        if (p.disposed) return;
        if (!Hls.isSupported()) {
            p.error = 'This browser has no MediaSource support, so the server\'s HLS transcode cannot play. Safari plays HLS natively; Chrome, Edge and Firefox use hls.js.' + mixedHint();
            return;
        }
        const h = new Hls({ enableWorker: true, lowLatencyMode: false, backBufferLength: 30 });
        p.hls = h;
        h.on(Hls.Events.MANIFEST_PARSED, () => { if (!p.disposed) { applyBaseRate(p); begin(p); } });
        h.on(Hls.Events.ERROR, (_event, data) => {
            if (p.disposed || !data || !data.fatal) return;
            if (data.type === Hls.ErrorTypes.MEDIA_ERROR) {
                if (!p.mediaRecovered) {
                    p.mediaRecovered = true;
                    try { h.recoverMediaError(); return; } catch (e) {}
                }
                p.error = 'The browser could not decode the transcoded stream.';
            } else if (data.type === Hls.ErrorTypes.NETWORK_ERROR) {
                p.error = 'The stream could not be loaded from the server. It may be unreachable, or the server may not allow cross-origin media.' + mixedHint();
            } else {
                p.error = 'HLS playback failed (' + (data.details || data.type || 'unknown error') + ').';
            }
        });
        h.loadSource(url);
        h.attachMedia(p.video);
    }).catch((err) => {
        if (p.disposed) return;
        p.error = 'Could not load the HLS player beside the app (hls.light.min.js: ' + (err && err.message ? err.message : err) + '). A stale deploy or a content blocker may be missing it.';
    });
}

export function videoSnapshot(id) {
    const p = players.get(id);
    if (!p) return { error: 'The player went away.' };
    const v = p.video;
    let buffered = 0;
    try {
        for (let i = 0; i < v.buffered.length; i++) {
            const start = v.buffered.start(i);
            const end = v.buffered.end(i);
            if (start <= v.currentTime + 0.5 && end >= v.currentTime) {
                buffered = Math.max(buffered, end - v.currentTime);
            }
        }
    } catch (e) {}
    const duration = Number.isFinite(v.duration) && v.duration > 0 ? v.duration : 0;
    const time = Number.isFinite(v.currentTime) ? v.currentTime : 0;
    return {
        time,
        duration,
        paused: v.paused,
        volume: Math.round(v.volume * 100),
        muted: v.muted,
        rate: v.playbackRate,
        buffered,
        loaded: v.readyState >= 2 && v.videoWidth > 0,
        buffering: !v.paused && !v.ended && v.readyState < 3 && time > 0,
        ended: v.ended,
        width: v.videoWidth,
        height: v.videoHeight,
        hdr: false,
        error: describeMediaError(p),
    };
}

// Cheap live stats for the developer playback info overlay, sampled at most ~1/s while visible.
// Returns what the browser exposes: decoded frame size, measured fps, dropped frames, buffered
// seconds ahead, and a bitrate estimate from hls.js or Safari's decoded-byte counter.
export function videoInfo(id) {
    const p = players.get(id);
    if (!p) return null;
    const v = p.video;
    const now = performance.now();
    const prev = p.infoPrev;
    let dropped = 0;
    let total = 0;
    try {
        if (typeof v.getVideoPlaybackQuality === 'function') {
            const q = v.getVideoPlaybackQuality();
            dropped = q.droppedVideoFrames || 0;
            total = q.totalVideoFrames || 0;
        }
    } catch (e) {}
    let fps = p.infoFps || null;
    if (prev && now > prev.t) {
        const seconds = (now - prev.t) / 1000;
        if (seconds > 0.05 && total > prev.total) {
            fps = (total - prev.total) / seconds;
            p.infoFps = fps;
        }
    }
    let bitrate = null;
    if (p.hls) {
        try {
            const h = p.hls;
            const level = h.currentLevel >= 0 ? h.currentLevel : h.nextLoadLevel;
            const lvl = level >= 0 && h.levels ? h.levels[level] : null;
            if (lvl && lvl.bitrate > 0) bitrate = lvl.bitrate;
            else if (Number.isFinite(h.bandwidthEstimate) && h.bandwidthEstimate > 0) bitrate = h.bandwidthEstimate;
        } catch (e) {}
    } else if (Number.isFinite(v.webkitVideoDecodedByteCount) && prev && now > prev.t) {
        const seconds = (now - prev.t) / 1000;
        const delta = v.webkitVideoDecodedByteCount - prev.bytes;
        if (seconds > 0.05 && delta > 0) bitrate = (delta * 8) / seconds;
    }
    let buffered = 0;
    try {
        for (let i = 0; i < v.buffered.length; i++) {
            const start = v.buffered.start(i);
            const end = v.buffered.end(i);
            if (start <= v.currentTime + 0.5 && end >= v.currentTime) {
                buffered = Math.max(buffered, end - v.currentTime);
            }
        }
    } catch (e) {}
    p.infoPrev = {
        t: now,
        total,
        bytes: Number.isFinite(v.webkitVideoDecodedByteCount) ? v.webkitVideoDecodedByteCount : 0,
    };
    return {
        width: v.videoWidth || 0,
        height: v.videoHeight || 0,
        fps,
        bitrate,
        dropped,
        buffered,
    };
}

export function videoCommand(id, name, value) {
    const p = players.get(id);
    if (!p) return 'The player went away.';
    const v = p.video;
    try {
        switch (name) {
            case 'play': {
                const promise = v.play();
                if (promise && typeof promise.catch === 'function') {
                    promise.catch((err) => {
                        if (err && err.name !== 'NotAllowedError' && err.name !== 'AbortError') {
                            p.error = err && err.message ? err.message : String(err);
                        }
                    });
                }
                break;
            }
            case 'pause': v.pause(); break;
            case 'seek': {
                const at = Number(value);
                if (Number.isFinite(at)) v.currentTime = Math.max(0, at);
                break;
            }
            case 'base-rate': {
                const rate = clampRate(value);
                if (rate !== null) {
                    p.baseRate = rate;
                    v.defaultPlaybackRate = rate;
                    v.playbackRate = rate;
                }
                break;
            }
            case 'rate': {
                // Current-playback only (Watch Together corrections): never touch defaultPlaybackRate.
                const rate = clampRate(value);
                if (rate !== null) v.playbackRate = rate;
                break;
            }
            case 'volume': {
                const volume = Number(value) / 100;
                if (Number.isFinite(volume)) {
                    v.volume = Math.min(1, Math.max(0, volume));
                    if (volume > 0) v.muted = false;
                }
                break;
            }
            case 'mute': v.muted = value === '1' || value === 'true'; break;
            case 'pip': {
                const want = value === '1' || value === 'true' || value === 'enter';
                if (want) {
                    if (typeof v.requestPictureInPicture === 'function') {
                        const promise = v.requestPictureInPicture();
                        if (promise && typeof promise.catch === 'function') {
                            promise.catch((err) => {
                                console.warn('splice: picture in picture failed', err);
                            });
                        }
                    } else if (typeof v.webkitSetPresentationMode === 'function') {
                        v.webkitSetPresentationMode('picture-in-picture');
                    } else {
                        return 'Picture in Picture is not available in this browser.';
                    }
                } else if (document.pictureInPictureElement === v && typeof document.exitPictureInPicture === 'function') {
                    const promise = document.exitPictureInPicture();
                    if (promise && typeof promise.catch === 'function') promise.catch(() => {});
                } else if (typeof v.webkitSetPresentationMode === 'function') {
                    try { v.webkitSetPresentationMode('inline'); } catch (e) {}
                }
                break;
            }
            case 'audiomodes': {
                const parts = String(value).split(':');
                const night = parts[0] === '1' || parts[0] === 'true';
                const dialogue = parts[1] === '1' || parts[1] === 'true';
                const err = setAudioModes(p, night, dialogue);
                if (err) return err;
                break;
            }
            default: return 'Unknown player command: ' + name;
        }
    } catch (e) {
        return e && e.message ? e.message : String(e);
    }
    return '';
}

export function videoDispose(id) {
    const p = players.get(id);
    if (!p) return;
    p.disposed = true;
    players.delete(id);
    if (document.pictureInPictureElement === p.video && typeof document.exitPictureInPicture === 'function') {
        try {
            const promise = document.exitPictureInPicture();
            if (promise && typeof promise.catch === 'function') promise.catch(() => {});
        } catch (e) {}
    }
    if (p.rvfc) {
        try {
            if (typeof p.video.cancelVideoFrameCallback === 'function') p.video.cancelVideoFrameCallback(p.rvfc);
            else cancelAnimationFrame(p.rvfc);
        } catch (e) {}
        p.rvfc = 0;
    }
    clearHls(p);
    if (p.audio) {
        try { p.audio.ctx.close(); } catch (e) {}
        p.audio = null;
    }
    try {
        p.video.pause();
        p.video.removeAttribute('src');
        p.video.load();
    } catch (e) {}
}

/// What this browser can decode, for the PlaybackInfo device profile, and how the page is served
/// (mixed content). Called once per play from Rust.
export function videoCaps() {
    const video = document.createElement('video');
    const can = (type) => {
        try { return video.canPlayType(type) !== ''; } catch (e) { return false; }
    };
    const mse = (type) => {
        try { return typeof MediaSource !== 'undefined' && MediaSource.isTypeSupported(type); } catch (e) { return false; }
    };
    const h264 = 'video/mp4; codecs="avc1.42E01E"';
    const hlsNative = can('application/vnd.apple.mpegurl');
    return {
        h264: can(h264) || mse(h264),
        av1: can('video/mp4; codecs="av01.0.05M.08"') || mse('video/mp4; codecs="av01.0.05M.08"'),
        webm: mse('video/webm; codecs="vp9"') || can('video/webm; codecs="vp9"'),
        hevc: can('video/mp4; codecs="hvc1.1.6.L93.B0"') || mse('video/mp4; codecs="hvc1.1.6.L93.B0"'),
        hls: hlsNative || mse(h264),
        pageHttps: location.protocol === 'https:',
        audioModes: typeof audioContextCtor() === 'function',
    };
}

// ── Now Playing (Media Session API) and Screen Wake Lock ────────────────────────────────
//
// Rust pushes a small info object whenever playback state changes (not every frame) and a
// wake-lock request while video is actively playing. Hardware media keys and OS Now Playing
// controls call the action handlers, which route back into Rune's state through the app-handle
// hook installed by now_playing.rs, so pause/seek/next behave exactly like the in-app controls.

let mediaState = null;
let mediaCommandHook = null;
let pipEventHook = null;

export function pipSetHook(cb) {
    pipEventHook = cb;
}

function notifyPip(id, active) {
    if (typeof pipEventHook !== 'function') return;
    try { pipEventHook(id, !!active); } catch (e) {}
}
let wakeLock = null;
let wakeWanted = false;
let wakePending = false;

export function nowPlayingSetCommandHook(cb) {
    mediaCommandHook = cb;
}

function sendMediaCommand(name, value) {
    if (typeof mediaCommandHook !== 'function') return;
    try { mediaCommandHook(name, Number.isFinite(Number(value)) ? Number(value) : 0); } catch (e) {}
}

function installMediaSessionHandlers() {
    if (!('mediaSession' in navigator) || !navigator.mediaSession) return;
    const ms = navigator.mediaSession;
    const set = (action, handler) => {
        try { ms.setActionHandler(action, handler); } catch (e) {}
    };
    set('play', () => sendMediaCommand('play', 0));
    set('pause', () => sendMediaCommand('pause', 0));
    set('seekbackward', (details) => sendMediaCommand('seekbackward', (details && details.seekOffset) || (mediaState && mediaState.skipBack) || 10));
    set('seekforward', (details) => sendMediaCommand('seekforward', (details && details.seekOffset) || (mediaState && mediaState.skipForward) || 30));
    set('seekto', (details) => {
        if (details && Number.isFinite(details.seekTime)) sendMediaCommand('seekto', details.seekTime);
    });
    set('previoustrack', () => { if (!mediaState || mediaState.hasPrev) sendMediaCommand('previoustrack', 0); });
    set('nexttrack', () => { if (!mediaState || mediaState.hasNext) sendMediaCommand('nexttrack', 0); });
}

export function nowPlayingUpdate(json) {
    let info;
    try { info = JSON.parse(json); } catch (e) { return; }
    mediaState = info;
    if (!('mediaSession' in navigator) || !navigator.mediaSession) return;
    const ms = navigator.mediaSession;
    try {
        const artwork = info.artworkUrl ? [{ src: info.artworkUrl }] : [];
        ms.metadata = new MediaMetadata({
            title: info.title || '',
            artist: info.artist || '',
            album: info.album || '',
            artwork,
        });
    } catch (e) {
        // MediaMetadata may be unavailable in older browsers; the controls still work.
    }
    try {
        ms.playbackState = info.playing ? 'playing' : (info.paused || info.error ? 'paused' : 'none');
    } catch (e) {}
    try {
        if (Number.isFinite(info.duration) && info.duration > 0 && Number.isFinite(info.position)) {
            const position = Math.min(Math.max(info.position, 0), info.duration);
            const playbackRate = Number.isFinite(info.rate) && info.rate > 0 ? info.rate : 1;
            ms.setPositionState({ duration: info.duration, position, playbackRate });
        }
    } catch (e) {
        // setPositionState throws for non-finite values in some engines; ignore.
    }
}

export function nowPlayingClear() {
    mediaState = null;
    if (!('mediaSession' in navigator) || !navigator.mediaSession) return;
    const ms = navigator.mediaSession;
    try { ms.metadata = null; } catch (e) {}
    try { ms.playbackState = 'none'; } catch (e) {}
    try { ms.setPositionState(); } catch (e) {}
}

function requestWakeLock() {
    if (!wakeWanted || wakeLock || wakePending) return;
    if (!('wakeLock' in navigator) || !navigator.wakeLock) return;
    if (document.visibilityState !== 'visible') return;
    wakePending = true;
    try {
        navigator.wakeLock.request('screen').then((lock) => {
            wakePending = false;
            if (!wakeWanted) {
                try { lock.release(); } catch (e) {}
                return;
            }
            wakeLock = lock;
            lock.addEventListener('release', () => {
                if (wakeLock === lock) wakeLock = null;
            });
        }).catch((err) => {
            wakePending = false;
            if (globalThis.SPLICE_DEBUG) console.warn('splice: wake lock request failed', err);
        });
    } catch (e) {
        wakePending = false;
    }
}

export function nowPlayingWake(want) {
    wakeWanted = !!want;
    if (wakeWanted) {
        requestWakeLock();
    } else if (wakeLock) {
        const lock = wakeLock;
        wakeLock = null;
        try { lock.release(); } catch (e) {}
    }
}

document.addEventListener('visibilitychange', () => {
    if (document.visibilityState === 'visible' && wakeWanted) requestWakeLock();
});

installMediaSessionHandlers();
