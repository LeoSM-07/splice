//! What the third-party notices dialog shows. Keep this accurate to what the running edition
//! actually ships: the desktop bundle carries libmpv and FFmpeg; the web build carries hls.js;
//! both carry Rune, Inter and the Rust crates. Direct dependency licences come from Cargo.

pub struct Entry {
    pub name: &'static str,
    pub url: Option<&'static str>,
    pub license: &'static str,
    pub detail: &'static str,
}

pub struct Section {
    pub title: &'static str,
    pub entries: Vec<Entry>,
}

pub fn sections() -> Vec<Section> {
    let mut out = Vec::new();

    #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
    out.push(Section {
        title: "Desktop playback",
        entries: vec![
            Entry {
                name: "libmpv", url: Some("https://mpv.io"),
                license: "GPL-2.0-or-later AND LGPL-2.1-or-later",
                detail: "Video and audio playback. Bundled by scripts/bundle-macos.sh with its Homebrew runtime libraries (libass, libplacebo, LuaJIT, rubberband, uchardet, zimg, mujs, libarchive, little-cms2 and libbluray), each under its own licence.",
            },
            Entry {
                name: "FFmpeg", url: Some("https://ffmpeg.org"),
                license: "GPL-3.0-or-later",
                detail: "Decoding, demuxing and filtering for libmpv. The bundle carries Homebrew's GPL-enabled build: libavcodec, libavformat, libavutil, libavfilter, libswresample and libswscale.",
            },
        ],
    });

    #[cfg(target_arch = "wasm32")]
    out.push(Section {
        title: "Web playback",
        entries: vec![Entry {
            name: "hls.js 1.6.15", url: Some("https://github.com/video-dev/hls.js"),
            license: "Apache-2.0",
            detail: "HLS playback in the web edition; vendored by scripts/web-build.sh.",
        }],
    });

    out.push(Section {
        title: "App framework",
        entries: vec![
            Entry {
                name: "Rune", url: Some("https://github.com/anomalyco/rune"),
                license: "MIT",
                detail: "The Rust-native UI framework and runtime. Copyright © 2026 Anomaly.",
            },
            Entry {
                name: "Inter", url: Some("https://github.com/rsms/inter"),
                license: "SIL OFL 1.1",
                detail: "UI typeface bundled with Rune's text stack. Copyright © 2016 The Inter Project Authors.",
            },
        ],
    });

    let mut crates = vec![
        Entry {
            name: "serde / serde_json", url: None,
            license: "MIT OR Apache-2.0",
            detail: "Serialization for API answers, profiles and saved state.",
        },
        Entry {
            name: "blake3", url: None,
            license: "CC0-1.0 OR Apache-2.0 OR Apache-2.0 WITH LLVM-exception",
            detail: "Image cache keys and content hashing.",
        },
        Entry {
            name: "blurhash", url: None,
            license: "Apache-2.0 OR MIT",
            detail: "Poster and still placeholders.",
        },
    ];
    #[cfg(not(target_arch = "wasm32"))]
    crates.extend([
        Entry {
            name: "ureq", url: None,
            license: "MIT OR Apache-2.0",
            detail: "HTTP client on the desktop.",
        },
        Entry {
            name: "ring", url: None,
            license: "Apache-2.0 AND ISC",
            detail: "Signature verification for app updates.",
        },
        Entry {
            name: "base64", url: None,
            license: "MIT OR Apache-2.0",
            detail: "Encoding helpers.",
        },
        Entry {
            name: "notify", url: None,
            license: "CC0-1.0",
            detail: "Watches the downloads folder on the desktop.",
        },
    ]);
    #[cfg(target_arch = "wasm32")]
    crates.extend([
        Entry {
            name: "wasm-bindgen / wasm-bindgen-futures", url: None,
            license: "MIT OR Apache-2.0",
            detail: "Browser bindings for the web edition.",
        },
        Entry {
            name: "js-sys / web-sys", url: None,
            license: "MIT OR Apache-2.0",
            detail: "Browser APIs for the web edition.",
        },
    ]);
    out.push(Section { title: "Rust crates", entries: crates });

    out.push(Section {
        title: "Trademarks",
        entries: vec![Entry {
            name: "Jellyfin", url: Some("https://jellyfin.org"),
            license: "Trademark",
            detail: "Jellyfin is a trademark of its respective owners. Splice is an independent client, not affiliated with or endorsed by the Jellyfin project.",
        }],
    });

    out
}
