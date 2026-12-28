#!/usr/bin/env python3
"""Generate Splice's third-party notices from what each edition actually ships.

Inputs:
  * Cargo.lock / cargo metadata / `cargo tree --target <triple> --edges normal,build`
    for the crates compiled into each edition, and the crate sources in the Cargo
    registry or Rune's git checkout for their licence files and copyright lines.
  * scripts/native-libraries.json for the pinned Homebrew libraries bundled in the
    macOS app, plus the matching Homebrew recipe copies in
    scripts/third-party-formulae/.
  * scripts/licenses/*.txt for the canonical full licence texts, extracted verbatim
    from the real licence files (see scripts/licenses/PROVENANCE.md).

Outputs (committed so builds never need the registry or Homebrew):
  THIRD-PARTY-NOTICES.txt       Desktop (macOS) edition — shipped in the app bundle,
                                beside the DMG and in release assets.
  THIRD-PARTY-NOTICES.web.txt   Web edition — served as /third-party-notices.txt.
  THIRD-PARTY-NOTICES.ios.txt   iOS edition — bundled in the iOS app resources.

This script fails loudly if a crate selected for an edition has no licence
expression, a licence with no full text, or no resolvable copyright notice; and if
a bundled dylib is not covered by scripts/native-libraries.json.
"""

from __future__ import annotations

import argparse
import copy
import hashlib
import json
import os
import re
import subprocess
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
LICENSES_DIR = ROOT / "scripts" / "licenses"
NATIVE_JSON = ROOT / "scripts" / "native-libraries.json"
FORMULAE_DIR = ROOT / "scripts" / "third-party-formulae"
REPO_URL = "https://github.com/LeoSM-07/splice"
RUNE_URL = "https://github.com/anomalyco/rune"
RUNE_REV = "2d290c880c392249b4452c8865fdda2c8ea63514"

EDITIONS = {
    "desktop": {"title": "Desktop / macOS", "triple": "aarch64-apple-darwin", "out": "THIRD-PARTY-NOTICES.txt"},
    "web": {"title": "Web / wasm32", "triple": "wasm32-unknown-unknown", "out": "THIRD-PARTY-NOTICES.web.txt"},
    "ios": {"title": "iOS / arm64", "triple": "aarch64-apple-ios", "out": "THIRD-PARTY-NOTICES.ios.txt"},
}

# SPDX ids that share one canonical licence text file and one grouped section.
TEXT_FILE_ALIASES = {
    "GPL-2.0-only": "GPL-2.0",
    "GPL-2.0-or-later": "GPL-2.0",
    "GPL-3.0-only": "GPL-3.0",
    "GPL-3.0-or-later": "GPL-3.0",
    "LGPL-2.1-only": "LGPL-2.1",
    "LGPL-2.1-or-later": "LGPL-2.1",
    "LGPL-2.0-or-later": "LGPL-2.0",
    "LGPL-3.0-only": "LGPL-3.0",
    "LGPL-3.0-or-later": "LGPL-3.0",
    "MPL-1.1+": "MPL-1.1",
    "Apache-2.0 WITH LLVM-exception": "Apache-2.0-WITH-LLVM-exception",
    "BSD-3-Clause WITH PCRE2-exception": "BSD-3-Clause-WITH-PCRE2-exception",
}

TEXT_DISPLAY = {
    "MIT": "MIT License",
    "Apache-2.0": "Apache License 2.0",
    "Apache-2.0-WITH-LLVM-exception": "Apache License 2.0 with LLVM Exception",
    "BSD-2-Clause": "BSD 2-Clause License",
    "BSD-3-Clause": "BSD 3-Clause License",
    "BSD-2-Clause-Patent": "BSD 2-Clause plus Patent License",
    "BSD-3-Clause-WITH-PCRE2-exception": "BSD 3-Clause License with PCRE2 Exception",
    "ISC": "ISC License",
    "Zlib": "zlib License",
    "Unlicense": "The Unlicense",
    "0BSD": "BSD Zero Clause License (0BSD)",
    "CC0-1.0": "Creative Commons CC0 1.0 Universal",
    "BSL-1.0": "Boost Software License 1.0",
    "MIT-0": "MIT No Attribution (MIT-0)",
    "CDLA-Permissive-2.0": "Community Data License Agreement - Permissive - 2.0",
    "Unicode-3.0": "Unicode License V3 (Unicode-3.0)",
    "MPL-1.1": "Mozilla Public License 1.1",
    "OFL-1.1": "SIL Open Font License 1.1",
    "FTL": "FreeType License (FTL)",
    "IJG": "Independent JPEG Group License (IJG)",
    "libpng-2.0": "PNG Reference Library License v2 (libpng-2.0)",
    "WTFPL": "Do What The Fuck You Want To Public License 2.0 (WTFPL)",
    "HPND-sell-variant": "Historical Permission Notice and Disclaimer - sale variant",
    "MIT-Modern-Variant": "MIT License - Modern Variant",
    "LicenseRef-Homebrew-public-domain": "Public Domain (Homebrew LicenseRef: public_domain)",
    "LGPL-2.0": "GNU Library General Public License v2.0 (LGPL-2.0)",
    "LGPL-2.1": "GNU Lesser General Public License v2.1 (LGPL-2.1)",
    "LGPL-3.0": "GNU Lesser General Public License v3.0 (LGPL-3.0)",
    "GPL-2.0": "GNU General Public License v2.0 (GPL-2.0)",
    "GPL-3.0": "GNU General Public License v3.0 (GPL-3.0)",
}

TEXT_ORDER = [
    "MIT", "Apache-2.0", "Apache-2.0-WITH-LLVM-exception", "BSD-2-Clause", "BSD-3-Clause",
    "BSD-2-Clause-Patent", "BSD-3-Clause-WITH-PCRE2-exception", "ISC", "Zlib", "Unlicense",
    "0BSD", "CC0-1.0", "BSL-1.0", "MIT-0", "CDLA-Permissive-2.0", "Unicode-3.0",
    "MPL-1.1", "OFL-1.1", "FTL", "IJG", "libpng-2.0", "WTFPL", "HPND-sell-variant",
    "MIT-Modern-Variant", "LicenseRef-Homebrew-public-domain", "LGPL-2.0", "LGPL-2.1",
    "LGPL-3.0", "GPL-2.0", "GPL-3.0",
]

