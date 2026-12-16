//! The desktop/iOS support directory, moved into the shared core as an injected storage root.
//! The existing directory layout, legacy migration and dev-edition seeding stay in the Rune
//! shell so desktop installs keep their data; the core itself only sees the resulting path.

#[cfg(not(target_arch = "wasm32"))]
use std::path::{Path, PathBuf};

/// The pre-rename support directory, moved on first use so installs keep their data.
const LEGACY_SUPPORT_DIR: &str = "playa-rune";

/// The published app's support directory.
const SUPPORT_DIR: &str = "Splice";

/// The dev build's support directory. A dev build must never write to the release app's data.
const DEV_SUPPORT_DIR: &str = "Splice Dev";

/// The app's support directory (`SPLICE_HOME` overrides it).
/// An install from before the rename is moved into place on first use. A dev build gets its own
/// directory, seeded from the release app's `profiles.json` the first time it launches so the
/// person stays signed in; downloads and caches are not copied. Unused on the web, where `store`
/// keeps the same blobs in `localStorage`.
#[cfg(not(target_arch = "wasm32"))]
pub fn support_dir() -> PathBuf {
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        if let Some(dir) = std::env::var_os("SPLICE_HOME") {
            return PathBuf::from(dir);
        }
        #[cfg(target_os = "windows")]
        let support = {
            // `%APPDATA%` (Roaming AppData). Fall back to `<profile>\AppData\Roaming` when it is
            // unset, rather than to a relative path in the working directory.
            let roaming = std::env::var_os("APPDATA")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .or_else(|| {
                    let home = std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()).map(PathBuf::from)
                        .or_else(|| {
                            let mut drive = std::env::var_os("HOMEDRIVE").filter(|v| !v.is_empty())?;
                            drive.push(std::env::var_os("HOMEPATH").filter(|v| !v.is_empty())?);
                            Some(PathBuf::from(drive))
                        })?;
                    Some(home.join("AppData").join("Roaming"))
                });
            roaming.unwrap_or_else(|| PathBuf::from("."))
        };
        #[cfg(not(target_os = "windows"))]
        let support = PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
            .join("Library/Application Support");
        let dir = if crate::edition::DEV {
            let dir = support.join(DEV_SUPPORT_DIR);
            seed_dev_dir(&support.join(SUPPORT_DIR), &dir);
            dir
        } else {
            let dir = support.join(SUPPORT_DIR);
            migrate_dir(&support.join(LEGACY_SUPPORT_DIR), &dir);
            dir
        };
        dir
    }).clone()
}

/// Injects the shell's product name and storage root into the shared core. Idempotent; called
/// before the app or its headless scenes touch the API/cache.
pub fn init() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        splice_core::config::set_app_name(crate::APP_NAME);
        #[cfg(not(target_arch = "wasm32"))]
        splice_core::paths::set_storage_root(support_dir());
    });
}

/// First launch of a dev build: copy the files that keep the person signed in from the release
/// app's directory into the dev one. Only `profiles.json` (and the legacy `session.json`) is
/// copied; downloads, caches and image blobs stay behind, where they belong. An existing dev
/// directory is never touched, so a dev build can't be reset by launching an older one.
#[cfg(not(target_arch = "wasm32"))]
fn seed_dev_dir(release: &Path, dev: &Path) {
    if dev.exists() { return; }
    for name in ["profiles.json", "session.json"] {
        let Ok(bytes) = std::fs::read(release.join(name)) else { continue };
        if std::fs::create_dir_all(dev).is_err() { return; }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(dev, std::fs::Permissions::from_mode(0o700));
        }
        let dst = dev.join(name);
        if std::fs::write(&dst, bytes).is_ok() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&dst, std::fs::Permissions::from_mode(0o600));
            }
        }
    }
}

/// Moves the pre-rename support directory into place, or copies what the new one doesn't have
/// when a move isn't possible (or the new directory already exists).
#[cfg(not(target_arch = "wasm32"))]
fn migrate_dir(old: &Path, new: &Path) {
    if !old.is_dir() { return; }
    if let Some(parent) = new.parent() { let _ = std::fs::create_dir_all(parent); }
    if std::fs::rename(old, new).is_ok() { return; }
    copy_missing(old, new);
}

#[cfg(not(target_arch = "wasm32"))]
fn copy_missing(from: &Path, to: &Path) {
    let Ok(entries) = std::fs::read_dir(from) else { return };
    let _ = std::fs::create_dir_all(to);
    for entry in entries.flatten() {
        let src = entry.path();
        let dst = to.join(entry.file_name());
        match entry.file_type() {
            Ok(t) if t.is_dir() => copy_missing(&src, &dst),
            Ok(t) if t.is_file() && !dst.exists() => { let _ = std::fs::copy(&src, &dst); }
            _ => {}
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("splice-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn the_old_support_directory_moves_or_merges() {
        let root = scratch("migrate");
        let old = root.join(LEGACY_SUPPORT_DIR);
        let new = root.join("Splice");
        std::fs::create_dir_all(old.join("cache")).unwrap();
        std::fs::write(old.join("profiles.json"), b"old").unwrap();
        std::fs::write(old.join("cache").join("entry"), b"cache").unwrap();

        migrate_dir(&old, &new);
        assert!(!old.exists());
        assert_eq!(std::fs::read(new.join("profiles.json")).unwrap(), b"old");
        assert_eq!(std::fs::read(new.join("cache").join("entry")).unwrap(), b"cache");

        // A new directory that already exists keeps its files and gains the old ones it lacks.
        let old = root.join(format!("{LEGACY_SUPPORT_DIR}-2"));
        let new = root.join("Splice-2");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("profiles.json"), b"old").unwrap();
        std::fs::write(old.join("downloads"), b"media").unwrap();
        std::fs::create_dir_all(&new).unwrap();
        std::fs::write(new.join("profiles.json"), b"new").unwrap();

        migrate_dir(&old, &new);
        assert_eq!(std::fs::read(new.join("profiles.json")).unwrap(), b"new");
        assert_eq!(std::fs::read(new.join("downloads")).unwrap(), b"media");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_dev_directory_is_seeded_with_the_sign_in_only() {
        let root = scratch("dev-seed");
        let release = root.join(SUPPORT_DIR);
        let dev = root.join(DEV_SUPPORT_DIR);
        std::fs::create_dir_all(release.join("downloads")).unwrap();
        std::fs::create_dir_all(release.join("images")).unwrap();
        std::fs::write(release.join("profiles.json"), b"profiles").unwrap();
        std::fs::write(release.join("session.json"), b"session").unwrap();
        std::fs::write(release.join("downloads").join("film.mkv"), b"media").unwrap();
        std::fs::write(release.join("images").join("poster"), b"image").unwrap();

        seed_dev_dir(&release, &dev);
        assert_eq!(std::fs::read(dev.join("profiles.json")).unwrap(), b"profiles");
        assert_eq!(std::fs::read(dev.join("session.json")).unwrap(), b"session");
        assert!(!dev.join("downloads").exists(), "downloads must not be copied");
        assert!(!dev.join("images").exists(), "caches must not be copied");

        // A dev directory that exists is left alone, even if the release app signs in later.
        std::fs::write(release.join("profiles.json"), b"newer").unwrap();
        seed_dev_dir(&release, &dev);
        assert_eq!(std::fs::read(dev.join("profiles.json")).unwrap(), b"profiles");
        let _ = std::fs::remove_dir_all(&root);
    }
}
