//! The third-party notices shown in the About dialog and shipped with the app.
//!
//! `scripts/notices.py` generates one complete plain-text notice document per edition
//! from Cargo.lock, the actual crate sources, the pinned Homebrew native inventory and
//! the full licence texts. Each edition embeds only its own document (desktop includes
//! the bundled playback libraries; web includes hls.js; both include their crates) and
//! the exact same file ships in the bundle / web output.

use std::sync::OnceLock;

#[cfg(target_arch = "wasm32")]
pub const TEXT: &str = include_str!("../THIRD-PARTY-NOTICES.web.txt");
#[cfg(target_os = "ios")]
pub const TEXT: &str = include_str!("../THIRD-PARTY-NOTICES.ios.txt");
#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
pub const TEXT: &str = include_str!("../THIRD-PARTY-NOTICES.txt");

/// Where the web edition serves the same document as a plain text file.
#[cfg(target_arch = "wasm32")]
pub const WEB_NOTICES_URL: Option<&str> = Some("/third-party-notices.txt");
#[cfg(not(target_arch = "wasm32"))]
pub const WEB_NOTICES_URL: Option<&str> = None;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// A top-level section heading (`# ...`).
    Heading,
    /// A licence heading inside the full-texts section (`## ...`).
    Subheading,
    /// Body text, possibly several entries, kept as one layout block.
    Body,
}

pub struct Block {
    pub kind: Kind,
    pub text: String,
}

/// Split the notice document into a manageable number of text elements: headings on
/// their own, and consecutive body paragraphs merged into chunks of at most ~45 lines /
/// ~4 KB. Rune lays out each text element as a whole, so a few dozen small blocks keep
/// opening and scrolling the ~280 KB desktop document smooth.
pub fn blocks() -> &'static [Block] {
    static BLOCKS: OnceLock<Vec<Block>> = OnceLock::new();
    BLOCKS.get_or_init(|| {
        let mut out: Vec<Block> = Vec::new();
        let mut chunk = String::new();
        let mut chunk_lines = 0usize;
        let flush = |out: &mut Vec<Block>, chunk: &mut String, chunk_lines: &mut usize| {
            if !chunk.is_empty() {
                out.push(Block { kind: Kind::Body, text: std::mem::take(chunk) });
                *chunk_lines = 0;
            }
        };
        for paragraph in TEXT.split("\n\n") {
            let p = paragraph.trim_matches('\n');
            if p.is_empty() { continue; }
            if p.starts_with("## ") && !p.contains('\n') {
                flush(&mut out, &mut chunk, &mut chunk_lines);
                out.push(Block { kind: Kind::Subheading, text: p.to_owned() });
            } else if p.starts_with("# ") && !p.contains('\n') {
                flush(&mut out, &mut chunk, &mut chunk_lines);
                out.push(Block { kind: Kind::Heading, text: p.to_owned() });
            } else {
                let lines = p.lines().count();
                if !chunk.is_empty() && (chunk_lines + lines > 45 || chunk.len() + p.len() > 4000) {
                    flush(&mut out, &mut chunk, &mut chunk_lines);
                }
                if !chunk.is_empty() { chunk.push_str("\n\n"); }
                chunk.push_str(p);
                chunk_lines += lines;
            }
        }
        flush(&mut out, &mut chunk, &mut chunk_lines);
        out
    })
}