# Crates published without a LICENSE file in the crate tarball. Copyright lines
# come from the crate's authors field when present; these entries cover the ones
# whose Cargo.toml authors list is empty, or whose repository LICENSE has a
# specific copyright holder (verified against the upstream repository LICENSE).
FALLBACK_COPYRIGHT = {
    "accesskit": "Copyright (c) The AccessKit contributors",
    "accesskit_consumer": "Copyright (c) The AccessKit contributors",
    "alloc-stdlib": "Copyright (c) 2016 Dropbox, Inc.",
    "block2": "Copyright (c) Steven Sheldon and Mads Marquart",
    "dispatch": "Copyright (c) Steven Sheldon",
    "dispatch2": "Copyright (c) Mads Marquart and Mary",
    "objc-sys": "Copyright (c) Mads Marquart and contributors",
    "objc2": "Copyright (c) Mads Marquart and contributors",
    "objc2-encode": "Copyright (c) Mads Marquart and contributors",
    "profiling": "Copyright (c) 2020 Philip Degarmo and other contributors",
    "spirv": "Copyright (c) Lei Zhang and the rspirv contributors",
    "taffy": "Copyright (c) 2018 Visly Inc.; Copyright (c) 2026 Taffy Authors",
    "rune-accesskit-macos": "Copyright (c) The AccessKit contributors",
    "ar_archive_writer": "Copyright (c) the ar_archive_writer authors and contributors",
    "image-webp": "Copyright (c) the image-webp authors and contributors",
    "linebender_resource_handle": "Copyright (c) the Linebender contributors",
    "pin-project": "Copyright (c) Taiki Endo and contributors",
    "pin-project-internal": "Copyright (c) Taiki Endo and contributors",
    "pin-project-lite": "Copyright (c) Taiki Endo and contributors",
    "portable-atomic": "Copyright (c) Taiki Endo and contributors",
    "raw-window-metal": "Copyright (c) the raw-window-metal authors and contributors",
    "serde_json": "Copyright (c) Serde Developers",
    "webpki-roots": "Copyright (c) the webpki-roots authors and contributors",
}
for _objc2 in (
    "objc2-app-kit", "objc2-av-foundation", "objc2-cloud-kit", "objc2-contacts",
    "objc2-core-audio", "objc2-core-audio-types", "objc2-core-data", "objc2-core-foundation",
    "objc2-core-graphics", "objc2-core-image", "objc2-core-location", "objc2-core-media",
    "objc2-core-services", "objc2-core-text", "objc2-core-video", "objc2-foundation",
    "objc2-io-surface", "objc2-link-presentation", "objc2-media-player", "objc2-metal",
    "objc2-quartz-core", "objc2-symbols", "objc2-ui-kit", "objc2-uniform-type-identifiers",
    "objc2-user-notifications",
):
    FALLBACK_COPYRIGHT.setdefault(_objc2, "Copyright (c) Mads Marquart and contributors")

COPYRIGHT_LINE_RE = re.compile(r"^\s*(?:[#/*;>-]+\s*)?(?:copyright(?:\s*\(c\))?|©)\s*[:©]?\s*\S", re.I)
COPYRIGHT_REJECT = (
    "[yyyy]", "<year>", "<copyright", "related rights", "copyright holder", "copyright owner",
    "copyright notice", "copyright law", "copyright license", "copyright permission",
    "copyrighted", "no copyright", "copyright interest", "copyright in", "copyright of",
    "copyright to", "copyright and related", "copyright as", "copyright is", "copyrighted work",
    "copyright 2015 the chromium authors",  # handled separately for Rune's embedded cursors
)


def fail(msg: str) -> None:
    raise SystemExit(f"notices: error: {msg}")


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def normalize_expr(expr: str) -> str:
    # Legacy crates.io slash syntax means OR; every expression in Cargo.toml uses it that way.
    e = re.sub(r"\s+", " ", expr.replace("/", " OR ")).strip()
    return e


def license_ids(expr: str) -> list[str]:
    """Return the licence identifiers (with WITH-exception combined) in an SPDX expression."""
    e = normalize_expr(expr)
    tokens = re.findall(r"\(|\)|[A-Za-z0-9][A-Za-z0-9.+:\-]*", e)
    if not tokens:
        fail(f"empty licence expression {expr!r}")
    out: list[str] = []
    depth = 0
    i = 0
    while i < len(tokens):
        t = tokens[i]
        if t == "(":
            depth += 1
            i += 1
            continue
        if t == ")":
            depth -= 1
            if depth < 0:
                fail(f"unbalanced licence expression {expr!r}")
            i += 1
            continue
        if t in ("AND", "OR"):
            i += 1
            continue
        if t == "WITH":
            fail(f"dangling WITH in licence expression {expr!r}")
        if i + 2 < len(tokens) and tokens[i + 1] == "WITH":
            if i + 2 >= len(tokens) or tokens[i + 2] in ("AND", "OR", "(", ")", "WITH"):
                fail(f"bad WITH in licence expression {expr!r}")
            key = f"{t} WITH {tokens[i + 2]}"
            i += 3
        else:
            key = t
            i += 1
        if key not in out:
            out.append(key)
    if depth != 0:
        fail(f"unbalanced licence expression {expr!r}")
    return out


def text_key(lic: str) -> str:
    return TEXT_FILE_ALIASES.get(lic, lic)


def license_text(lic: str) -> str:
    key = text_key(lic)
    path = LICENSES_DIR / f"{key}.txt"
    if not path.is_file():
        fail(f"no full licence text for '{lic}' (expected {path})")
    text = path.read_text(encoding="utf-8").replace("\r\n", "\n").replace("\r", "\n").strip()
    if not text:
        fail(f"licence text file {path} is empty")
    return text + "\n"


def clean_copyright_line(line: str) -> str:
    s = line.strip()
    s = re.sub(r"^(?:/\*+|//+|#+|;+|\*+|-+)\s*", "", s)
    s = re.sub(r"\s*\*/\s*$", "", s)
    return re.sub(r"\s+", " ", s).strip()


def copyright_lines_from_files(files: list[Path]) -> list[str]:
    out: list[str] = []
    for path in files:
        try:
            text = path.read_text(encoding="utf-8", errors="replace")
        except OSError:
            continue
        for raw in text.splitlines():
            if not COPYRIGHT_LINE_RE.match(raw):
                continue
            line = clean_copyright_line(raw)
            low = line.lower()
            if any(bad in low for bad in COPYRIGHT_REJECT):
                continue
            if len(line) > 300:
                continue
            if line not in out:
                out.append(line)
    return out


def find_license_files(pkg_dir: Path) -> list[Path]:
    files = []
    if not pkg_dir.is_dir():
        return files
    for p in sorted(pkg_dir.iterdir()):
        if p.is_file() and re.match(r"(?i)^(licen[cs]e|copying|copyright|notice|unlicense)", p.name):
            files.append(p)
    return files


def cargo_metadata() -> dict:
    cargo = os.environ.get("CARGO")
    if not cargo:
        rustup = Path.home() / ".rustup/toolchains/1.99.1-aarch64-apple-darwin/bin/cargo"
        cargo = str(rustup) if rustup.is_file() else "cargo"
    try:
        out = subprocess.check_output(
            [cargo, "metadata", "--format-version", "1", "--locked", "--offline"],
            cwd=ROOT, text=True, stderr=subprocess.PIPE,
        )
    except FileNotFoundError:
        fail("cargo not found (set CARGO or install Rust 1.99.1)")
    except subprocess.CalledProcessError as e:
        fail(f"cargo metadata failed: {e.stderr.strip()}")
    return json.loads(out)


