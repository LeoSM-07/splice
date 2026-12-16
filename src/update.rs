//! Updates through GitHub Releases.
//!
//! A release publishes `latest.json`, a detached `latest.json.sig`, an `appcast.xml` for
//! Sparkle-compatible clients, and the app's `.zip`/`.dmg`. `latest.json` names the release, its
//! notes, and one archive per target with the archive's size and SHA-256. The signature is
//! Ed25519 over the exact bytes of `latest.json`, made by a key that exists only in the release
//! workflow's protected environment; the public half is stamped into the app's `Info.plist`
//! (`SpliceUpdatePublicKey`). A compromised release asset therefore cannot become an update:
//! neither a swapped manifest nor a swapped archive passes both this check and the Developer ID
//! check the downloader does before swapping the bundle in.
//!
//! Updates stay off until a feed is configured: `SPLICE_UPDATE_FEED` at runtime (or
//! `SpliceUpdateFeed` in `Info.plist`), plus `SPLICE_UPDATE_PUBKEY`/`SpliceUpdatePublicKey`.
//! `SPLICE_UPDATE_CHANNEL` (default `stable`) must match the manifest's channel.
//!
//! The updater: fetch, verify, compare, download, verify the downloaded bundle, stage it beside
//! the install, then swap and relaunch from a small detached helper (`scripts/install-update.sh`)
//! once this process exits. Every step before the swap fails closed and leaves the running app
//! untouched; a read-only or translocated copy is refused with a message that says where to move
//! the app.
//!
//! The feed is checked manually by [`check`] (the palette's "Check for Updates…" row and Settings ›
//! Updates), and on every launch by [`auto_launch`] when the persisted "Update automatically"
//! preference is on. Both share the download/verify/stage worker. A manual check replaces the app
//! immediately when nothing is playing or downloading; an automatic one stages the update, offers
//! a Restart toast once the player is closed, and applies the staged copy on the next launch
//! before any window is created ([`apply_staged_on_launch`]).

use base64::Engine as _;
use ring::{digest, signature};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::State;
use rune::Tx;

/// The detached swap-and-relaunch helper, written to the cache and run with `/bin/sh`.
#[cfg(not(target_os = "windows"))]
const HELPER: &str = include_str!("../scripts/install-update.sh");

/// The detached swap-and-relaunch helper for Windows, written to the cache and run with
/// PowerShell (waits for this process to exit, replaces the app files with rollback, relaunches).
#[cfg(target_os = "windows")]
const HELPER_PS1: &str = include_str!("../scripts/install-update.ps1");

/// The app this feed serves; a manifest for anything else is refused.
const APP_ID: &str = "app.splice.desktop";
/// The Developer ID team releases are signed with. `SPLICE_TEAM_ID` can override it at build
/// time; an ad-hoc build may migrate to this team once (the first notarized release).
#[cfg(not(target_os = "windows"))]
const EXPECTED_TEAM: &str = match option_env!("SPLICE_TEAM_ID") {
    Some(team) => team,
    None => "YMN3MW57X2",
};
const SCHEMA: u32 = 1;
/// A manifest is a few kilobytes; anything near this is a mistake or an attack.
const MAX_MANIFEST: u64 = 128 * 1024;
const MAX_SIGNATURE: u64 = 4 * 1024;
/// No archive of this app should approach this; a larger one fails closed.
const MAX_ARCHIVE: u64 = 2 * 1024 * 1024 * 1024;
/// Cap on the unpacked size of a Windows update archive (zip-bomb guard).
#[cfg(target_os = "windows")]
const MAX_EXTRACTED: u64 = 512 * 1024 * 1024;

pub const FEED_ENV: &str = "SPLICE_UPDATE_FEED";
pub const KEY_ENV: &str = "SPLICE_UPDATE_PUBKEY";
pub const CHANNEL_ENV: &str = "SPLICE_UPDATE_CHANNEL";
pub const CHANNEL: &str = "stable";

/// What a configured feed needs: where the manifest lives, the key that signs it, and the
/// channel this build follows.
#[derive(Clone, Debug)]
pub struct Config {
    pub feed: String,
    pub key: [u8; 32],
    pub channel: String,
}

/// The running build, read from the bundle (or Cargo's own version when run from `cargo`).
#[derive(Clone, Debug)]
pub struct Running {
    pub version: Version,
    pub build: String,
    pub commit: String,
}

/// A newer release the feed offers.
#[derive(Clone, Debug)]
pub struct Update {
    pub version: String,
    pub build: String,
    pub notes_url: Option<String>,
    pub target: Target,
}

/// The archive this Mac would download.
#[derive(Clone, Debug)]
pub struct Target {
    pub name: String,
    pub url: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Clone, Debug, Default)]
pub enum Check {
    #[default]
    Idle,
    Checking,
    Current(String),
    Available(Update),
    Downloading { version: String, done: u64, total: u64 },
    /// Downloaded, verified and staged beside the install, waiting for a safe moment to restart.
    Ready(String),
    /// The helper is running and this process is about to exit.
    Restarting(String),
    Failed(String),
}

/// A verified update, moved next to the running bundle and ready to swap in.
#[derive(Clone, Debug)]
pub struct Staged {
    pub version: String,
    /// macOS: the verified `.app` staged beside the install. Windows: the unpacked update files.
    pub new_app: PathBuf,
    /// macOS: the `.app` it replaces. Windows: the install directory to replace files in.
    pub target: PathBuf,
    /// Windows: the installed `splice.exe` relaunched after the swap.
    #[cfg(target_os = "windows")]
    pub exe: PathBuf,
}

const AUTO_FILE: &str = "updates.json";
const PENDING_FILE: &str = "pending-update.json";

#[derive(serde::Serialize, serde::Deserialize, Default)]
struct Prefs {
    #[serde(default)]
    automatic: bool,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Pending {
    version: String,
    new_app: String,
    target: String,
}

/// The palette's update row, the last check, and a staged update kept across commits.
#[derive(Default)]
pub struct Updates {
    pub state: Check,
    staged: Option<Staged>,
    /// Settings › Updates: check and stage in the background on launch, apply on next start.
    pub automatic: bool,
    /// A quiet status line for an automatic check that failed; manual checks still use `Failed`.
    pub auto_note: Option<String>,
    /// The ready toast was dismissed this session; the staged update still applies next launch.
    pub dismissed: bool,
    /// Why a Restart request was refused (playing or downloading), shown in the toast.
    pub restart_note: Option<String>,
}

impl Updates {
    pub fn load() -> Self {
        let automatic = crate::store::read(AUTO_FILE)
            .and_then(|bytes| serde_json::from_slice::<Prefs>(&bytes).ok())
            .map(|p| p.automatic)
            .unwrap_or(false);
        Updates { automatic, ..Self::default() }
    }

    /// The second line of the palette's "Check for Updates…" row.
    pub fn info(&self) -> String {
        match &self.state {
            Check::Idle => "Update".into(),
            Check::Checking => "Checking…".into(),
            Check::Current(v) => format!("Up to date · {v}"),
            Check::Available(u) => format!("{} available", u.version),
            Check::Downloading { version, done, total } => {
                if *total == 0 { return format!("Downloading {version}…"); }
                format!("Downloading {version} · {}%", (done * 100 / total).min(100))
            }
            Check::Ready(v) => format!("Ready to install · {v}"),
            Check::Restarting(_) => "Restarting…".into(),
            Check::Failed(e) => format!("Update failed · {e}"),
        }
    }

