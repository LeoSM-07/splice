// libmpv from Homebrew (`brew install mpv`); scripts/bundle-macos.sh copies it into the app.
fn main() {
    let prefix = std::env::var("MPV_PREFIX").unwrap_or_else(|_| "/opt/homebrew/opt/mpv".into());
    println!("cargo:rustc-link-search=native={prefix}/lib");
    println!("cargo:rerun-if-env-changed=MPV_PREFIX");
}