def target_packages(triple: str, meta: dict) -> list[dict]:
    cargo = os.environ.get("CARGO")
    if not cargo:
        rustup = Path.home() / ".rustup/toolchains/1.99.1-aarch64-apple-darwin/bin/cargo"
        cargo = str(rustup) if rustup.is_file() else "cargo"
    try:
        out = subprocess.check_output(
            [cargo, "tree", "--locked", "--offline", "--package", "splice", "--target", triple,
             "--edges", "normal,build", "--prefix", "none", "--format", "{p}"],
            cwd=ROOT, text=True, stderr=subprocess.PIPE,
        )
    except subprocess.CalledProcessError as e:
        fail(f"cargo tree --target {triple} failed: {e.stderr.strip()}")
    wanted: list[tuple[str, str]] = []
    for raw in out.splitlines():
        line = raw.strip()
        if not line:
            continue
        m = re.match(r"^(\S+) v(\S+)", line)
        if not m:
            fail(f"could not parse cargo tree line: {line!r}")
        key = (m.group(1), m.group(2))
        if key not in wanted:
            wanted.append(key)
    by_key: dict[tuple[str, str], list[dict]] = {}
    for p in meta["packages"]:
        by_key.setdefault((p["name"], p["version"]), []).append(p)
    result = []
    for key in wanted:
        matches = by_key.get(key, [])
        if not matches:
            fail(f"cargo tree selected {key[0]} {key[1]} for {triple} but cargo metadata lacks it")
        if len(matches) > 1:
            # Same name/version from different sources is ambiguous; keep those matching the lock uniquely.
            sources = {m.get("source") for m in matches}
            if len(sources) > 1:
                fail(f"ambiguous package {key[0]} {key[1]} for {triple}: {sources}")
        result.append(matches[0])
    return result


RUNE_VENDOR_DIR = (ROOT / "third_party" / "rune").resolve()


def is_vendored_rune_path(pkg: dict) -> bool:
    """True for the local path packages vendored under third_party/rune/ (Cargo `[patch]`)."""
    if pkg.get("source"):
        return False
    try:
        Path(pkg["manifest_path"]).resolve().relative_to(RUNE_VENDOR_DIR)
    except (OSError, ValueError):
        return False
    return True


def is_rune_git(pkg: dict) -> bool:
    src = pkg.get("source") or ""
    return src.startswith("git+https://github.com/anomalyco/rune") or is_vendored_rune_path(pkg)


def is_rune_workspace_crate(pkg: dict) -> bool:
    if not is_rune_git(pkg):
        return False
    mp = Path(pkg["manifest_path"])
    parts = mp.parts
    try:
        i = parts.index("crates")
    except ValueError:
        return False
    # Rune's workspace members live under <checkout>/crates/<crate>/Cargo.toml
    return mp.parent.parent.name == "crates"


def crate_entries(meta: dict, pkgs: list[dict], lock: dict, edition: str) -> tuple[list[dict], list[dict]]:
    lock_keys = {(p["name"], p["version"]) for p in lock["package"]}
    rune_pkgs: list[dict] = []
    third_party: list[dict] = []
    workspace_members = set(meta.get("workspace_members", []))
    for pkg in pkgs:
        # Skip Splice's own workspace crates (the app, splice-core and splice-ffi).
        if pkg["name"] == "splice" or pkg.get("id") in workspace_members:
            continue
        key = (pkg["name"], pkg["version"])
        if key not in lock_keys:
            fail(f"{key[0]} {key[1]} selected for {edition} is not in Cargo.lock")
        if is_rune_workspace_crate(pkg):
            rune_pkgs.append(pkg)
            continue
        third_party.append(pkg)

    entries = []
    for pkg in sorted(third_party, key=lambda p: (p["name"].lower(), p["version"])):
        name, version = pkg["name"], pkg["version"]
        raw_lic = pkg.get("license")
        if not raw_lic:
            fail(f"crate {name} {version} ({edition}) has no license expression in Cargo.toml")
        expr = normalize_expr(raw_lic)
        ids = license_ids(expr)
        for lic in ids:
            license_text(lic)
        pkg_dir = Path(pkg["manifest_path"]).parent
        lic_files = find_license_files(pkg_dir)
        if not lic_files:
            # Rune workspace crates are excluded above; git vendored crates can live under vendor/.
            if name in FALLBACK_COPYRIGHT:
                copyright = [FALLBACK_COPYRIGHT[name]]
            elif pkg.get("authors"):
                copyright = ["Copyright (c) " + "; ".join(pkg["authors"])]
            else:
                fail(f"crate {name} {version} ({edition}) has no license file and no fallback copyright; add it to FALLBACK_COPYRIGHT")
        else:
            for f in lic_files:
                if f.stat().st_size == 0:
                    fail(f"crate {name} {version} has empty licence file {f}")
            copyright = copyright_lines_from_files(lic_files)
            if not copyright:
                if name in FALLBACK_COPYRIGHT:
                    copyright = [FALLBACK_COPYRIGHT[name]]
                elif pkg.get("authors"):
                    copyright = ["Copyright (c) " + "; ".join(pkg["authors"])]
                else:
                    fail(f"crate {name} {version} ({edition}) licence files contain no copyright line and authors is empty; add it to FALLBACK_COPYRIGHT")
        repo = pkg.get("repository") or ""
        src = pkg.get("source") or ""
        if repo:
            source = repo
        elif src.startswith("git+") or is_rune_git(pkg):
            # Rune git checkout (vendored packages) or local third_party/rune path copy.
            source = f"{RUNE_URL}/tree/{RUNE_REV}"
        elif src.startswith("registry+"):
            source = f"https://crates.io/crates/{name}/{version}"
        else:
            source = f"https://crates.io/crates/{name}"
        if is_rune_git(pkg) and repo:
            source += f" (vendored in Rune {RUNE_REV[:7]})"
        entries.append({
            "kind": "crate", "name": name, "version": version, "license": expr,
            "ids": ids, "copyright": copyright, "source": source,
        })

    rune_names = sorted({p["name"] for p in rune_pkgs})
    return entries, rune_pkgs, rune_names


def load_native() -> dict:
    if not NATIVE_JSON.is_file():
        fail(f"missing {NATIVE_JSON}")
    data = json.loads(NATIVE_JSON.read_text(encoding="utf-8"))
    formulae = data.get("formulae") or []
    stems: list[str] = []
    for f in formulae:
        rf = FORMULAE_DIR / f["formula_file"]
        if not rf.is_file():
            fail(f"missing Homebrew recipe copy {rf}")
        if sha256_file(rf) != f["formula_sha256"]:
            fail(f"Homebrew recipe copy {rf} does not match scripts/native-libraries.json sha256")
        if not f.get("source_url"):
            fail(f"native component {f['formula']} {f['version']} has no source URL")
        if not (f.get("source_sha256") or f.get("source_revision")):
            fail(f"native component {f['formula']} {f['version']} has no source checksum or revision")
        for lic in license_ids(f["license"]):
            license_text(lic)
        if not f.get("copyright"):
            fail(f"native component {f['formula']} has no copyright notice")
        for stem in f["dylibs"]:
            if not stem or stem.endswith(".dylib") or "/" in stem:
                fail(f"native component {f['formula']} has invalid dylib stem {stem!r}; use the stable library name without a version suffix or .dylib")
            if stem not in stems:
                stems.append(stem)
        for ec in f.get("embedded_components", []):
            for lic in license_ids(ec["license"]):
                license_text(lic)
            if not ec.get("source_url") or not ec.get("copyright"):
                fail(f"embedded component {ec.get('name')} missing source/copyright")
    expected = sorted(stems)
    if len(expected) != len(set(expected)):
        fail("duplicate dylib stem in native-libraries.json")
    return data