    /// A check, download or restart is under way: the row does nothing until it lands.
    pub fn working(&self) -> bool {
        matches!(self.state, Check::Checking | Check::Downloading { .. } | Check::Restarting(_))
    }

    /// The full failure, for the row's tooltip (there is none yet) and the next UI that wants it.
    pub fn failure(&self) -> Option<&str> {
        match &self.state {
            Check::Failed(e) => Some(e),
            _ => None,
        }
    }
}

/// Whether the palette offers the check, and why not when it doesn't.
pub fn config() -> Result<Config, &'static str> {
    // The dev edition exists to try unmerged work; it must never replace itself with a release.
    // The bundle also carries no feed or key, so this holds even if a feed is in the environment.
    if crate::edition::DEV {
        return Err("updates are off in Splice Dev");
    }
    // macOS uses the `.app` bundle swap/`ditto`/`codesign` path; Windows uses the signed
    // manifest + zip swap helper in this file. Linux builds have no updater yet.
    if cfg!(not(any(target_os = "macos", target_os = "windows"))) {
        return Err("updates aren't available on this platform yet");
    }
    let feed = setting(FEED_ENV, "SpliceUpdateFeed")
        .ok_or("no update feed configured")?;
    if !feed_allowed(&feed) {
        return Err("the update feed must be HTTPS");
    }
    let raw = setting(KEY_ENV, "SpliceUpdatePublicKey")
        .ok_or("no update public key configured")?;
    let key = decode_key(&raw).ok_or("the update public key is not a 32-byte Ed25519 key")?;
    let channel = setting(CHANNEL_ENV, "SpliceUpdateChannel")
        .unwrap_or_else(|| CHANNEL.into());
    Ok(Config { feed, key, channel })
}

/// True when a manual check can run; the palette dims the row otherwise.
pub fn enabled() -> bool { config().is_ok() }

/// Loopback HTTP is accepted for local updater tests in debug builds (or with the compile-time
/// `SPLICE_UPDATE_ALLOW_LOOPBACK_HTTP` override); the manifest's Ed25519 signature and the bundle
/// checks still apply. Release builds only accept HTTPS or file://.
fn loopback_http(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("http://") else { return false };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = if let Some(rest) = authority.strip_prefix('[') {
        match rest.split(']').next() {
            Some(inside) => format!("[{inside}]"),
            None => return false,
        }
    } else {
        authority.split(':').next().unwrap_or("").to_owned()
    };
    matches!(host.as_str(), "127.0.0.1" | "localhost" | "[::1]")
}

fn loopback_allowed() -> bool {
    cfg!(debug_assertions) || option_env!("SPLICE_UPDATE_ALLOW_LOOPBACK_HTTP").is_some()
}

fn feed_allowed(feed: &str) -> bool {
    feed.starts_with("https://") || feed.starts_with("file://")
        || (loopback_allowed() && loopback_http(feed))
}

/// A runtime environment variable wins over the bundle's `Info.plist` and the compile-time value.
fn setting(env: &str, plist_key: &str) -> Option<String> {
    std::env::var(env).ok().filter(|v| !v.trim().is_empty())
        .or_else(|| {
            #[cfg(not(target_os = "windows"))]
            { plist_string(plist_key) }
            #[cfg(target_os = "windows")]
            { let _ = plist_key; None }
        })
        .or_else(|| match env {
            FEED_ENV => option_env!("SPLICE_UPDATE_FEED").map(str::to_owned),
            KEY_ENV => option_env!("SPLICE_UPDATE_PUBKEY").map(str::to_owned),
            _ => None,
        })
        .map(|v| v.trim().to_owned())
}

// ── The running build ─────────────────────────────────────────────────────────────────

/// Reads the version, build stamp and commit from the app bundle (macOS) or compile-time
/// constants (Windows); from Cargo when `cargo run`.
pub fn running() -> Running {
    #[cfg(target_os = "windows")]
    {
        let version = Version::parse(env!("CARGO_PKG_VERSION")).unwrap_or(Version::ZERO);
        let build = option_env!("SPLICE_BUILD_NUMBER").unwrap_or("").to_owned();
        let commit = option_env!("SPLICE_GIT_COMMIT").map(str::to_owned).unwrap_or_default();
        return Running { version, build, commit };
    }
    #[cfg(not(target_os = "windows"))]
    {
        let version = plist_string("CFBundleShortVersionString")
            .or_else(|| Some(env!("CARGO_PKG_VERSION").into()))
            .and_then(|v| Version::parse(&v))
            .unwrap_or(Version::ZERO);
        Running {
            version,
            build: plist_string("CFBundleVersion").unwrap_or_default(),
            commit: plist_string("SpliceGitCommit")
                .or_else(|| option_env!("SPLICE_GIT_COMMIT").map(str::to_owned))
                .unwrap_or_default(),
        }
    }
}

/// The running `.app`, when the executable lives in `Foo.app/Contents/MacOS/`.
#[cfg(not(target_os = "windows"))]
fn running_bundle() -> Option<PathBuf> {
    let exe = fs::canonicalize(std::env::current_exe().ok()?).ok()?;
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let bundle = contents.parent()?;
    (macos.file_name()? == "MacOS" && contents.file_name()? == "Contents" && bundle.extension()? == "app")
        .then(|| bundle.to_path_buf())
}

/// The folder holding the running executable: the `.app` bundle on macOS, the install
/// directory beside `splice.exe` on Windows.
#[cfg(target_os = "windows")]
fn running_install() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    Some(exe.parent()?.to_path_buf())
}

#[cfg(not(target_os = "windows"))]
fn running_install() -> Option<PathBuf> { running_bundle() }

/// `.../Splice.app/Contents/Info.plist` for the running executable, when there is one.
#[cfg(not(target_os = "windows"))]
fn bundle_plist() -> Option<PathBuf> {
    Some(running_bundle()?.join("Contents/Info.plist")).filter(|p| p.is_file())
}

/// A string from the bundle's XML `Info.plist`. The file is generated by the bundle script and
/// holds only flat strings, so this stays a small lookup rather than a plist dependency.
#[cfg(not(target_os = "windows"))]
fn plist_string(key: &str) -> Option<String> { plist_at(&bundle_plist()?, key) }

#[cfg(not(target_os = "windows"))]
fn plist_at(plist: &Path, key: &str) -> Option<String> {
    let text = fs::read_to_string(plist).ok()?;
    let marker = format!("<key>{key}</key>");
    let at = text.find(&marker)? + marker.len();
    let rest = text[at..].trim_start();
    let value = rest.strip_prefix("<string>")?;
    let end = value.find("</string>")?;
    Some(unescape(value[..end].trim()))
}

#[cfg(not(target_os = "windows"))]
fn unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

// ── Versions ──────────────────────────────────────────────────────────────────────────

/// A `major.minor.patch` version with an optional pre-release tail (`0.2.0-beta.2`). Ordering is
/// semver's: numeric segments compare as numbers, and a pre-release sorts before its release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    core: [u64; 3],
    pre: Vec<Segment>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Segment {
    Num(u64),
    Text(String),
}

impl Version {
    pub const ZERO: Version = Version { core: [0, 0, 0], pre: Vec::new() };

