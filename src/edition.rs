//! The build flavour: the published app, or the internal "Splice Dev" edition.
//!
//! The flavour is chosen at build time with `SPLICE_EDITION=dev` (turned into a `splice_dev`
//! cfg by `build.rs`, and read here through `cfg!`, so the same source tree builds either app). Dev builds get their own name, bundle identifier,
//! data directory and icon, show the branch and commit they came from, and never update
//! themselves: they exist to try a worktree's changes before they are merged.
//!
//! Release builds are unaffected: with no `SPLICE_EDITION` (or `SPLICE_EDITION=release`) every
//! constant here is what it always was.

/// True for the internal dev flavour.
pub const DEV: bool = cfg!(splice_dev);

/// What the app calls itself in the UI (the window titlebar, the sign-in card, the About panel's
/// bundle name).
pub const DISPLAY_NAME: &str = if DEV { "Splice Dev" } else { "Splice" };

/// The git branch and short commit this binary was built from, stamped by `build.rs`. These are
/// empty for a build made outside a git checkout.
pub const GIT_BRANCH: &str = match option_env!("SPLICE_GIT_BRANCH") {
    Some(branch) => branch,
    None => "",
};
pub const GIT_COMMIT: &str = match option_env!("SPLICE_GIT_COMMIT") {
    Some(commit) => commit,
    None => "",
};
/// `branch@commit`, with `-dirty` when the tree had uncommitted changes at build time.
pub const DEV_BUILD: &str = match option_env!("SPLICE_DEV_BUILD") {
    Some(build) => build,
    None => "",
};

/// The window title, which is also the name Jellyfin shows in its device list. Dev builds carry
/// the branch and commit so two windows from different worktrees are tellable apart.
#[cfg(target_arch = "wasm32")]
pub const APP_NAME: &str = if DEV { "Splice Dev (Web)" } else { "Splice (Web)" };
#[cfg(not(target_arch = "wasm32"))]
pub const APP_NAME: &str = if DEV {
    match option_env!("SPLICE_APP_TITLE") {
        Some(title) => title,
        None => "Splice Dev",
    }
} else {
    "Splice (Desktop)"
};

/// One line naming the build, for the About/What's New surfaces: `agent/dev-edition@51953e5`.
pub fn build_line() -> String {
    if DEV_BUILD.is_empty() {
        format!("{} {}", DISPLAY_NAME, env!("CARGO_PKG_VERSION"))
    } else {
        format!("{} {} · {}", DISPLAY_NAME, env!("CARGO_PKG_VERSION"), DEV_BUILD)
    }
}