DYLIB_SUFFIX_RE = re.compile(r"^[0-9]+(?:\.[0-9]+)*$")


def inventory_stems(native: dict) -> list[str]:
    return sorted({stem for f in native["formulae"] for stem in f["dylibs"]})


def stem_for_dylib(name: str, stems: list[str]) -> str | None:
    """Match a bundled dylib filename to the inventory's stable name stem.

    The version suffix after the stem is ignored, so libx265.217.dylib and
    libx265.224.dylib both match the stem libx265, while a new library name still
    has no match. Stems that contain dots (libglib-2.0, libluajit-5.1) are kept
    intact as long as the suffix is numeric dot-separated version components.
    """
    base = Path(name).name
    if not base.endswith(".dylib"):
        return None
    part = base[: -len(".dylib")]
    matches = []
    for stem in stems:
        if part == stem:
            matches.append(stem)
        elif part.startswith(stem + ".") and DYLIB_SUFFIX_RE.fullmatch(part[len(stem) + 1 :]):
            matches.append(stem)
    if len(matches) > 1:
        fail(f"bundled dylib {name} matches more than one inventory stem: {matches}")
    return matches[0] if matches else None


def revision_from_version(version: str) -> int:
    m = re.search(r"_(\d+)$", version)
    return int(m.group(1)) if m else 0


def brew_installed_info(formulae: list[str]) -> dict:
    env = os.environ.copy()
    env.setdefault("HOMEBREW_NO_AUTO_UPDATE", "1")
    env.setdefault("HOMEBREW_NO_INSTALL_CLEANUP", "1")
    try:
        out = subprocess.check_output(
            ["brew", "info", "--json=v2", *formulae],
            text=True, stderr=subprocess.PIPE, env=env,
        )
    except FileNotFoundError:
        fail("Homebrew 'brew' not found (needed to resolve native library versions)")
    except subprocess.CalledProcessError as e:
        fail(f"brew info --json=v2 failed: {e.stderr.strip()}")
    return json.loads(out)


def brew_cellar() -> Path:
    try:
        out = subprocess.check_output(["brew", "--cellar"], text=True, stderr=subprocess.DEVNULL)
    except (FileNotFoundError, subprocess.CalledProcessError) as e:
        fail(f"could not locate the Homebrew Cellar: {e}")
    return Path(out.strip())


def installed_versions(entry: dict) -> list[str]:
    out: list[str] = []
    for ins in entry.get("installed") or []:
        version = str(ins.get("version") or "").strip()
        if version and version not in out:
            out.append(version)
    return out


def keg_matching_dylibs(cellar: Path, formula: str, version: str, stems: list[str]) -> dict[str, str] | None:
    libdir = cellar / formula / version / "lib"
    if not libdir.is_dir():
        return None
    found: dict[str, list[str]] = {}
    for p in sorted(libdir.iterdir()):
        if not p.is_file() or p.is_symlink() or not p.name.endswith(".dylib"):
            continue
        stem = stem_for_dylib(p.name, stems)
        if stem is None:
            continue
        found.setdefault(stem, []).append(p.name)
    if not all(stem in found for stem in stems):
        return None
    out: dict[str, str] = {}
    for stem in stems:
        names = found[stem]
        if len(names) != 1:
            fail(f"multiple installed dylibs for {formula} stem {stem} in {libdir}: {names}")
        out[stem] = names[0]
    return out


def choose_installed_version(name: str, entry: dict, stems: list[str], cellar: Path, actual_files: list[str] | None = None) -> str:
    versions = installed_versions(entry)
    if not versions:
        fail(f"Homebrew formula {name} is not installed; cannot describe bundled libraries")
    if actual_files:
        for version in reversed(versions):
            libdir = cellar / name / version / "lib"
            if all((libdir / fname).exists() for fname in actual_files):
                return version
    for version in reversed(versions):
        if keg_matching_dylibs(cellar, name, version, stems) is not None:
            return version
    return versions[-1]


def apply_homebrew_native(native: dict, brew_json: dict, cellar: Path, actual_by_formula: dict[str, list[str]] | None = None) -> dict:
    """Return a copy of native inventory with build-host versions, source metadata, recipes and actual dylib filenames."""
    out = copy.deepcopy(native)
    by_name: dict[str, dict] = {}
    for entry in brew_json.get("formulae") or []:
        for key in (entry.get("name"), entry.get("full_name")):
            if key:
                by_name.setdefault(str(key), entry)
    display: dict[str, list[str]] = {}
    for f in out["formulae"]:
        name = f["formula"]
        entry = by_name.get(name)
        if entry is None:
            fail(f"Homebrew metadata missing for {name}")
        stems = list(f["dylibs"])
        actual = actual_by_formula.get(name) if actual_by_formula is not None else None
        if actual is not None:
            if len(actual) != len(stems):
                fail(f"bundled dylibs for {name} do not cover every inventory stem {stems}: {actual}")
            shown = list(actual)
        else:
            version_for_scan = choose_installed_version(name, entry, stems, cellar)
            keg = keg_matching_dylibs(cellar, name, version_for_scan, stems)
            if keg is None:
                fail(f"installed Homebrew keg for {name} {version_for_scan} has no dylibs matching inventory stems {stems}")
            shown = [keg[stem] for stem in stems]
        version = choose_installed_version(name, entry, stems, cellar, actual)
        display[name] = shown
        f["version"] = version
        f["revision"] = revision_from_version(version)
        urls = (entry.get("urls") or {}).get("stable") or {}
        stable = str((entry.get("versions") or {}).get("stable") or "")
        stable_rev = entry.get("revision", 0) or 0
        stable_pkg = f"{stable}_{stable_rev}" if stable_rev else stable
        if stable and version in (stable, stable_pkg):
            url = urls.get("url")
            if url:
                f["source_url"] = str(url)
                checksum = urls.get("checksum")
                if checksum and re.fullmatch(r"[0-9a-fA-F]{64}", str(checksum)):
                    f["source_sha256"] = str(checksum).lower()
                    f["source_revision"] = None
                else:
                    revision = urls.get("revision")
                    if revision:
                        f["source_revision"] = str(revision)
                        f["source_sha256"] = None
        recipe_name = f"{name}-{version}.rb"
        recipe_path = FORMULAE_DIR / recipe_name
        if not recipe_path.is_file():
            keg_recipe = cellar / name / version / ".brew" / f"{name}.rb"
            if keg_recipe.is_file():
                recipe_path.write_bytes(keg_recipe.read_bytes())
            else:
                fail(f"missing Homebrew recipe copy for {name} {version}; expected {recipe_path}")
        f["formula_file"] = recipe_name
        f["formula_sha256"] = sha256_file(recipe_path)
    out["display_dylibs"] = display
    return out