    pub fn parse(text: &str) -> Option<Version> {
        let text = text.trim().strip_prefix('v').unwrap_or(text.trim());
        let text = text.split('+').next()?;
        let (core, pre) = match text.split_once('-') {
            Some((core, pre)) => (core, Some(pre)),
            None => (text, None),
        };
        let mut nums = core.split('.');
        let major = nums.next()?.parse().ok()?;
        let minor = nums.next().unwrap_or("0").parse().ok()?;
        let patch = nums.next().unwrap_or("0").parse().ok()?;
        if nums.next().is_some() { return None; }
        let pre = match pre {
            None => Vec::new(),
            Some(pre) if pre.is_empty() => return None,
            Some(pre) => pre.split('.').map(|s| match s.parse::<u64>() {
                Ok(n) if s.chars().all(|c| c.is_ascii_digit()) => Segment::Num(n),
                _ => Segment::Text(s.to_owned()),
            }).collect(),
        };
        Some(Version { core: [major, minor, patch], pre })
    }

    pub fn is_newer_than(&self, other: &Version) -> bool { self > other }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.core[0], self.core[1], self.core[2])?;
        if !self.pre.is_empty() {
            let tails: Vec<String> = self.pre.iter().map(|s| match s {
                Segment::Num(n) => n.to_string(),
                Segment::Text(t) => t.clone(),
            }).collect();
            write!(f, "-{}", tails.join("."))?;
        }
        Ok(())
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        use std::cmp::Ordering;
        self.core.cmp(&other.core).then_with(|| match (self.pre.is_empty(), other.pre.is_empty()) {
            // A release outranks any pre-release of the same core.
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            (false, false) => {
                for (a, b) in self.pre.iter().zip(&other.pre) {
                    let ord = match (a, b) {
                        (Segment::Num(a), Segment::Num(b)) => a.cmp(b),
                        (Segment::Num(_), Segment::Text(_)) => Ordering::Less,
                        (Segment::Text(_), Segment::Num(_)) => Ordering::Greater,
                        (Segment::Text(a), Segment::Text(b)) => a.cmp(b),
                    };
                    if ord != Ordering::Equal { return ord; }
                }
                self.pre.len().cmp(&other.pre.len())
            }
        })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> { Some(self.cmp(other)) }
}

// ── The feed ──────────────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
struct Manifest {
    schema: u32,
    app: String,
    channel: String,
    version: String,
    #[serde(default)]
    build: String,
    #[serde(default)]
    notes_url: Option<String>,
    #[cfg_attr(target_os = "windows", allow(dead_code))]
    #[serde(default)]
    minimum_system: Option<String>,
    targets: BTreeMap<String, Asset>,
}

#[derive(Clone, Debug, Deserialize)]
struct Asset {
    url: String,
    size: u64,
    sha256: String,
}

pub enum Outcome {
    Current(String),
    Available(Update),
}

/// Fetches, authenticates, and compares the feed against the running build. Everything here is
/// pure I/O plus `ring`'s verification, so it runs on the check thread.
pub fn check_feed(config: &Config) -> Result<Outcome, String> {
    let bytes = fetch(&config.feed, MAX_MANIFEST)?;
    let signature = fetch(&format!("{}.sig", config.feed), MAX_SIGNATURE)?;
    check_manifest(&bytes, &signature, config)
}

/// Verifies the detached signature over `bytes`, then compares the manifest with this build.
/// Split from `check_feed` so a signed fixture can exercise it without a network.
fn check_manifest(bytes: &[u8], signature: &[u8], config: &Config) -> Result<Outcome, String> {
    check_manifest_against(bytes, signature, config, &running())
}

/// `check_manifest` with the running build injected, so a fixture can pin the version it was
/// signed for instead of depending on `CARGO_PKG_VERSION`.
fn check_manifest_against(
    bytes: &[u8],
    signature: &[u8],
    config: &Config,
    running: &Running,
) -> Result<Outcome, String> {
    let signature = decode_signature(signature)?;
    signature::UnparsedPublicKey::new(&signature::ED25519, config.key)
        .verify(bytes, &signature)
        .map_err(|_| "the update feed's signature is not valid".to_owned())?;

    let manifest: Manifest = serde_json::from_slice(bytes)
        .map_err(|e| format!("the update feed is not a manifest ({e})"))?;
    if manifest.schema != SCHEMA { return Err(format!("unsupported update manifest schema {}", manifest.schema)); }
    if manifest.app != APP_ID { return Err("the update feed is for another app".into()); }
    if manifest.channel != config.channel {
        return Err(format!("the update feed is for the {} channel", manifest.channel));
    }
    let version = Version::parse(&manifest.version).ok_or("the update feed has no valid version")?;
    if !version.is_newer_than(&running.version) {
        let stamp = if running.build.is_empty() { running.commit.clone() } else { running.build.clone() };
        let shown = if stamp.is_empty() { running.version.to_string() } else { format!("{} ({stamp})", running.version) };
        return Ok(Outcome::Current(shown));
    }
    #[cfg(target_os = "macos")]
    if let Some(min) = manifest.minimum_system.as_deref()
        && Version::parse(min).is_some_and(|min| macos_version().is_some_and(|os| os < min))
    {
        return Err(format!("this update needs macOS {min}"));
    }

    let (name, asset) = target(&manifest.targets).ok_or("the update has no archive for this platform")?;
    validate_asset(asset)?;
    if asset.url.starts_with("file://") && !config.feed.starts_with("file://") {
        return Err("the update archive is not served over HTTPS".into());
    }
    if loopback_http(&asset.url) && !(loopback_allowed() && loopback_http(&config.feed)) {
        return Err("the update archive is not served over HTTPS".into());
    }
    Ok(Outcome::Available(Update {
        version: manifest.version,
        build: manifest.build,
        notes_url: manifest.notes_url,
        target: Target { name: name.to_owned(), url: asset.url.clone(), size: asset.size, sha256: asset.sha256.to_lowercase() },
    }))
}

/// This platform's archives, best first: a native build, then a universal one.
fn targets() -> &'static [&'static str] {
    if cfg!(all(target_os = "windows", target_arch = "aarch64")) {
        &["windows-arm64", "windows-x64"]
    } else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        &["windows-x64"]
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        &["macos-arm64", "macos-universal"]
    } else if cfg!(target_os = "macos") {
        &["macos-x64", "macos-universal"]
    } else {
        &[]
    }
}

fn target(assets: &BTreeMap<String, Asset>) -> Option<(&'static str, &Asset)> {
    targets().iter().find_map(|name| assets.get(*name).map(|a| (*name, a)))
}

fn validate_asset(asset: &Asset) -> Result<(), String> {
    if !(asset.url.starts_with("https://") || asset.url.starts_with("file://")
        || (loopback_allowed() && loopback_http(&asset.url)))
    {
        return Err("the update archive is not served over HTTPS".into());
    }
    if asset.size == 0 || asset.size > MAX_ARCHIVE { return Err("the update archive has an impossible size".into()); }
    if asset.sha256.len() != 64 || !asset.sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("the update archive has no SHA-256".into());
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn macos_version() -> Option<Version> {
    let out = std::process::Command::new("/usr/bin/sw_vers").arg("-productVersion").output().ok()?;
    Version::parse(std::str::from_utf8(&out.stdout).ok()?.trim())
}

// ── Bytes and keys ───────────────────────────────────────────────────────────────────

fn fetch(url: &str, cap: u64) -> Result<Vec<u8>, String> {
    if let Some(path) = url.strip_prefix("file://") {
        let bytes = std::fs::read(path).map_err(|e| format!("couldn't read the update feed ({e})"))?;
        if bytes.len() as u64 > cap { return Err("the update feed is too large".into()); }
        return Ok(bytes);
    }
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(20)).build();
    let response = agent.get(url)
        .set("User-Agent", concat!("Splice/", env!("CARGO_PKG_VERSION")))
        .call()
        .map_err(|e| format!("couldn't reach the update feed ({e})"))?;
    let mut bytes = Vec::new();
    response.into_reader().take(cap + 1).read_to_end(&mut bytes)
        .map_err(|e| format!("couldn't read the update feed ({e})"))?;
    if bytes.len() as u64 > cap { return Err("the update feed is too large".into()); }
    Ok(bytes)
}

