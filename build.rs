// libmpv from Homebrew (`brew install mpv`); scripts/bundle-macos.sh copies it into the app.
// Neither a browser nor the iOS build plays video yet: they link none of it.
fn main() {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os == "windows" {
        // Windows imports `libmpv-2.dll` by name at link time (`raw-dylib` in `src/mpv/ffi.rs`), so
        // no import library is needed to build. MPV_PREFIX is optional: when set, its `bin`/`lib`
        // folder is added as a link search path for tools that expect one, and the packaging
        // script copies `libmpv-2.dll` from it next to `splice.exe`.
        println!("cargo:rerun-if-env-changed=MPV_PREFIX");
        if let Ok(prefix) = std::env::var("MPV_PREFIX") {
            println!("cargo:rustc-link-search=native={prefix}/bin");
            println!("cargo:rustc-link-search=native={prefix}/lib");
        }
    } else if target_os != "ios" && std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() != Ok("wasm32") {
        // libmpv from Homebrew (`brew install mpv`); scripts/bundle-macos.sh copies it into the app.
        let prefix = std::env::var("MPV_PREFIX").unwrap_or_else(|_| "/opt/homebrew/opt/mpv".into());
        println!("cargo:rustc-link-search=native={prefix}/lib");
        println!("cargo:rerun-if-env-changed=MPV_PREFIX");
    }

    if target_os == "ios" {
        // The device build links the Swift runtime overlay (`@rpath/libswiftCoreMedia.dylib`)
        // through one of the system frameworks. rustc adds no LC_RPATH of its own, so dyld stops
        // at "no LC_RPATH's found" and the app exits immediately after launch. Xcode-built apps
        // carry these two search paths; the Swift libraries themselves ship with iOS under
        // /usr/lib/swift. The simulator runs on macOS, which already finds them, so it never
        // needed this; the entries are harmless there and keep both builds identical.
        println!("cargo:rustc-link-arg-bins=-Wl,-rpath,@executable_path/Frameworks");
        println!("cargo:rustc-link-arg-bins=-Wl,-rpath,/usr/lib/swift");
    }

    // The edition is chosen at build time; changing it must rebuild even when no source changed.
    println!("cargo:rerun-if-env-changed=SPLICE_EDITION");
    println!("cargo:rustc-check-cfg=cfg(splice_dev)");
    if std::env::var("SPLICE_EDITION").as_deref() == Ok("dev") {
        println!("cargo:rustc-cfg=splice_dev");
    }
    // A new commit (or branch) changes the build stamp in the binary, so re-stamp on checkout.
    // In a linked worktree `.git` is a file, so watch the real git dir's HEAD and index.
    if let Some(gitdir) = git(&["rev-parse", "--absolute-git-dir"]) {
        println!("cargo:rerun-if-changed={gitdir}/HEAD");
        println!("cargo:rerun-if-changed={gitdir}/index");
        println!("cargo:rerun-if-changed={gitdir}/logs/HEAD");
    }

    let commit = git(&["rev-parse", "--short", "HEAD"]).unwrap_or_default();
    let mut branch = git(&["rev-parse", "--abbrev-ref", "HEAD"]).unwrap_or_default();
    if branch == "HEAD" {
        // A detached checkout (CI) has no branch name; the commit is still the identity.
        branch = git(&["rev-parse", "--short", "HEAD"]).unwrap_or_else(|| "detached".into());
    }
    let dirty = git(&["status", "--porcelain"]).is_some_and(|out| !out.trim().is_empty());
    let mut build = format!("{branch}@{commit}");
    if dirty {
        build.push_str("-dirty");
    }

    if !commit.is_empty() {
        println!("cargo:rustc-env=SPLICE_GIT_COMMIT={commit}");
    }
    if !branch.is_empty() {
        println!("cargo:rustc-env=SPLICE_GIT_BRANCH={branch}");
    }
    println!("cargo:rustc-env=SPLICE_DEV_BUILD={build}");
    // The window title dev builds show; the release title is a constant in `edition.rs`.
    println!("cargo:rustc-env=SPLICE_APP_TITLE=Splice Dev — {build}");
}

fn git(args: &[&str]) -> Option<String> {
    let out = std::process::Command::new("git").args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}