def native_entries(native: dict, display_dylibs: dict[str, list[str]] | None = None) -> list[dict]:
    entries = []
    # Key playback libraries first so the page opens with what matters most; then alphabetical.
    priority = ["mpv", "ffmpeg", "libplacebo", "libass", "rubberband", "luajit", "libbluray", "libudfread", "uchardet", "shaderc"]
    formulae = sorted(native["formulae"], key=lambda f: (priority.index(f["formula"]) if f["formula"] in priority else len(priority), f["formula"].lower()))
    shown_by_formula = display_dylibs or native.get("display_dylibs") or {}
    for f in formulae:
        shown = shown_by_formula.get(f["formula"]) or [f"{stem}*.dylib" for stem in f["dylibs"]]
        source = f["source_url"]
        extra = []
        if f.get("source_sha256"):
            extra.append(f"SHA-256 {f['source_sha256']}")
        if f.get("source_revision"):
            extra.append(f"commit {f['source_revision']}")
        if extra:
            source += " (" + "; ".join(extra) + ")"
        entries.append({
            "kind": "native", "formula": f["formula"], "name": f["formula"], "version": f["version"],
            "license": f["license"], "ids": license_ids(f["license"]), "copyright": f["copyright"],
            "source": source, "description": f.get("description", ""), "homepage": f.get("homepage", ""),
            "dylibs": shown, "notes": f.get("notes", ""), "patches": f.get("patches", []),
            "formula_file": f["formula_file"], "formula_sha256": f["formula_sha256"],
            "formula_api_url": f["formula_api_url"], "revision": f.get("revision", 0),
        })
        for ec in f.get("embedded_components", []):
            src = ec["source_url"]
            if ec.get("source_revision"):
                src += f" (commit {ec['source_revision']})"
            entries.append({
                "kind": "native_embedded", "name": ec["name"], "version": ec["version"],
                "license": ec["license"], "ids": license_ids(ec["license"]),
                "copyright": ec["copyright"], "source": src, "notes": ec.get("notes", ""),
                "parent": f["formula"], "parent_dylibs": shown,
            })
    return entries


def common_entries(edition: str, rune_names: list[str], rune_copyright: str, cargo_version: str) -> list[dict]:
    return [
        {
            "kind": "splice", "name": "Splice", "version": cargo_version, "license": "MIT",
            "ids": ["MIT"], "copyright": ["Copyright (c) 2026 Léo Mindlin"],
            "source": f"{REPO_URL} (tag v{cargo_version})",
            "notes": "Splice's own source code and assets are released under the MIT License (LICENSE in the repository and bundled with the app).",
        },
        {
            "kind": "rune", "name": "Rune", "version": f"git {RUNE_REV[:7]} ({RUNE_REV})", "license": "MIT",
            "ids": ["MIT"], "copyright": [rune_copyright],
            "source": f"{RUNE_URL}/tree/{RUNE_REV}",
            "crates": rune_names,
            "notes": (
                "Rust-native UI framework and runtime. Crates compiled into this edition: " + ", ".join(rune_names) + ". "
                "Rune's embedded font assets are listed under UI & fonts. "
                "No spell-check wasm module or Hunspell dictionaries are bundled by Splice "
                "(macOS uses the system NSSpellChecker; the web build does not copy Rune's spell.wasm or spell/*.aff/.dic). "
                "Rune's math typesetting assets (KaTeX fonts and RaTeX) are not enabled in Splice's feature set. "
                "Splice builds the rune-host, rune-devtools, rune-media-surface, rune-render-core, rune-runtime and rune-window crates "
                "from a local copy in third_party/rune/ carrying Splice's macOS EDR headroom, image-upload, accessibility-probe, display-pacing, frame-deadline, grid-motion, cursor-reentry and full-screen-transition patches "
                "(third_party/rune/PATCHES.md); parts of the window headroom plumbing came upstream in "
                "Rune's HDR headroom commit, the rest is not upstreamed."
            ),
        },
        {
            "kind": "asset", "name": "Chromium Windows cursor bitmaps (embedded in Rune)", "version": f"Rune {RUNE_REV[:7]}",
            "license": "BSD-3-Clause", "ids": ["BSD-3-Clause"], "copyright": ["Copyright 2015 The Chromium Authors"],
            "source": "https://chromium.googlesource.com/chromium/src/+/refs/heads/main/ui/resources/cursors",
            "notes": "PNG cursor bitmaps embedded in Rune's source for Windows cursor fallbacks; included in Rune's THIRD_PARTY_NOTICES.md (BSD-3-Clause).",
        },
        {
            "kind": "font", "name": "Inter", "version": f"Rune {RUNE_REV[:7]} embedded assets", "license": "OFL-1.1",
            "ids": ["OFL-1.1"],
            "copyright": ["Copyright (c) 2016 The Inter Project Authors (https://github.com/rsms/inter)"],
            "source": "https://github.com/rsms/inter",
            "notes": (
                "UI typeface bundled with Rune's text stack (Inter-Regular, Inter-Medium, Inter-SemiBold). "
                + ("Web: a Latin/Greek/Cyrillic subset is compiled into the wasm and full Inter-*.ttf faces are copied beside app.js."
                   if edition == "web" else "Desktop/iOS: full faces are embedded in the binary.")
            ),
        },
        {
            "kind": "font", "name": "IBM Plex Mono", "version": f"Rune {RUNE_REV[:7]} embedded assets", "license": "OFL-1.1",
            "ids": ["OFL-1.1"], "copyright": ['Copyright © 2017 IBM Corp. with Reserved Font Name "Plex"'],
            "source": "https://github.com/IBM/plex",
            "notes": "IBMPlexMono-Regular bundled with Rune's embedded fonts and used for monospace text.",
        },
        {
            "kind": "asset", "name": "Unicode Character Database and Unicode data files", "version": "Unicode 15+ / ICU4X compiled data",
            "license": "Unicode-3.0", "ids": ["Unicode-3.0"], "copyright": ["Copyright © 1991-2026 Unicode, Inc."],
            "source": "https://www.unicode.org/copyright.html",
            "notes": (
                "Unicode character properties and data compiled into the ICU4X crates (icu_*), unicode-ident, "
                "Rune/Parley's text stack and libunibreak. Unicode and the Unicode Logo are trademarks of Unicode, Inc."
            ),
        },
        {
            "kind": "trademark", "name": "Jellyfin", "version": "—", "license": "Trademark", "ids": [],
            "copyright": ["Jellyfin is a trademark of the Jellyfin project and its respective owners."],
            "source": "https://jellyfin.org",
            "notes": "Splice is an independent client, not affiliated with, endorsed by, or sponsored by the Jellyfin project.",
        },
    ]