/// A signature asset may be raw base64, base64 with a trailing newline, or hex; accept all three.
fn decode_signature(raw: &[u8]) -> Result<Vec<u8>, String> {
    let text = std::str::from_utf8(raw).map_err(|_| "the update signature is not text")?.trim();
    // A 64-byte signature is 128 hex digits; check that shape before base64, since hex digits
    // are also a valid base64 alphabet.
    if text.len() == 128 && text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).map_err(|_| "invalid update signature".into())).collect();
    }
    let engine = base64::engine::general_purpose::STANDARD;
    if let Ok(bytes) = engine.decode(text) { return Ok(bytes); }
    let no_pad = base64::engine::general_purpose::STANDARD_NO_PAD;
    if let Ok(bytes) = no_pad.decode(text) { return Ok(bytes); }
    Err("the update signature is not base64 or hex".into())
}

fn decode_key(text: &str) -> Option<[u8; 32]> {
    let engine = base64::engine::general_purpose::STANDARD;
    let bytes = engine.decode(text.trim())
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(text.trim()))
        .ok()?;
    bytes.try_into().ok()
}

// ── The palette's check, download and install ───────────────────────────────────────

/// Persist the manual "Update automatically" setting.
pub fn set_automatic(s: &mut State, on: bool) {
    s.updates.automatic = on;
    let prefs = Prefs { automatic: on };
    if let Ok(bytes) = serde_json::to_vec_pretty(&prefs) {
        crate::store::write(AUTO_FILE, &bytes);
    }
}

/// Runs on every launch when "Update automatically" is on. The check and download happen on the
/// worker thread; this never blocks the first frame, never shows a prompt, and records failures
/// only as a quiet line on the Updates page.
pub fn auto_launch(s: &mut State, tx: &mut Tx) {
    if !s.updates.automatic || !enabled() { return; }
    if s.updates.working() || s.updates.staged.is_some() { return; }
    let Ok(config) = config() else { return };
    let Some(handle) = s.handle.clone() else { return };
    s.updates.state = Check::Checking;
    s.updates.auto_note = None;
    tx.animated();
    let started = std::thread::Builder::new().name("update-auto-check".into()).spawn(move || {
        work(&config, handle, true);
    });
    if started.is_err() {
        s.updates.state = Check::Idle;
        s.updates.auto_note = Some("Couldn't start the automatic update check.".into());
    }
}

/// Starts a manual check on a thread. If an update is already staged (by an automatic check or
/// an earlier attempt), it reports "Ready to install" instead of downloading it again.
pub fn check(s: &mut State, tx: &mut Tx) {
    let Ok(config) = config() else { return };
    if s.updates.working() { return; }
    if let Some(staged) = s.updates.staged.clone() {
        s.updates.state = Check::Ready(staged.version);
        tx.animated();
        return;
    }
    let Some(handle) = s.handle.clone() else {
        // Headless scenes never open the palette; running inline keeps that path deterministic.
        s.updates.state = settled(check_feed(&config), false);
        return;
    };
    s.updates.staged = None;
    s.updates.state = Check::Checking;
    s.updates.auto_note = None;
    tx.animated();
    let started = std::thread::Builder::new().name("update-check".into()).spawn(move || {
        work(&config, handle, false);
    });
    if started.is_err() { s.updates.state = Check::Failed("couldn't start the check".into()); }
}

/// Applies a staged update now, unless something is playing or downloading; in that case the
/// reason is kept for the toast and the update stays staged for the next launch.
pub fn install(s: &mut State, tx: &mut Tx) {
    let Some(staged) = s.updates.staged.clone() else { return };
    if let Some(note) = restart_block(s) {
        s.updates.state = Check::Ready(staged.version);
        s.updates.restart_note = Some(note.into());
        tx.animated();
        return;
    }
    restart(s, tx);
}

fn settled(result: Result<Outcome, String>, automatic: bool) -> Check {
    match result {
        Ok(Outcome::Current(v)) => Check::Current(v),
        Ok(Outcome::Available(u)) => Check::Available(u),
        Err(e) => if automatic { Check::Idle } else { Check::Failed(e) },
    }
}

/// Why a restart must wait: the player is open, a download is writing (including Smart
/// Downloads), or Smart Downloads is still syncing its queue.
pub fn restart_block(s: &State) -> Option<&'static str> {
    if s.playing.is_some() {
        return Some("Pause playback before restarting to update.");
    }
    if s.dl.working() {
        return Some("Wait for downloads to finish before restarting to update.");
    }
    #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
    if s.smart.syncing {
        return Some("Wait for Smart Downloads to finish before restarting to update.");
    }
    None
}

/// The check thread: compare, download, verify, stage, then hand the answer to the UI.
fn work(config: &Config, handle: rune::AppHandle<State>, automatic: bool) {
    let update = match check_feed(config) {
        Ok(Outcome::Current(v)) => return post_current(&handle, v),
        Ok(Outcome::Available(u)) => u,
        Err(e) => return post_failed(&handle, e, automatic),
    };
    // Refuse a read-only/untranslocated copy before spending bandwidth on the archive.
    let target = match install_target() {
        Ok(t) => t,
        Err(e) => return post_failed(&handle, e, automatic),
    };
    let version = update.version.clone();
    let total = update.target.size;
    post(&handle, Check::Downloading { version: version.clone(), done: 0, total });

    let progress_handle = handle.clone();
    let progress_version = version.clone();
    let mut last = Instant::now() - Duration::from_secs(1);
    let staged = download_stage(&update, &target, |done, total| {
        // Four updates a second at most: enough for a progress line, no more repaints than that.
        if last.elapsed() < Duration::from_millis(250) && done < total { return; }
        last = Instant::now();
        let (h, v) = (progress_handle.clone(), progress_version.clone());
        h.update(move |s, tx| {
            if matches!(&s.updates.state, Check::Downloading { version, .. } if version == &v) {
                s.updates.state = Check::Downloading { version: v, done, total };
                tx.animated();
            }
        });
    });
    match staged {
        Ok(staged) => {
            remember_staged(&staged);
            let version = staged.version.clone();
            handle.update(move |s, tx| {
                s.updates.staged = Some(staged);
                s.updates.auto_note = None;
                s.updates.restart_note = None;
                if automatic {
                    // Automatic updates never restart on their own: wait for the toast's Restart
                    // or the next launch. The toast appears once the player is closed.
                    s.updates.state = Check::Ready(version);
                    s.updates.dismissed = false;
                    tx.animated();
                } else if restart_block(s).is_some() {
                    // Never restart under a playing video or a writing download: keep it staged
                    // and let the row offer "Restart to update".
                    s.updates.state = Check::Ready(version);
                    tx.animated();
                } else {
                    restart(s, tx);
                }
            });
        }
        Err(e) => post_failed(&handle, e, automatic),
    }
}

fn post(handle: &rune::AppHandle<State>, state: Check) {
    handle.update(move |s, tx| {
        s.updates.state = state;
        tx.animated();
    });
}

fn post_current(handle: &rune::AppHandle<State>, version: String) {
    handle.update(move |s, tx| {
        s.updates.state = Check::Current(version);
        s.updates.auto_note = None;
        tx.animated();
    });
}

