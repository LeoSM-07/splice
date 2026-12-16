// libmpv from Homebrew (`brew install mpv`); scripts/bundle-macos.sh copies it into the app.
// Neither a browser nor the iOS build plays video yet: they link none of it.
fn main() {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os == "windows" {
        embed_windows_resource();
    }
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
    // Release build number (used by the Windows updater for display/comparison metadata).
    println!("cargo:rerun-if-env-changed=SPLICE_BUILD_NUMBER");
    let build_number = std::env::var("SPLICE_BUILD_NUMBER").unwrap_or_default();
    println!("cargo:rustc-env=SPLICE_BUILD_NUMBER={build_number}");
    // The window title dev builds show; the release title is a constant in `edition.rs`.
    println!("cargo:rustc-env=SPLICE_APP_TITLE=Splice Dev — {build}");
}

fn git(args: &[&str]) -> Option<String> {
    let out = std::process::Command::new("git").args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}



/// Windows: compile packaging/windows/<icon>.ico and a VERSIONINFO resource into the executable
/// via a generated .rc file. Only runs when the build target is Windows; macOS/iOS/web builds
/// never invoke rc.exe or touch this code path. Uses rc.exe from the Windows SDK that the MSVC
/// link already requires (or `RC`/`llvm-rc` if provided).
fn embed_windows_resource() {
    let manifest_dir = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default());
    let dev = std::env::var("SPLICE_EDITION").as_deref() == Ok("dev");
    println!("cargo:rerun-if-changed=packaging/windows/AppIcon.ico");
    println!("cargo:rerun-if-changed=packaging/windows/AppIcon-dev.ico");
    let (icon_rel, product) = if dev {
        ("packaging/windows/AppIcon-dev.ico", "Splice Dev")
    } else {
        ("packaging/windows/AppIcon.ico", "Splice")
    };
    let icon = manifest_dir.join(icon_rel);
    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".into());
    let numeric = version.split('-').next().unwrap_or("0.0.0");
    let mut parts = numeric.split('.').map(|p| p.parse::<u16>().unwrap_or(0));
    let (major, minor, patch) = (parts.next().unwrap_or(0), parts.next().unwrap_or(0), parts.next().unwrap_or(0));
    let icon_rc = icon.display().to_string().replace('\\', "\\\\");
    let rc = format!(
        "1 ICON \"{icon_rc}\"\n\
         1 VERSIONINFO\n\
         FILEVERSION {major},{minor},{patch},0\n\
         PRODUCTVERSION {major},{minor},{patch},0\n\
         FILEFLAGSMASK 0x3fL\n\
         FILEFLAGS 0x0L\n\
         FILEOS 0x40004L\n\
         FILETYPE 0x1L\n\
         FILESUBTYPE 0x0L\n\
         BEGIN\n\
           BLOCK \"StringFileInfo\"\n\
           BEGIN\n\
             BLOCK \"040904b0\"\n\
             BEGIN\n\
               VALUE \"CompanyName\", \"Splice\"\n\
               VALUE \"FileDescription\", \"{product}\"\n\
               VALUE \"FileVersion\", \"{version}\"\n\
               VALUE \"InternalName\", \"splice\"\n\
               VALUE \"OriginalFilename\", \"splice.exe\"\n\
               VALUE \"ProductName\", \"{product}\"\n\
               VALUE \"ProductVersion\", \"{version}\"\n\
             END\n\
           END\n\
           BLOCK \"VarFileInfo\"\n\
           BEGIN\n\
             VALUE \"Translation\", 0x409, 1200\n\
           END\n\
         END\n"
    );
    let out_dir = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap_or_default());
    let rc_path = out_dir.join("splice.rc");
    std::fs::write(&rc_path, rc).expect("write splice.rc");
    println!("cargo:rerun-if-changed={}", rc_path.display());
    let rc_exe = find_windows_rc().expect("Windows resource compiler rc.exe not found (set RC or install the Windows SDK)");
    let res_path = out_dir.join("splice.res");
    // Run in OUT_DIR with relative names: llvm-rc on a Unix host mistakes an absolute
    // "/..." input path for an option. rc.exe on Windows accepts relative paths too.
    let status = std::process::Command::new(&rc_exe)
        .current_dir(&out_dir)
        .arg("/nologo")
        .arg("/fo")
        .arg("splice.res")
        .arg("splice.rc")
        .status()
        .unwrap_or_else(|e| panic!("couldn't run {} ({e})", rc_exe.display()));
    if !status.success() {
        panic!("{} failed compiling {}", rc_exe.display(), rc_path.display());
    }
    println!("cargo:rustc-link-arg-bins={}", res_path.display());
}

fn find_windows_rc() -> Option<std::path::PathBuf> {
    use std::path::PathBuf;
    for var in [
        "RC_aarch64_pc_windows_msvc",
        "RC_aarch64-pc-windows-msvc",
        "RC_x86_64_pc_windows_msvc",
        "RC_x86_64-pc-windows-msvc",
        "RC",
    ] {
        if let Some(p) = std::env::var_os(var) {
            let p = PathBuf::from(p);
            if p.is_file() { return Some(p); }
        }
    }
    // rc.exe on PATH (e.g. a Developer Command Prompt).
    if let Ok(out) = std::process::Command::new("where").arg("rc.exe").output()
        && out.status.success()
        && let Some(line) = String::from_utf8_lossy(&out.stdout).lines().next()
    {
        let p = PathBuf::from(line.trim());
        if p.is_file() { return Some(p); }
    }
    // Windows Kits 10: <root>\bin\<version>\x64\rc.exe (WindowsSdkDir may already include \10\).
    let mut kit_roots: Vec<PathBuf> = Vec::new();
    if let Some(v) = std::env::var_os("WindowsSdkDir") {
        let root = PathBuf::from(v);
        if root.join("bin").is_dir() { kit_roots.push(root); }
        else if root.join("10").join("bin").is_dir() { kit_roots.push(root.join("10")); }
    }
    for var in ["ProgramFiles(x86)", "ProgramFiles"] {
        if let Some(v) = std::env::var_os(var) {
            let root = PathBuf::from(v).join("Windows Kits").join("10");
            if root.join("bin").is_dir() { kit_roots.push(root); }
        }
    }
    for root in kit_roots {
        let bin = root.join("bin");
        let Ok(entries) = std::fs::read_dir(&bin) else { continue };
        let mut versions: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        versions.sort();
        for version in versions.into_iter().rev() {
            for arch in ["x64", "arm64"] {
                let candidate = version.join(arch).join("rc.exe");
                if candidate.is_file() { return Some(candidate); }
            }
        }
    }
    for candidate in ["rc.exe", "llvm-rc.exe"] {
        if let Ok(out) = std::process::Command::new("where").arg(candidate).output()
            && out.status.success()
            && let Some(line) = String::from_utf8_lossy(&out.stdout).lines().next()
        {
            let p = PathBuf::from(line.trim());
            if p.is_file() { return Some(p); }
        }
    }
    None
}