def web_entry() -> dict:
    return {
        "kind": "web", "name": "hls.js", "version": "1.6.15", "license": "Apache-2.0",
        "ids": ["Apache-2.0"],
        "copyright": [
            "Copyright (c) 2017 Dailymotion (http://www.dailymotion.com)",
            "Copyright (c) 2013-2015 Brightcove (portions derived from videojs-contrib-hls)",
        ],
        "source": "https://github.com/video-dev/hls.js/tree/v1.6.15",
        "notes": "HLS playback in the web edition. Vendored as hls.light.min.js by scripts/web-build.sh (SHA-256 9467b9a3278bce740773e59423409a02fbcbb8dc668371f17198b18c2a1ab336).",
    }


def copyleft_native(native: dict) -> list[dict]:
    out = []
    for f in native["formulae"]:
        ids = set(license_ids(f["license"]))
        if any(i.startswith(("GPL", "LGPL", "MPL")) for i in ids):
            out.append(f)
    return sorted(out, key=lambda f: f["formula"].lower())


def format_entry(e: dict) -> str:
    if e["kind"] == "crate":
        lines = [f"{e['name']} {e['version']} — {e['license']}"]
        for c in e["copyright"]:
            lines.append(f"  Copyright: {c}")
        lines.append(f"  Source: {e['source']}")
        return "\n".join(lines)
    if e["kind"] == "native":
        lines = [f"{e['name']} {e['version']} — {e['license']}"]
        if e.get("description"):
            lines.append(f"  Description: {e['description']}")
        for c in e["copyright"]:
            lines.append(f"  Copyright: {c}")
        lines.append(f"  Bundled files: {', '.join(e['dylibs'])}")
        lines.append(f"  Source: {e['source']}")
        rev = f", revision {e['revision']}" if e.get("revision") else ""
        lines.append(
            f"  Homebrew: {e['formula']} {e['version']}{rev}; recipe {e['formula_file']} "
            f"(SHA-256 {e['formula_sha256']}); {e['formula_api_url']}"
        )
        if e.get("patches"):
            parts = []
            for p in e["patches"]:
                if p.get("url"):
                    s = p["url"]
                    if p.get("sha256"):
                        s += f" (SHA-256 {p['sha256']})"
                    if p.get("type"):
                        s += f" [{p['type']}]"
                    parts.append(s)
                elif p.get("file"):
                    parts.append(f"{p['file']} (patch included in recipe)")
                elif p.get("inline"):
                    parts.append(p["inline"])
            lines.append("  Patches: " + "; ".join(parts))
        if e.get("notes"):
            lines.append(f"  Note: {e['notes']}")
        return "\n".join(lines)
    if e["kind"] == "native_embedded":
        lines = [f"{e['name']} {e['version']} — {e['license']}"]
        for c in e["copyright"]:
            lines.append(f"  Copyright: {c}")
        lines.append(f"  Bundled in: {', '.join(e['parent_dylibs'])} (embedded static code from Homebrew {e['parent']})")
        lines.append(f"  Source: {e['source']}")
        if e.get("notes"):
            lines.append(f"  Note: {e['notes']}")
        return "\n".join(lines)
    if e["kind"] == "rune":
        lines = [f"{e['name']} {e['version']} — {e['license']}"]
        for c in e["copyright"]:
            lines.append(f"  Copyright: {c}")
        lines.append(f"  Source: {e['source']}")
        if e.get("crates"):
            lines.append(f"  Crates ({len(e['crates'])}): " + ", ".join(e["crates"]))
        if e.get("notes"):
            lines.append(f"  Note: {e['notes']}")
        return "\n".join(lines)
    if e["kind"] == "splice":
        lines = [f"{e['name']} {e['version']} — {e['license']}"]
        for c in e["copyright"]:
            lines.append(f"  Copyright: {c}")
        lines.append(f"  Source: {e['source']}")
        if e.get("notes"):
            lines.append(f"  Note: {e['notes']}")
        return "\n".join(lines)
    if e["kind"] in ("font", "asset", "web", "trademark"):
        lines = [f"{e['name']} ({e['version']}) — {e['license']}"]
        for c in e["copyright"]:
            lines.append(f"  Copyright/Notice: {c}")
        lines.append(f"  Source: {e['source']}")
        if e.get("notes"):
            lines.append(f"  Note: {e['notes']}")
        return "\n".join(lines)
    fail(f"unknown entry kind {e['kind']}")


def source_offer_section(native: dict, version: str) -> str:
    copyleft = copyleft_native(native)
    lines = [
        "# Source availability for GPL / LGPL components (Desktop edition)",
        "",
        "The macOS desktop app dynamically links libmpv with Homebrew's GPL-enabled FFmpeg and other",
        "GPL/LGPL libraries. Those libraries remain under their own licences (listed below and in the",
        "Desktop playback section); the GPL/LGPL obligations apply to those libraries and to the",
        "combined work. Splice's own source code is MIT-licensed and is available at",
        f"{REPO_URL} (tag v{version}); scripts/bundle-macos.sh in that repository packages the app and",
        "copies the Homebrew dylibs into Splice.app/Contents/Frameworks.",
        "",
        "The corresponding source code for the GPL, LGPL and MPL components in this build is",
        "available at the public GitHub repository tag above and from the exact upstream URLs below",
        "(each with its SHA-256 checksum or commit id), together with the exact Homebrew recipes and",
        "patches copied into the repository at scripts/third-party-formulae/. The full GPL/LGPL/MPL",
        "licence texts are reproduced at the end of this document. Anyone redistributing this bundle",
        "should keep this source-availability statement and the licence texts with it and make the",
        "corresponding source available for the versions they ship.",
        "",
        "Upstream source for each copyleft component in this build:",
        "",
    ]
    for f in copyleft:
        src = f["source_url"]
        if f.get("source_sha256"):
            src += f" (SHA-256 {f['source_sha256']})"
        if f.get("source_revision"):
            src += f" (commit {f['source_revision']})"
        rev = f" revision {f['revision']}" if f.get("revision") else ""
        lines.append(f"  - {f['formula']} {f['version']}{rev} [{f['license']}]")
        lines.append(f"      Upstream source: {src}")
        lines.append(
            f"      Homebrew recipe: scripts/third-party-formulae/{f['formula_file']} "
            f"(SHA-256 {f['formula_sha256']}); https://formulae.brew.sh/api/formula/{f['formula']}.json"
        )
        for p in f.get("patches", []):
            if p.get("url"):
                lines.append(f"      Patch: {p['url']}" + (f" (SHA-256 {p['sha256']})" if p.get("sha256") else ""))
            elif p.get("file"):
                lines.append(f"      Patch: {p['file']} (embedded in the Homebrew recipe copy)")
            elif p.get("inline"):
                lines.append(f"      Patch: {p['inline']}")
    lines += [
        "",
        "The Homebrew recipes copied under scripts/third-party-formulae/ are the exact .brew/<formula>.rb",
        "files from the Cellar versions listed above; they include every configure/meson/cmake flag and",
        "patch used for the bottles. Upstream source tarballs are unmodified; the recipes list any",
        "patches applied by Homebrew. See docs/licensing.md for build flags, scope and distribution notes.",
    ]
    return "\n".join(lines)