fn post_failed(handle: &rune::AppHandle<State>, error: String, automatic: bool) {
    handle.update(move |s, tx| {
        if automatic {
            if matches!(s.updates.state, Check::Checking | Check::Downloading { .. }) {
                s.updates.state = Check::Idle;
            }
            s.updates.auto_note = Some(format!("Automatic update check failed · {error}"));
        } else {
            s.updates.state = Check::Failed(error);
        }
        tx.animated();
    });
}

/// Remember the staged bundle on disk so the next app launch can apply it before showing UI.
fn remember_staged(staged: &Staged) {
    let pending = Pending {
        version: staged.version.clone(),
        new_app: staged.new_app.to_string_lossy().into_owned(),
        target: staged.target.to_string_lossy().into_owned(),
    };
    if let Ok(bytes) = serde_json::to_vec_pretty(&pending) {
        crate::store::write(PENDING_FILE, &bytes);
    }
}

/// Called at the very start of launch, before the window exists. If a verified update was staged
/// in an earlier session, start the same detached helper, which waits for this process to exit,
/// swaps the bundle and reopens it.
pub fn apply_staged_on_launch() {
    if crate::edition::DEV { return; }
    let Some(bytes) = crate::store::read(PENDING_FILE) else { return };
    let Ok(pending) = serde_json::from_slice::<Pending>(&bytes) else {
        crate::store::remove(PENDING_FILE);
        return;
    };
    let Some(install) = running_install() else { return };
    let target = PathBuf::from(&pending.target);
    let new_app = PathBuf::from(&pending.new_app);
    if target != install {
        crate::store::remove(PENDING_FILE);
        return;
    }
    if !new_app.is_dir() {
        // The previous launch already completed the swap (or the staged copy was removed).
        crate::store::remove(PENDING_FILE);
        return;
    }
    #[cfg(target_os = "windows")]
    let staged = Staged { version: pending.version, new_app, target: target.clone(), exe: target.join("splice.exe") };
    #[cfg(not(target_os = "windows"))]
    let staged = Staged { version: pending.version, new_app, target };
    if spawn_helper(&staged).is_ok() {
        // Exit immediately: no window is created, and the helper swaps and reopens Splice.
        std::process::exit(0);
    }
}

/// Shows the ready toast once the player is closed. Dismissed toasts stay dismissed for the
/// session; the staged update still applies at the next launch.
pub fn tick(s: &mut State, tx: &mut Tx) -> bool {
    let Check::Ready(version) = &s.updates.state else { return false };
    if s.updates.dismissed || s.updates.staged.is_none() || s.playing.is_some() { return false; }
    if s.toast.current.is_some() { return false; }
    let version = version.clone();
    crate::toast::update_ready(s, version);
    tx.animated();
    true
}

/// Swaps in the staged bundle and quits, so the helper can replace this `.app` and open it. The
/// "Restarting…" row is given a moment to draw before the process exits.
fn restart(s: &mut State, tx: &mut Tx) {
    let Some(staged) = s.updates.staged.clone() else { return };
    let version = staged.version.clone();
    match spawn_helper(&staged) {
        Ok(()) => {
            s.updates.state = Check::Restarting(version);
            s.updates.restart_note = None;
            if matches!(s.toast.current.as_ref().map(|t| t.kind), Some(crate::toast::Kind::UpdateReady)) {
                s.toast.current = None;
            }
            tx.animated();
            std::thread::spawn(|| {
                std::thread::sleep(Duration::from_millis(650));
                std::process::exit(0);
            });
        }
        Err(e) => {
            s.updates.state = Check::Failed(format!("couldn't start the install ({e})"));
            s.updates.restart_note = Some("Couldn't start the install.".into());
            tx.animated();
        }
    }
}

/// Where a verified update may be installed, or why this copy cannot update itself.
#[cfg(not(target_os = "windows"))]
fn install_target() -> Result<PathBuf, String> {
    let bundle = running_bundle()
        .ok_or("updates only apply to the app bundle; this development build can't replace itself")?;
    if bundle.to_string_lossy().contains("/AppTranslocation/") {
        return Err("Splice is running from a temporary read-only copy; move Splice to Applications to enable updates".into());
    }
    if bundle.starts_with("/Volumes") {
        return Err("Splice is running from a disk image or another volume; move it to Applications to enable updates".into());
    }
    let parent = bundle.parent().ok_or("the app has no install folder")?;
    // A probe is the only honest test: ownership, ACLs and read-only volumes all matter.
    let probe = parent.join(format!(".splice-write-test-{}", std::process::id()));
    match fs::OpenOptions::new().write(true).create_new(true).open(&probe) {
        Ok(file) => { drop(file); let _ = fs::remove_file(&probe); }
        Err(e) => {
            let hint = if parent == Path::new("/Applications") {
                "move Splice to ~/Applications to enable updates"
            } else {
                "move it to ~/Applications or /Applications to enable updates"
            };
            return Err(format!("Splice can't replace itself in {} ({e}); {hint}", parent.display()));
        }
    }
    Ok(bundle)
}

// ── Download, unpack, verify, stage ─────────────────────────────────────────────────

fn cache_root() -> PathBuf {
    if let Some(dir) = std::env::var_os("SPLICE_UPDATE_CACHE") { return PathBuf::from(dir); }
    #[cfg(target_os = "windows")]
    {
        let local = std::env::var_os("LOCALAPPDATA")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                let home = std::env::var_os("USERPROFILE")
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from)?;
                Some(home.join("AppData").join("Local"))
            });
        if let Some(local) = local {
            return local.join("Splice").join("Updates");
        }
    }
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
        .join("Library/Caches/Splice/Updates")
}

/// A manifest string made safe for a path component (the version can carry an arbitrary
/// pre-release tail; the server never chooses a filename).
fn safe_name(text: &str) -> String {
    let safe: String = text.chars()
        .map(|c| if c.is_ascii_alphanumeric() || "-._".contains(c) { c } else { '_' })
        .take(64)
        .collect();
    if safe.is_empty() { "update".into() } else { safe }
}

/// Downloads the archive, checks its size and SHA-256, unpacks it, verifies the bundle, and moves
/// it beside the running app. Nothing here touches the running bundle; on any failure the
/// attempt's cache directory is removed and the old app stays exactly as it was.
#[cfg(not(target_os = "windows"))]
fn download_stage(
    update: &Update,
    target: &Path,
    mut progress: impl FnMut(u64, u64),
) -> Result<Staged, String> {
    let dir = cache_root().join(format!("{}-{}", safe_name(&update.version), safe_name(&update.build)));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).map_err(|e| format!("couldn't create the update folder ({e})"))?;
    let zip = dir.join("update.zip");
    let name = target.file_name().ok_or("the app has no bundle name")?;
    let unpacked = dir.join("unpacked");
    let bundle = unpacked.join(name);

    let result = (|| {
        download_archive(&update.target, &zip, &mut progress)?;
        unpack(&zip, &unpacked, &bundle)?;
        verify(&bundle, update, target)?;
        let new_app = prepare(&bundle, target)?;
        Ok(Staged { version: update.version.clone(), new_app, target: target.to_path_buf() })
    })();
    let _ = fs::remove_dir_all(&dir);
    result
}

