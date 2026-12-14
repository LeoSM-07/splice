// libmpv from Homebrew (`brew install mpv`); scripts/bundle-macos.sh copies it into the app.
// Neither a browser nor the iOS build plays video yet: they link none of it.
fn main() {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "ios" && std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() != Ok("wasm32") {
        let prefix = std::env::var("MPV_PREFIX").unwrap_or_else(|_| "/opt/homebrew/opt/mpv".into());
        println!("cargo:rustc-link-search=native={prefix}/lib");
        println!("cargo:rerun-if-env-changed=MPV_PREFIX");
    }

    // The running build's commit, for the updater's status line (a bundled app reads the same
    // stamp from Info.plist).
    if let Ok(out) = std::process::Command::new("git").args(["rev-parse", "--short", "HEAD"]).output()
        && out.status.success()
    {
        println!("cargo:rustc-env=SPLICE_GIT_COMMIT={}", String::from_utf8_lossy(&out.stdout).trim());
    }
}