def render_edition(edition: str, meta: dict, lock: dict, native: dict, version: str, display_dylibs: dict[str, list[str]] | None = None) -> tuple[str, dict]:
    cfg = EDITIONS[edition]
    pkgs = target_packages(cfg["triple"], meta)
    crate_entries_, rune_pkgs, rune_names = crate_entries(meta, pkgs, lock, edition)
    # Rune copyright line from the Rune checkout root LICENSE.
    rune_root = Path(rune_pkgs[0]["manifest_path"]).parent.parent.parent if rune_pkgs else None
    rune_copyright = "Copyright (c) 2026 Anomaly"
    if rune_root and (rune_root / "LICENSE").is_file():
        lines = copyright_lines_from_files([rune_root / "LICENSE"])
        if lines:
            rune_copyright = lines[0]
    common = common_entries(edition, rune_names, rune_copyright, version)
    splice_entry = common[0]
    rune_entry = common[1]
    cursor_entry = common[2]
    fonts = common[3:5]
    unicode_entry = common[5]
    trademark = common[6]

    playback_entries: list[dict] = []
    web_entries: list[dict] = []
    if edition == "desktop":
        playback_entries = native_entries(native, display_dylibs)
    if edition == "web":
        web_entries = [web_entry()]

    # Every entry that applies to this edition, in document order.
    sections: list[tuple[str, list[dict]]] = []
    sections.append(("Splice", [splice_entry]))
    if edition == "desktop":
        sections.append(("Desktop playback (macOS bundled libraries)", playback_entries))
    if edition == "web":
        sections.append(("Web playback", web_entries))
    sections.append(("App framework", [rune_entry, cursor_entry]))
    sections.append(("UI & fonts", fonts))
    sections.append(("Unicode data", [unicode_entry]))
    sections.append((f"Rust crates ({len(crate_entries_)})", crate_entries_))
    sections.append(("Trademarks", [trademark]))

    # Collect every licence id referenced by entries and group by canonical text.
    used_ids: list[str] = []
    for _, entries in sections:
        for e in entries:
            for lic in e["ids"]:
                if lic not in used_ids:
                    used_ids.append(lic)
    text_keys: list[str] = []
    ids_by_key: dict[str, list[str]] = {}
    for lic in used_ids:
        k = text_key(lic)
        license_text(lic)
        if k not in ids_by_key:
            ids_by_key[k] = []
            text_keys.append(k)
        ids_by_key[k].append(lic)
    order = {k: i for i, k in enumerate(TEXT_ORDER)}
    text_keys.sort(key=lambda k: (order.get(k, len(TEXT_ORDER)), TEXT_DISPLAY.get(k, k).lower()))

    n_crates = len(crate_entries_)
    n_formulae = len(native["formulae"]) if edition == "desktop" else 0
    n_dylibs = sum(len(f["dylibs"]) for f in native["formulae"]) if edition == "desktop" else 0
    n_embedded = sum(len(f.get("embedded_components", [])) for f in native["formulae"]) if edition == "desktop" else 0

    out: list[str] = []
    out.append(f"# Third-Party Notices — Splice {version} ({cfg['title']} edition)")
    out.append("")
    out.append("This document lists the third-party software and assets distributed with this edition of Splice,")
    out.append("with the licence, copyright notice and source for each component; the full licence texts follow")
    out.append("at the end, grouped by licence. It is generated by scripts/notices.py from Cargo.lock, the crate")
    out.append("sources, scripts/native-libraries.json and scripts/licenses/ — do not edit it by hand.")
    out.append("")
    if edition == "desktop":
        out.append(f"Edition summary: {n_formulae} Homebrew components shipping {n_dylibs} dylibs, ")
        out.append(f"{n_embedded} statically embedded shaderc components, {n_crates} third-party Rust crates,")
        out.append("2 embedded fonts, and Rune itself.")
    elif edition == "web":
        out.append(f"Edition summary: hls.js (vendored), {n_crates} third-party Rust crates compiled to wasm32,")
        out.append("embedded Rune fonts (plus full Inter faces served beside app.js), and Rune itself.")
    else:
        out.append(f"Edition summary: {n_crates} third-party Rust crates compiled for iOS, 2 embedded fonts, and Rune.")
    out.append("")
    out.append("Contents:")
    idx = 1
    for title, entries in sections:
        if title == "Splice":
            out.append(f"  {idx}. {title}")
        elif title.startswith("Rust crates"):
            out.append(f"  {idx}. {title}")
        else:
            out.append(f"  {idx}. {title} ({len(entries)} {'entry' if len(entries) == 1 else 'entries'})")
        idx += 1
    out.append(f"  {idx}. Full licence texts ({len(text_keys)} licences)")
    out.append("")
    if edition == "desktop":
        out.append(source_offer_section(native, version))
        out.append("")

    for title, entries in sections:
        out.append(f"# {title}")
        out.append("")
        if title.startswith("Desktop playback"):
            out.append(f"This edition bundles {n_dylibs} Homebrew dylibs (listed in the Bundled files line of each component)")
            out.append("and statically embeds glslang, SPIRV-Tools and SPIRV-Headers in libshaderc_shared.1.dylib.")
            out.append("")
        for e in entries:
            out.append(format_entry(e))
            out.append("")
    out.append("# Full licence texts")
    out.append("")
    out.append("The copyright notices for each component appear with the component entries above. The full")
    out.append("licence texts below are grouped by licence and reproduced verbatim from the corresponding")
    out.append("source distributions; where several SPDX identifiers share one text, all are named in the")
    out.append("heading.")
    out.append("")
    for k in text_keys:
        ids = sorted(ids_by_key[k], key=lambda x: (order.get(text_key(x), 999), x))
        title = TEXT_DISPLAY.get(k, k)
        out.append(f"## {title} — {', '.join(ids)}")
        out.append("")
        out.append(license_text(ids[0]).rstrip())
        out.append("")
    text = "\n".join(out).rstrip() + "\n"

    # Sanity checks on the finished document.
    for bad in ("TODO", "TBD", "UNKNOWN LICENSE", "License not found", "INSERT LICENSE"):
        if bad.lower() in text.lower():
            fail(f"{cfg['out']} contains placeholder text {bad!r}")
    if edition == "desktop":
        for lib in native["all_dylibs"]:
            if lib not in text:
                fail(f"{cfg['out']} is missing bundled dylib {lib}")
    for k in text_keys:
        if len(license_text(k).strip()) < 200:
            fail(f"licence text {k} looks too short")
    summary = {
        "edition": edition, "title": cfg["title"], "out": cfg["out"],
        "crates": n_crates, "rune_crates": len(rune_names),
        "native_formulae": n_formulae, "dylibs": n_dylibs, "embedded_native": n_embedded,
        "licences": len(text_keys), "bytes": len(text.encode("utf-8")),
    }
    return text, summary