fn download_archive(asset: &Target, to: &Path, progress: &mut impl FnMut(u64, u64)) -> Result<(), String> {
    let mut hasher = digest::Context::new(&digest::SHA256);
    let mut written = 0u64;
    let mut out = fs::File::create(to).map_err(|e| format!("couldn't create the update download ({e})"))?;
    let mut buf = [0u8; 64 * 1024];

    if let Some(path) = asset.url.strip_prefix("file://") {
        let mut file = fs::File::open(path).map_err(|e| format!("couldn't read the update archive ({e})"))?;
        loop {
            let n = file.read(&mut buf).map_err(|e| format!("couldn't read the update archive ({e})"))?;
            if n == 0 { break; }
            written += n as u64;
            if written > asset.size { return Err("the update archive is larger than the feed says".into()); }
            hasher.update(&buf[..n]);
            out.write_all(&buf[..n]).map_err(|e| format!("couldn't write the update download ({e})"))?;
            progress(written, asset.size);
        }
    } else {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(20))
            .timeout_read(Duration::from_secs(60))
            .build();
        let response = agent.get(&asset.url)
            .set("User-Agent", concat!("Splice/", env!("CARGO_PKG_VERSION")))
            .call()
            .map_err(|e| format!("couldn't download the update ({e})"))?;
        let mut reader = response.into_reader().take(asset.size + 1);
        loop {
            let n = reader.read(&mut buf).map_err(|e| format!("couldn't download the update ({e})"))?;
            if n == 0 { break; }
            written += n as u64;
            if written > asset.size { return Err("the update archive is larger than the feed says".into()); }
            hasher.update(&buf[..n]);
            out.write_all(&buf[..n]).map_err(|e| format!("couldn't write the update download ({e})"))?;
            progress(written, asset.size);
        }
    }
    out.flush().map_err(|e| format!("couldn't finish the update download ({e})"))?;
    drop(out);
    if written != asset.size {
        return Err(format!("the update download is {written} bytes, the feed says {}", asset.size));
    }
    let got = hex_encode(hasher.finish().as_ref());
    if got != asset.sha256.to_lowercase() {
        return Err("the update archive's SHA-256 doesn't match the feed".into());
    }
    Ok(())
}

fn hex_encode(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(DIGITS[(b >> 4) as usize] as char);
        out.push(DIGITS[(b & 0x0f) as usize] as char);
    }
    out
}

/// `ditto` preserves xattrs and code signatures, and refuses to flatten a bundle.
#[cfg(not(target_os = "windows"))]
fn unpack(zip: &Path, into: &Path, bundle: &Path) -> Result<(), String> {
    fs::create_dir_all(into).map_err(|e| format!("couldn't create the staging folder ({e})"))?;
    let status = Command::new("/usr/bin/ditto").arg("-x").arg("-k").arg(zip).arg(into).status()
        .map_err(|e| format!("couldn't unpack the update ({e})"))?;
    if !status.success() { return Err("the update archive couldn't be unpacked".into()); }
    let entries: Vec<PathBuf> = fs::read_dir(into)
        .map_err(|e| format!("couldn't read the update archive ({e})"))?
        .flatten().map(|e| e.path()).collect();
    if entries.len() != 1 || entries[0] != bundle || !bundle.is_dir() {
        return Err("the update archive must contain exactly the app bundle".into());
    }
    Ok(())
}

/// The checks `docs/updates.md` promises: bundle identity and version, a valid code signature,
/// an acceptable signing team, and Gatekeeper for every Developer ID update.
#[cfg(not(target_os = "windows"))]
fn verify(bundle: &Path, update: &Update, running: &Path) -> Result<(), String> {
    let plist = bundle.join("Contents/Info.plist");
    let plist_err = || "the update has no readable Info.plist".to_owned();
    let id = plist_at(&plist, "CFBundleIdentifier").ok_or_else(plist_err)?;
    let running_id = plist_string("CFBundleIdentifier").unwrap_or_else(|| APP_ID.into());
    if id != running_id {
        return Err(format!("the update is for {id}, not {running_id}"));
    }
    let version = plist_at(&plist, "CFBundleShortVersionString").ok_or_else(plist_err)?;
    if version != update.version {
        return Err(format!("the update's version is {version}, the feed says {}", update.version));
    }
    if !update.build.is_empty() {
        let build = plist_at(&plist, "CFBundleVersion").ok_or_else(plist_err)?;
        if build != update.build {
            return Err(format!("the update's build is {build}, the feed says {}", update.build));
        }
    }
    let exe = plist_at(&plist, "CFBundleExecutable").ok_or_else(plist_err)?;
    if !bundle.join("Contents/MacOS").join(&exe).is_file() {
        return Err("the update has no executable".into());
    }

    let out = Command::new("/usr/bin/codesign")
        .args(["--verify", "--deep", "--strict", "--verbose=2"]).arg(bundle)
        .output().map_err(|e| format!("couldn't check the update's signature ({e})"))?;
    if !out.status.success() {
        let detail = String::from_utf8_lossy(&out.stderr);
        let detail = detail.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("invalid signature");
        return Err(format!("the update's code signature is not valid ({})", detail.trim()));
    }

    let running_team = team_id(running);
    let update_team = team_id(bundle);
    if !team_change_allowed(running_team.as_deref(), update_team.as_deref()) {
        return Err(match (&running_team, &update_team) {
            (Some(team), None) => format!("the update is not Developer ID signed like this app ({team})"),
            (None, Some(team)) => format!("the update is signed by team {team}, not {EXPECTED_TEAM}"),
            (Some(ours), Some(theirs)) => format!("the update is signed by team {theirs}, not this app's team ({ours})"),
            (None, None) => "the update's signing identity doesn't match this app".into(),
        });
    }
    // Any Developer ID update must pass Gatekeeper; an ad-hoc bundle cannot, and is only
    // accepted when the running app is ad-hoc too.
    if update_team.is_some() {
        gatekeeper_assess(Path::new(SPCTL), bundle)?;
    }
    Ok(())
}

/// `spctl` lives in `/usr/sbin`, not `/usr/bin`; use the real path and keep "couldn't run the
/// check" distinct from "Gatekeeper rejected the bundle" so a missing tool can't masquerade as a
/// policy failure.
#[cfg(not(target_os = "windows"))]
const SPCTL: &str = "/usr/sbin/spctl";

#[cfg(not(target_os = "windows"))]
fn gatekeeper_assess(program: &Path, bundle: &Path) -> Result<(), String> {
    let out = Command::new(program)
        .args(["--assess", "--type", "execute", "--verbose=4"]).arg(bundle)
        .output()
        .map_err(|e| format!("couldn't run the Gatekeeper check ({e})"))?;
    if out.status.success() { return Ok(()); }
    let stderr = String::from_utf8_lossy(&out.stderr);
    let detail = stderr.lines().rev().find(|l| !l.trim().is_empty()).map(str::trim);
    Err(match detail {
        Some(detail) => format!("the update didn't pass Gatekeeper ({detail})"),
        None => "the update didn't pass Gatekeeper".into(),
    })
}

/// Whether `update`'s signing team is acceptable for `running`'s. The same team (or two ad-hoc
/// builds, which carry no team) is always fine. An ad-hoc build may migrate once to the expected
/// Developer ID team, which is how the first notarized release reaches existing installs. The
/// reverse, or a move between teams, is never allowed: a team-signed app cannot be downgraded to
/// an unsigned one. The manifest's Ed25519 signature remains the root of trust either way.
#[cfg(not(target_os = "windows"))]
fn team_change_allowed(running: Option<&str>, update: Option<&str>) -> bool {
    if running == update { return true; }
    matches!((running, update), (None, Some(team)) if team == EXPECTED_TEAM)
}

