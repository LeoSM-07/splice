//! The third-party notices shown in the About dialog and shipped with the app.
//!
//! `scripts/notices.py` generates one complete plain-text notice document per edition
//! from Cargo.lock, the actual crate sources, the pinned native inventories (Homebrew
//! for macOS, the pinned libmpv-2.dll build for Windows) and the full licence texts.
//! Each edition embeds only its own document (macOS/Windows include the bundled playback
//! libraries; web includes hls.js; all include their crates) and the exact same file
//! ships in the bundle / web output.
//!
//! The dialog does not show the raw markdown-ish file: [`blocks`] parses it once into
//! structured headings, prose paragraphs, component entries, lists and verbatim licence
//! chunks so the UI can style each kind while keeping the shipped file readable.

use std::sync::OnceLock;

#[cfg(target_arch = "wasm32")]
pub const TEXT: &str = include_str!("../THIRD-PARTY-NOTICES.web.txt");
#[cfg(target_os = "ios")]
pub const TEXT: &str = include_str!("../THIRD-PARTY-NOTICES.ios.txt");
#[cfg(all(not(target_arch = "wasm32"), target_os = "windows"))]
pub const TEXT: &str = include_str!("../THIRD-PARTY-NOTICES.windows.txt");
#[cfg(all(not(target_arch = "wasm32"), not(target_os = "ios"), not(target_os = "windows")))]
pub const TEXT: &str = include_str!("../THIRD-PARTY-NOTICES.txt");

/// Where the web edition serves the same document as a plain text file.
#[cfg(target_arch = "wasm32")]
pub const WEB_NOTICES_URL: Option<&str> = Some("/third-party-notices.txt");
#[cfg(not(target_arch = "wasm32"))]
pub const WEB_NOTICES_URL: Option<&str> = None;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// A top-level section heading (`# ...`), stored without the marker.
    Heading,
    /// A licence heading inside the full-texts section (`## ...`), stored without the marker.
    Subheading,
    /// One reflowed body paragraph (no embedded blank lines).
    Prose,
    /// A component entry: `text` is the title line, then `\n`, then detail lines.
    Entry,
    /// The contents list: one `N. Item` per line.
    NumberedList,
    /// Bullet items from the source-availability section; lines starting with `- ` begin an item,
    /// following indented lines are its details.
    Bullets,
    /// Verbatim licence text chunk(s), paragraphs separated by a single blank line.
    Licence,
}

pub struct Block {
    pub kind: Kind,
    pub text: String,
}

/// Parse the embedded notice document into styled blocks once, lazily.
pub fn blocks() -> &'static [Block] {
    static BLOCKS: OnceLock<Vec<Block>> = OnceLock::new();
    BLOCKS.get_or_init(|| {
        let mut out: Vec<Block> = Vec::new();
        let mut in_licences = false;
        let mut licence_started = false;
        let mut licence_chunk = String::new();
        let mut licence_lines = 0usize;
        let mut licence_bytes = 0usize;

        fn flush_licence(out: &mut Vec<Block>, chunk: &mut String, lines: &mut usize, bytes: &mut usize) {
            if !chunk.is_empty() {
                out.push(Block { kind: Kind::Licence, text: std::mem::take(chunk) });
                *lines = 0;
                *bytes = 0;
            }
        }

        for raw in TEXT.split("\n\n") {
            let p = raw.trim_matches('\n');
            if p.trim().is_empty() { continue; }
            let first = p.lines().next().unwrap_or("").trim_end();

            if !in_licences {
                if !p.contains('\n') && first.starts_with("# ") {
                    let title = first.trim_start_matches('#').trim().to_owned();
                    if title == "Full licence texts" { in_licences = true; }
                    out.push(Block { kind: Kind::Heading, text: title });
                    continue;
                }
                if !p.contains('\n') && first.starts_with("## ") {
                    out.push(Block { kind: Kind::Subheading, text: first.trim_start_matches('#').trim().to_owned() });
                    continue;
                }
                let lines: Vec<&str> = p.lines().collect();
                if first.trim() == "Contents:" && lines.len() > 1 {
                    out.push(Block { kind: Kind::Prose, text: "Contents:".into() });
                    let items = lines[1..].iter().map(|l| l.trim()).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n");
                    out.push(Block { kind: Kind::NumberedList, text: items });
                    continue;
                }
                if lines.iter().any(|l| l.starts_with("  - ") || l.starts_with("- ")) {
                    let mut cleaned: Vec<&str> = Vec::new();
                    for l in lines {
                        let l = l.trim_end();
                        if let Some(rest) = l.strip_prefix("      ") {
                            cleaned.push(rest);
                        } else if let Some(rest) = l.strip_prefix("  ") {
                            cleaned.push(rest);
                        } else {
                            cleaned.push(l);
                        }
                    }
                    out.push(Block { kind: Kind::Bullets, text: cleaned.join("\n") });
                    continue;
                }
                if first.contains(" — ") && lines.len() > 1 && lines[1..].iter().all(|l| l.starts_with("  ")) {
                    let title = first.trim().to_owned();
                    let details = lines[1..].iter().map(|l| l.trim()).collect::<Vec<_>>().join("\n");
                    out.push(Block { kind: Kind::Entry, text: format!("{title}\n{details}") });
                    continue;
                }
                // Prose in the generated file is hard-wrapped at ~100 columns; let the UI reflow it.
                let prose = lines.iter().map(|l| l.trim()).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" ");
                out.push(Block { kind: Kind::Prose, text: prose });
            } else {
                // A generated licence heading (`## Title — ID, ID`) starts a new section. Internal
                // markdown-like lines inside a licence text (e.g. CDLA's `## 1. ...`) stay verbatim.
                if !p.contains('\n') && first.starts_with("## ") && first.contains(" — ") {
                    flush_licence(&mut out, &mut licence_chunk, &mut licence_lines, &mut licence_bytes);
                    licence_started = true;
                    out.push(Block { kind: Kind::Subheading, text: first.trim_start_matches('#').trim().to_owned() });
                    continue;
                }
                if !licence_started {
                    let prose = p.lines().map(|l| l.trim()).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" ");
                    out.push(Block { kind: Kind::Prose, text: prose });
                    continue;
                }
                let text = p.trim_end();
                let lines = text.lines().count();
                if !licence_chunk.is_empty()
                    && (licence_lines + lines > 45 || licence_bytes + text.len() > 3200)
                {
                    flush_licence(&mut out, &mut licence_chunk, &mut licence_lines, &mut licence_bytes);
                }
                if !licence_chunk.is_empty() { licence_chunk.push_str("\n\n"); }
                licence_chunk.push_str(text);
                licence_lines += lines;
                licence_bytes += text.len();
            }
        }
        flush_licence(&mut out, &mut licence_chunk, &mut licence_lines, &mut licence_bytes);
        out
    })
}