def update_desktop_notices_file(native: dict, version: str) -> None:
    path = ROOT / "THIRD-PARTY-NOTICES.txt"
    if not path.is_file():
        fail(f"missing {path}")
    text = path.read_text(encoding="utf-8")
    lines = text.splitlines(True)
    header = "# Third-Party Notices — Splice "
    if lines and lines[0].startswith(header) and lines[0].rstrip("\n").endswith("(Desktop / macOS edition)"):
        lines[0] = f"{header}{version} (Desktop / macOS edition)\n"
        text = "".join(lines)
    display = native.get("display_dylibs") or {}
    entries = {e["name"]: e for e in native_entries(native, display) if e["kind"] == "native"}
    start_marker = "# Source availability for GPL / LGPL components (Desktop edition)\n"
    splice_marker = "\n# Splice\n"
    if start_marker not in text or splice_marker not in text:
        fail("THIRD-PARTY-NOTICES.txt is missing the source-availability section")
    i = text.index(start_marker)
    j = text.index(splice_marker, i)
    text = text[:i] + source_offer_section(native, version).rstrip("\n") + "\n" + text[j:]
    pb_start = "# Desktop playback (macOS bundled libraries)\n"
    pb_end_marker = "\n# App framework\n"
    if pb_start not in text or pb_end_marker not in text:
        fail("THIRD-PARTY-NOTICES.txt is missing the desktop playback section")
    area_start = text.index(pb_start)
    area_end = text.index(pb_end_marker, area_start)
    area = text[area_start:area_end]
    trailing = "\n" if area.endswith("\n") else ""
    body = area[:-1] if trailing else area
    parts = body.split("\n\n")
    replaced: set[str] = set()
    for idx, block in enumerate(parts):
        m = re.search(r"^  Homebrew: (\S+) ", block, re.M)
        if not m:
            continue
        name = m.group(1)
        if name not in entries:
            fail(f"THIRD-PARTY-NOTICES.txt has an unexpected native entry for {name}")
        parts[idx] = format_entry(entries[name])
        replaced.add(name)
    missing = sorted(set(entries) - replaced)
    if missing:
        fail(f"THIRD-PARTY-NOTICES.txt is missing native entries for {missing}")
    text = text[:area_start] + "\n\n".join(parts) + trailing + text[area_end:]
    path.write_text(text, encoding="utf-8")


def verify_bundle(app: Path, native: dict) -> dict[str, list[str]]:
    fw = app / "Contents" / "Frameworks"
    if not fw.is_dir():
        fail(f"{fw} does not exist")
    actual = sorted(p.name for p in fw.glob("*.dylib"))
    expected = inventory_stems(native)
    actual_stems: dict[str, str] = {}
    extra: list[str] = []
    for name in actual:
        stem = stem_for_dylib(name, expected)
        if stem is None:
            extra.append(name)
            continue
        if stem in actual_stems:
            fail(f"bundle contains multiple dylibs for inventory stem {stem}: {actual_stems[stem]} and {name}")
        actual_stems[stem] = name
    missing = sorted(set(expected) - set(actual_stems))
    if missing or extra:
        fail("bundle dylibs do not match scripts/native-libraries.json inventory stems; "
             f"missing={missing} extra={sorted(extra)}. Every bundled dylib must match one inventory stem and every stem must be bundled.")
    per_formula: dict[str, list[str]] = {}
    for f in native["formulae"]:
        per_formula[f["formula"]] = [actual_stems[stem] for stem in f["dylibs"]]
    print(f"notices: bundle {app.name}: {len(actual)} dylibs match {len(expected)} inventory stems in scripts/native-libraries.json")
    return per_formula


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--edition", choices=sorted(EDITIONS), action="append", help="only generate this edition (repeatable)")
    ap.add_argument("--check", action="store_true", help="verify generated output matches the committed files")
    ap.add_argument("--verify-bundle", metavar="APP", help="verify an .app's Frameworks dylibs against the stem inventory in scripts/native-libraries.json (no cargo needed)")
    ap.add_argument("--bundle", metavar="APP", help="verify an .app bundle and refresh THIRD-PARTY-NOTICES.txt native entries from the bundle and installed Homebrew formulae (no cargo needed)")
    ap.add_argument("--brew-notices", action="store_true", help="refresh THIRD-PARTY-NOTICES.txt native entries from installed Homebrew formulae before compiling (no cargo needed)")
    ap.add_argument("--json", action="store_true", help="print a JSON summary")
    args = ap.parse_args()

    native = load_native()
    native["all_dylibs"] = inventory_stems(native)

    if args.verify_bundle:
        verify_bundle(Path(args.verify_bundle), native)
        return
    if args.bundle or args.brew_notices:
        version = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["package"]["version"]
        if args.bundle:
            app = Path(args.bundle)
            per_formula = verify_bundle(app, native)
            brew_json = brew_installed_info([f["formula"] for f in native["formulae"]])
            native = apply_homebrew_native(native, brew_json, brew_cellar(), per_formula)
            update_desktop_notices_file(native, version)
            print(f"notices: refreshed THIRD-PARTY-NOTICES.txt native entries from {app.name} and installed Homebrew formulae")
        else:
            brew_json = brew_installed_info([f["formula"] for f in native["formulae"]])
            native = apply_homebrew_native(native, brew_json, brew_cellar())
            update_desktop_notices_file(native, version)
            print("notices: refreshed THIRD-PARTY-NOTICES.txt native entries from installed Homebrew formulae")
        return

    lock = tomllib.loads((ROOT / "Cargo.lock").read_text(encoding="utf-8"))
    manifest = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))
    version = manifest["package"]["version"]
    meta = cargo_metadata()
    editions = args.edition or list(EDITIONS)
    summaries = []
    for ed in editions:
        text, summary = render_edition(ed, meta, lock, native, version)
        out_path = ROOT / EDITIONS[ed]["out"]
        if args.check:
            if not out_path.is_file() or out_path.read_text(encoding="utf-8") != text:
                fail(f"{out_path.name} is out of date; run scripts/notices.py")
        else:
            out_path.write_text(text, encoding="utf-8")
        summaries.append(summary)
    if args.check:
        print("notices: generated documents match the committed files")
    else:
        for s in summaries:
            print(f"notices: wrote {s['out']}: {s['crates']} Rust crates, {s['native_formulae']} Homebrew components / "
                  f"{s['dylibs']} dylibs, {s['embedded_native']} embedded, {s['licences']} licence texts, {s['bytes']} bytes")
    if args.json:
        print(json.dumps(summaries, indent=2))


if __name__ == "__main__":
    main()