/// The Developer ID team that signed `app`, or `None` for an ad-hoc build.
#[cfg(not(target_os = "windows"))]
fn team_id(app: &Path) -> Option<String> {
    let out = Command::new("/usr/bin/codesign")
        .args(["-dv", "--verbose=4"]).arg(app)
        .output().ok()?;
    let text = String::from_utf8_lossy(&out.stderr);
    text.lines().filter_map(|l| l.trim().strip_prefix("TeamIdentifier="))
        .find(|v| !v.is_empty() && *v != "not set")
        .map(str::to_owned)
}

/// Moves the verified bundle into the install's directory under a dot-name, so the helper's
/// final two renames happen on one volume and a failed swap can be rolled back.
#[cfg(not(target_os = "windows"))]
fn prepare(bundle: &Path, target: &Path) -> Result<PathBuf, String> {
    let parent = target.parent().ok_or("the app has no install folder")?;
    let name = target.file_name().ok_or("the app has no bundle name")?;
    let new = parent.join(format!(".{}.update", name.to_string_lossy()));
    let _ = fs::remove_dir_all(&new);

    #[cfg(unix)]
    let same_volume = {
        use std::os::unix::fs::MetadataExt;
        fs::metadata(bundle).ok().map(|m| m.dev()) == fs::metadata(parent).ok().map(|m| m.dev())
    };
    #[cfg(not(unix))]
    let same_volume = false;
    let moved = same_volume && fs::rename(bundle, &new).is_ok();
    if !moved {
        let status = Command::new("/usr/bin/ditto").arg(bundle).arg(&new).status()
            .map_err(|e| format!("couldn't stage the update beside the app ({e})"))?;
        if !status.success() {
            let _ = fs::remove_dir_all(&new);
            return Err("couldn't stage the update beside the app".into());
        }
        let _ = fs::remove_dir_all(bundle);
    }
    // The app wrote the archive itself, so it is not quarantined; clear any xattr copied from a
    // development zip all the same.
    let _ = Command::new("/usr/bin/xattr").args(["-dr", "com.apple.quarantine"]).arg(&new)
        .stdout(Stdio::null()).stderr(Stdio::null()).status();
    Ok(new)
}

/// Writes the helper and starts it detached; it waits for this pid, then swaps and relaunches.
#[cfg(not(target_os = "windows"))]
fn spawn_helper(staged: &Staged) -> Result<(), String> {
    let dir = cache_root().join("helper");
    fs::create_dir_all(&dir).map_err(|e| format!("couldn't create the update folder ({e})"))?;
    let pid = std::process::id();
    let script = dir.join(format!("install-{pid}.sh"));
    let log = dir.join(format!("install-{pid}.log"));
    fs::write(&script, HELPER).map_err(|e| format!("couldn't write the install helper ({e})"))?;
    Command::new("/bin/sh")
        .arg(&script)
        .arg(pid.to_string())
        .arg(&staged.target)
        .arg(&staged.new_app)
        .arg(&log)
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("couldn't start the install helper ({e})"))
}


// ── Windows apply: per-user install directory, zip staging, PowerShell swap helper ─────────

#[cfg(target_os = "windows")]
fn install_target() -> Result<PathBuf, String> {
    let exe = std::env::current_exe()
        .map_err(|e| format!("couldn't locate splice.exe ({e})"))?;
    let dir = exe
        .parent()
        .ok_or("splice.exe has no install folder")?
        .to_path_buf();
    let probe = dir.join(format!(".splice-write-test-{}", std::process::id()));
    match fs::OpenOptions::new().write(true).create_new(true).open(&probe) {
        Ok(file) => {
            drop(file);
            let _ = fs::remove_file(&probe);
        }
        Err(e) => {
            return Err(format!(
                "Splice can't update itself in {} ({e}); move it to a writable folder such as %LOCALAPPDATA%\\Programs\\Splice",
                dir.display()
            ));
        }
    }
    Ok(dir)
}

/// Windows staging: download the signed-feed archive, verify its SHA-256 against the manifest,
/// unpack it into the local update cache and check it contains the app files. Releases are
/// unsigned (no Authenticode), so the trust root is the Ed25519-signed manifest over HTTPS plus
/// the archive's SHA-256.
#[cfg(target_os = "windows")]
fn download_stage(
    update: &Update,
    target: &Path,
    mut progress: impl FnMut(u64, u64),
) -> Result<Staged, String> {
    let dir = cache_root().join(format!("{}-{}", safe_name(&update.version), safe_name(&update.build)));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).map_err(|e| format!("couldn't create the update folder ({e})"))?;
    let zip = dir.join("update.zip");
    let unpacked = dir.join("unpacked");
    let result = (|| {
        download_archive(&update.target, &zip, &mut progress)?;
        unpack_zip(&zip, &unpacked)?;
        let _ = fs::remove_file(&zip);
        let exe = target.join("splice.exe");
        if !unpacked.join("splice.exe").is_file() {
            return Err("the update archive has no splice.exe".into());
        }
        if !unpacked.join("libmpv-2.dll").is_file() {
            return Err("the update archive has no libmpv-2.dll".into());
        }
        Ok(Staged {
            version: update.version.clone(),
            new_app: unpacked.clone(),
            target: target.to_path_buf(),
            exe,
        })
    })();
    if result.is_err() {
        // Leave nothing of a failed attempt behind; a successful staged folder is kept for the
        // helper (and removed by it after a successful swap).
        let _ = fs::remove_dir_all(&dir);
    }
    result
}

#[cfg(target_os = "windows")]
fn unpack_zip(zip_path: &Path, into: &Path) -> Result<(), String> {
    let file = fs::File::open(zip_path)
        .map_err(|e| format!("couldn't open the update archive ({e})"))?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|e| format!("the update archive isn't a valid zip ({e})"))?;
    fs::create_dir_all(into)
        .map_err(|e| format!("couldn't create the staging folder ({e})"))?;
    let mut total: u64 = 0;
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("couldn't read the update archive ({e})"))?;
        let Some(rel) = entry.enclosed_name().map(|p| p.to_path_buf()) else {
            return Err("the update archive contains an unsafe path".into());
        };
        if rel.as_os_str().is_empty() {
            continue;
        }
        // Never follow symlinks out of the staging directory; ship regular files/dirs only.
        if entry
            .unix_mode()
            .is_some_and(|m| m & 0o170000 == 0o120000)
        {
            return Err("the update archive contains a symlink".into());
        }
        let out = into.join(&rel);
        if entry.is_dir() {
            fs::create_dir_all(&out)
                .map_err(|e| format!("couldn't create the staging folder ({e})"))?;
        } else {
            total = total.saturating_add(entry.size());
            if total > MAX_EXTRACTED {
                return Err("the update archive unpacks to too much data".into());
            }
            if let Some(parent) = out.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("couldn't create the staging folder ({e})"))?;
            }
            let mut dst = fs::File::create(&out)
                .map_err(|e| format!("couldn't write the update file ({e})"))?;
            std::io::copy(&mut entry, &mut dst)
                .map_err(|e| format!("couldn't unpack the update archive ({e})"))?;
        }
    }
    Ok(())
}

