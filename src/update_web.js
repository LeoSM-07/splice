// Update detection and reload for Splice (Web). Bundled by wasm-bindgen beside the app.
//
// The page checks /version.json (network-only, no-store) on load, on a timer and when it becomes
// visible again. When the deployed build differs from the running one, it makes the browser pick
// up the new service worker (which calls skipWaiting + clients.claim) and waits until the new
// worker controls the page before reporting the update to Rust. Rust then either reloads quietly
// when the app is idle, or shows the update toast while playback or a dirty form is in the way.

const BUILD = String(globalThis.__SPLICE_BUILD__ || '');
const VERSION = String(globalThis.__SPLICE_VERSION__ || '');
const VERSION_URL = '/version.json';
const CHECK_INTERVAL = 3 * 60 * 1000;
const RELOAD_GUARD = 'splice:update-reload';
const DISMISSED_KEY = 'splice:update-dismissed';

let ready = null;
let checking = false;
let lastCheck = 0;
let autoBlocked = null;

// If a reload was attempted for a build and this page is still the old one, do not reload again
// automatically for that build; the Rust side shows the toast instead, so there is no loop.
try {
    const pending = sessionStorage.getItem(RELOAD_GUARD);
    if (pending) {
        sessionStorage.removeItem(RELOAD_GUARD);
        if (pending !== BUILD) autoBlocked = pending;
    }
} catch (error) {}

function isDismissed(build) {
    try {
        return localStorage.getItem(DISMISSED_KEY) === build;
    } catch (error) {
        return false;
    }
}

function waitForController(before, timeoutMs) {
    return new Promise((resolve) => {
        const sw = navigator.serviceWorker;
        let settled = false;
        const finish = (ok) => {
            if (settled) return;
            settled = true;
            sw.removeEventListener('controllerchange', onChange);
            clearTimeout(timer);
            resolve(ok);
        };
        const onChange = () => {
            if (sw.controller && sw.controller !== before) finish(true);
        };
        const timer = setTimeout(() => finish(false), timeoutMs);
        sw.addEventListener('controllerchange', onChange);
        if (sw.controller && sw.controller !== before) finish(true);
    });
}

// Triggers a service-worker update check and waits until the new worker has precached its assets,
// activated (skipWaiting) and claimed this page. Without that, a reload could still be answered
// by the old worker's cached shell.
async function activateNewWorker() {
    if (!('serviceWorker' in navigator)) return true;
    const sw = navigator.serviceWorker;
    let reg = null;
    try {
        reg = await sw.getRegistration();
    } catch (error) {
        return true;
    }
    if (!reg) return true;
    const hadController = !!sw.controller;
    const changed = hadController ? waitForController(sw.controller, 45000) : null;
    try {
        await reg.update();
    } catch (error) {}
    if (reg.waiting) {
        try {
            reg.waiting.postMessage({ type: 'SKIP_WAITING' });
        } catch (error) {}
    }
    if (!hadController) return true;
    return changed ? await changed : true;
}

async function check() {
    if (!BUILD || checking) return;
    checking = true;
    lastCheck = Date.now();
    try {
        const res = await fetch(VERSION_URL, {
            cache: 'no-store',
            headers: { 'Cache-Control': 'no-cache' },
        });
        if (!res.ok) return;
        const info = await res.json();
        if (!info || typeof info.build !== 'string' || !info.build) return;
        if (info.build === BUILD) {
            ready = null;
            return;
        }
        if (ready && ready.build === info.build) return;
        const version = typeof info.version === 'string' && info.version ? info.version : VERSION;
        if (isDismissed(info.build)) {
            // Respect a dismissal for this version, but still let the next navigation pick up the
            // new worker in the background.
            try {
                const reg = await navigator.serviceWorker.getRegistration();
                if (reg) reg.update().catch(() => {});
            } catch (error) {}
            ready = { version, build: info.build };
            return;
        }
        const activated = await activateNewWorker();
        if (!activated) return;
        ready = { version, build: info.build };
    } catch (error) {
    } finally {
        checking = false;
    }
}

function start() {
    setTimeout(check, 1200);
    setInterval(check, CHECK_INTERVAL);
    document.addEventListener('visibilitychange', () => {
        if (!document.hidden) check();
    });
    window.addEventListener('focus', () => {
        if (Date.now() - lastCheck > 2000) check();
    });
    window.addEventListener('online', check);
}

if (BUILD) {
    if (document.readyState === 'loading') {
        document.addEventListener('DOMContentLoaded', start, { once: true });
    } else {
        start();
    }
}

export function updateReady() {
    if (!ready) return '';
    return JSON.stringify({
        version: ready.version,
        build: ready.build,
        blocked: ready.build === autoBlocked,
        dismissed: isDismissed(ready.build),
    });
}

export function updateReload() {
    const target = ready ? ready.build : '';
    try {
        if (target) sessionStorage.setItem(RELOAD_GUARD, target);
    } catch (error) {}
    location.reload();
}

export function updateDismiss(build) {
    const id = String(build || (ready && ready.build) || '');
    if (!id) return;
    try {
        localStorage.setItem(DISMISSED_KEY, id);
    } catch (error) {}
}

export function updateHidden() {
    return document.visibilityState === 'hidden' || !!document.hidden;
}