/// Writes the PowerShell helper and starts it detached, hidden. It waits for this process to
/// exit, replaces the app files in the install folder with rollback on failure, and relaunches.
#[cfg(target_os = "windows")]
fn spawn_helper(staged: &Staged) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let dir = cache_root().join("helper");
    fs::create_dir_all(&dir).map_err(|e| format!("couldn't create the update folder ({e})"))?;
    let pid = std::process::id();
    let script = dir.join(format!("install-{pid}.ps1"));
    let log = dir.join(format!("install-{pid}.log"));
    fs::write(&script, HELPER_PS1).map_err(|e| format!("couldn't write the install helper ({e})"))?;
    let exe_name = staged
        .exe
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("splice.exe")
        .to_owned();
    let mut cmd = Command::new("powershell.exe");
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-WindowStyle",
        "Hidden",
        "-File",
    ])
    .arg(&script)
    .arg("-ProcessId")
    .arg(pid.to_string())
    .arg("-InstallDir")
    .arg(&staged.target)
    .arg("-StagedDir")
    .arg(&staged.new_app)
    .arg("-ExeName")
    .arg(exe_name)
    .arg("-LogPath")
    .arg(&log)
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null())
    .creation_flags(CREATE_NO_WINDOW);
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("couldn't start the install helper ({e})"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_order_like_semver() {
        let p = Version::parse;
        assert!(p("0.10.0") > p("0.9.9"));
        assert!(p("1.0.0") > p("1.0.0-beta.2"));
        assert!(p("1.0.0-beta.10") > p("1.0.0-beta.2"));
        assert!(p("v2.0") == p("2.0.0"));
        assert_eq!(p("0.1.0").unwrap().to_string(), "0.1.0");
    }

    #[test]
    fn the_dev_edition_has_no_updater() {
        if crate::edition::DEV {
            assert!(!enabled());
            assert!(config().is_err());
        }
    }

    #[test]
    fn the_rfc_8032_signature_verifies() {
        // RFC 8032 §7.1 test 1: an empty message, its public key and signature.
        let key = hex("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a");
        let sig = hex("e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b");
        let key: [u8; 32] = key.try_into().unwrap();
        signature::UnparsedPublicKey::new(&signature::ED25519, key).verify(b"", &sig).unwrap();
        assert!(signature::UnparsedPublicKey::new(&signature::ED25519, key).verify(b"x", &sig).is_err());
    }

    #[test]
    #[cfg(not(target_os = "windows"))]
    fn gatekeeper_convenience_reports_spawn_failures_distinctly() {
        let err = gatekeeper_assess(Path::new("/no/such/spctl"), Path::new("/tmp")).unwrap_err();
        assert!(err.contains("couldn't run the Gatekeeper check"), "{err}");
        assert!(!err.contains("didn't pass Gatekeeper"), "{err}");
        #[cfg(target_os = "macos")]
        assert!(Path::new(SPCTL).is_file(), "{SPCTL} must be the real spctl path");
    }

    #[test]
    #[cfg(not(target_os = "windows"))]
    fn a_developer_id_staged_bundle_passes_verification() {
        // Network/artefact-gated check against a real extracted release bundle:
        // SPLICE_UPDATE_TEST_BUNDLE=/tmp/gk-test/unpacked/Splice.app \
        // SPLICE_UPDATE_TEST_VERSION=0.4.0 SPLICE_UPDATE_TEST_BUILD=8 \
        //   cargo test --lib update::tests::a_developer_id_staged_bundle_passes_verification
        let Ok(bundle) = std::env::var("SPLICE_UPDATE_TEST_BUNDLE") else { return; };
        let bundle = PathBuf::from(bundle);
        let update = Update {
            version: std::env::var("SPLICE_UPDATE_TEST_VERSION").expect("version"),
            build: std::env::var("SPLICE_UPDATE_TEST_BUILD").expect("build"),
            notes_url: None,
            target: Target { name: "macos-arm64".into(), url: String::new(), size: 0, sha256: String::new() },
        };
        verify(&bundle, &update, &bundle).expect("the staged release bundle verifies");
    }

    #[test]
    #[cfg(not(target_os = "windows"))]
    fn signing_team_migration_is_one_way() {
        // Same team, and two ad-hoc builds, are fine.
        assert!(team_change_allowed(Some(EXPECTED_TEAM), Some(EXPECTED_TEAM)));
        assert!(team_change_allowed(None, None));
        // The first notarized release may update an ad-hoc install...
        assert!(team_change_allowed(None, Some(EXPECTED_TEAM)));
        // ...but never the reverse, and never a move between teams.
        assert!(!team_change_allowed(Some(EXPECTED_TEAM), None));
        assert!(!team_change_allowed(Some("OTHER"), None));
        assert!(!team_change_allowed(Some("OTHER"), Some(EXPECTED_TEAM)));
        assert!(!team_change_allowed(None, Some("OTHER")));
    }

    #[test]
    fn a_target_is_chosen_and_validated() {
        let Some(first) = targets().first().copied() else { return; };
        let mut assets = BTreeMap::new();
        assets.insert(first.to_owned(), Asset {
            url: "https://example.com/app.zip".into(),
            size: 10,
            sha256: "a".repeat(64),
        });
        assert!(target(&assets).is_some());
        assert!(validate_asset(&assets[first]).is_ok());
        let bad = Asset { url: "http://example.com/app.zip".into(), size: 10, sha256: "a".repeat(64) };
        assert!(validate_asset(&bad).is_err());
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_selects_the_windows_x64_target() {
        assert_eq!(targets(), &["windows-x64"]);
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn a_signed_manifest_offers_the_archive() {
        // Generated once with `openssl genpkey -algorithm ed25519`; signed with `pkeyutl -rawin`.
        const KEY: &str = "0ss3AiMYeFPXK4emtfFwUGxfWt4pbFOubbnTzCp/YGA=";
        const SIG: &str = "4IlGLNghIkoc9tyvHOT40BsnqLdndwxfqftWZYjqktBV2/Aw22gX7IqkeN6HJlw/NK70Lk2bcp+4iaUv758PBA==";
        const JSON: &[u8] = br#"{"schema":1,"app":"app.splice.desktop","channel":"stable","version":"0.2.0","build":"42","notes_url":"https://example.com/notes","targets":{"macos-arm64":{"url":"https://example.com/Splice-0.2.0-macos-arm64.zip","size":123,"sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}}}"#;
        let config = Config { feed: "file:///unused".into(), key: decode_key(KEY).unwrap(), channel: "stable".into() };
        let running = Running { version: Version::parse("0.1.0").unwrap(), build: "1".into(), commit: String::new() };
        let Outcome::Available(update) = check_manifest_against(JSON, SIG.as_bytes(), &config, &running).unwrap() else {
            panic!("expected an available update");
        };
        assert_eq!(update.version, "0.2.0");
        assert_eq!(update.target.name, "macos-arm64");
        assert_eq!(update.target.size, 123);

        let mut tampered = JSON.to_vec();
        tampered[20] ^= 1;
        assert!(check_manifest_against(&tampered, SIG.as_bytes(), &config, &running).is_err());
    }

    /// End-to-end check against a live release, run only when pointed at one:
    ///
    /// ```sh
    /// SPLICE_UPDATE_TEST_FEED=https://example.com/latest.json \
    /// SPLICE_UPDATE_TEST_PUBKEY=<base64> \
    ///   cargo test --lib update::tests::a_published_feed_verifies
    /// ```
    #[test]
    fn a_published_feed_verifies() {
        let (Ok(feed), Ok(key)) = (
            std::env::var("SPLICE_UPDATE_TEST_FEED"),
            std::env::var("SPLICE_UPDATE_TEST_PUBKEY"),
        ) else {
            return;
        };
        let config = Config {
            feed,
            key: decode_key(&key).expect("the test key is 32-byte base64"),
            channel: CHANNEL.into(),
        };
        match check_feed(&config).expect("the published feed verifies") {
            Outcome::Current(version) => assert!(version.starts_with(env!("CARGO_PKG_VERSION")), "{version}"),
            Outcome::Available(update) => panic!("a newer release than this build: {}", update.version),
        }
    }

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }
}
