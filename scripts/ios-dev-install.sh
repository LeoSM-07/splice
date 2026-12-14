#!/usr/bin/env bash
# Sign and install the iOS "Splice Dev" app on the paired iPhone.
#
# This is the laptop half of `scripts/dev-deploy.sh --ios`: the build happens on the Mac that
# owns the worktree (it has no Apple account), and this script runs on the Mac that has the
# Apple Development certificate, using Xcode's automatic signing for the provisioning profile
# and devicectl for the install. It can also be run by hand on that Mac for debugging.
#
# Environment:
#   SPLICE_IOS_ZIP          archive produced by dev-deploy.sh --ios (required)
#   SPLICE_IOS_APP_NAME     bundle name inside the archive (default: Splice Dev)
#   SPLICE_IOS_BUNDLE_ID    bundle identifier (default: app.splice.ios.dev)
#   SPLICE_TEAM_ID          Apple team (default: YMN3MW57X2)
#   SPLICE_IOS_DEVICE       UDID or name of the iPhone (default: the connected one)
#   SPLICE_IOS_BUILD        build stamp to print (default: read from the app)
#   SPLICE_IOS_LABEL        branch@commit to print (default: from SpliceDevBuild)
#   SPLICE_IOS_NO_PROFILE_GEN=1  never run xcodebuild; fail if no profile exists
#   SPLICE_IOS_PROFILE_DIRS      colon-separated profile search path override
#   SPLICE_IOS_KEEP=1       keep the unpacked app, logs and the downloaded archive
#   SPLICE_IOS_DRY_RUN=1    print the signing, install and launch commands without running them
#
# The login keychain is touched exactly once (the codesign call below). The first deploy asks
# for the private key: choose "Always Allow" and later deploys are silent. Nothing here reads,
# exports or prints key material.
set -euo pipefail

APP_NAME="${SPLICE_IOS_APP_NAME:-Splice Dev}"
BUNDLE_ID="${SPLICE_IOS_BUNDLE_ID:-app.splice.ios.dev}"
TEAM_ID="${SPLICE_TEAM_ID:-YMN3MW57X2}"
DEVICE="${SPLICE_IOS_DEVICE:-}"
ZIP="${SPLICE_IOS_ZIP:-}"
DRY_RUN="${SPLICE_IOS_DRY_RUN:-0}"
NO_PROFILE_GEN="${SPLICE_IOS_NO_PROFILE_GEN:-0}"
KEEP="${SPLICE_IOS_KEEP:-0}"

step() { printf '→ %s\n' "$*"; }
note() { printf '  %s\n' "$*"; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }

# ── Xcode ────────────────────────────────────────────────────────────────────────────
if [ -z "${DEVELOPER_DIR:-}" ] && [ -d /Applications/Xcode.app/Contents/Developer ]; then
  DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
fi
export DEVELOPER_DIR
command -v xcrun >/dev/null 2>&1 || die "xcrun is missing: install Xcode on this Mac"
xcrun --find devicectl >/dev/null 2>&1 \
  || die "xcrun cannot find devicectl: install Xcode 15 or newer and set Xcode > Settings > Locations > Command Line Tools"
[ -x /usr/bin/python3 ] \
  || die "/usr/bin/python3 is missing; install the Xcode Command Line Tools (xcode-select --install)"

# ── Unpack ───────────────────────────────────────────────────────────────────────────
[ -n "$ZIP" ] || die "SPLICE_IOS_ZIP is not set (run scripts/dev-deploy.sh --ios on the build Mac)"
[ -f "$ZIP" ] || die "archive not found: $ZIP"

WORK="$(mktemp -d "${TMPDIR:-/tmp}/splice-ios-dev.XXXXXX")"
cleanup() {
  if [ "$KEEP" = 1 ]; then
    printf 'kept %s\n' "$WORK"
  else
    rm -rf "$WORK"
  fi
}
trap cleanup EXIT

ditto -x -k "$ZIP" "$WORK" || die "could not unpack $ZIP"
APP="$WORK/$APP_NAME.app"
[ -d "$APP" ] || die "the archive has no $APP_NAME.app"
PLIST="$APP/Info.plist"
[ -f "$PLIST" ] || die "$APP_NAME.app has no Info.plist"
GOT_ID="$(plutil -extract CFBundleIdentifier raw "$PLIST")"
[ "$GOT_ID" = "$BUNDLE_ID" ] || die "the archive is for $GOT_ID, not $BUNDLE_ID (rebuild it)"
GOT_BUILD="$(plutil -extract CFBundleVersion raw "$PLIST")"
GOT_LABEL="$(plutil -extract SpliceDevBuild raw "$PLIST" 2>/dev/null || true)"
LABEL="${SPLICE_IOS_LABEL:-${GOT_LABEL:-$GOT_BUILD}}"
BUILD="${SPLICE_IOS_BUILD:-$GOT_BUILD}"

# ── Which iPhone ─────────────────────────────────────────────────────────────────────
step "looking for a connected iPhone"
if ! xcrun devicectl list devices --json-output "$WORK/devices.json" >"$WORK/devices.txt" 2>&1; then
  sed 's/^/  /' "$WORK/devices.txt" >&2
  die "devicectl could not list devices"
fi

# Picks a real (not simulated) iOS device: a wired phone first, then one over Wi-Fi, and refuses
# to guess when two are equally good. Prints one tab-separated line on success.
select_device() {
  /usr/bin/python3 - "$WORK/devices.json" "$DEVICE" <<'PY'
import json
import sys

path, override = sys.argv[1], sys.argv[2]

def err(message):
    print(message)
    sys.exit(1)

try:
    with open(path) as handle:
        data = json.load(handle)
except Exception as exc:  # a missing or truncated file is a real failure, not "no devices"
    err("could not read devicectl's device list: %s" % exc)

devices = (data.get("result") or {}).get("devices") or []
found = []
for device in devices:
    hardware = device.get("hardwareProperties") or {}
    props = device.get("properties") or {}
    prop_hw = props.get("hardware") or {}
    prop_con = props.get("connection") or {}
    prop_state = props.get("state") or {}
    device_props = device.get("deviceProperties") or {}
    connection = device.get("connectionProperties") or {}

    udid = str(hardware.get("udid") or prop_hw.get("udid") or device.get("identifier") or "")
    name = str(device_props.get("name") or prop_state.get("name") or "")
    platform = str(hardware.get("platform") or prop_hw.get("platform") or "")
    kind = str(hardware.get("deviceType") or prop_hw.get("deviceType") or "")
    reality = str(hardware.get("reality") or prop_hw.get("reality") or "")
    visibility = str(device.get("visibilityClass") or prop_state.get("visibilityClass") or "")
    transport = str(connection.get("transportType") or prop_con.get("transportType") or "")
    pairing = str(connection.get("pairingState") or prop_con.get("pairingState") or "")
    state = str(connection.get("tunnelState") or prop_con.get("state") or "")
    boot = str(device_props.get("bootState") or prop_state.get("bootState") or "")
    locked = device_props.get("isLocked", prop_state.get("isLocked"))
    developer_mode = (
        device_props.get("developerModeStatus")
        or prop_state.get("developerModeStatus")
        or (props.get("software") or {}).get("developerModeStatus")
        or ""
    )
    ddi = device_props.get("ddiServicesAvailable")

    # Simulators show up in devicectl's list too; they cannot run a signed device build.
    if not udid or reality == "simulated" or visibility == "simulators":
        continue
    if platform and platform != "iOS":
        continue

    score = 0
    if platform == "iOS":
        score += 4
    lower_kind = kind.lower()
    if lower_kind.startswith("iphone"):
        score += 4
    elif lower_kind.startswith("ipad"):
        score += 1
    if transport == "wired":
        score += 6
    elif transport == "localNetwork":
        score += 2
    if state == "connected":
        score += 3
    if pairing == "paired":
        score += 2
    if boot == "booted":
        score += 1
    if ddi is True:
        score += 1

    found.append({
        "udid": udid,
        "name": name or kind or "iPhone",
        "locked": locked,
        "devmode": developer_mode,
        "transport": transport or "unknown",
        "score": score,
    })

if not found:
    err("no iPhone is connected: plug it in with a USB cable, unlock it, and try again")

if override:
    wanted = override.lower()
    chosen = next(
        (d for d in found if wanted in (d["udid"].lower(), d["name"].lower())),
        None,
    )
    if chosen is None:
        names = ", ".join("%s (%s)" % (d["name"], d["udid"]) for d in found)
        err("no visible iPhone matches '%s'; connected: %s" % (override, names))
else:
    found.sort(key=lambda d: d["score"], reverse=True)
    best = found[0]
    rivals = [d for d in found[1:] if d["score"] == best["score"]]
    if rivals:
        names = ", ".join("%s (%s)" % (d["name"], d["udid"]) for d in [best] + rivals)
        err("more than one iPhone is connected: %s. Pass --device <udid>." % names)
    chosen = best

locked = chosen["locked"]
if locked is True:
    locked = "true"
elif locked is False:
    locked = "false"
else:
    locked = "unknown"
devmode = chosen["devmode"]
if isinstance(devmode, bool):
    devmode = "enabled" if devmode else "disabled"
devmode = str(devmode).lower() or "unknown"

print("\t".join([chosen["udid"], chosen["name"], locked, devmode, chosen["transport"]]))
PY
}

if ! DEVINFO="$(select_device)"; then
  printf 'error: %s\n' "$DEVINFO" >&2
  exit 1
fi
IFS="$(printf '\t')" read -r UDID DEV_NAME LOCKED DEVMODE TRANSPORT <<<"$DEVINFO"
[ -n "${UDID:-}" ] || die "devicectl returned no usable iPhone"

if [ "$TRANSPORT" != "wired" ]; then
  note "$DEV_NAME is connected over $TRANSPORT; a USB cable is more reliable for installing"
fi

# Fail with instructions rather than letting devicectl report these as opaque errors.
case "$LOCKED" in
  true)
    printf 'error: %s is locked.\n' "$DEV_NAME" >&2
    printf '  Unlock the iPhone (and answer any Trust prompt) and run the deploy again.\n' >&2
    exit 1
    ;;
esac
case "$DEVMODE" in
  disabled)
    printf 'error: Developer Mode is off on %s.\n' "$DEV_NAME" >&2
    printf '  On the iPhone: Settings > Privacy & Security > Developer Mode > On, then restart it.\n' >&2
    exit 1
    ;;
  enabled) ;;
  *)
    # Older devicectl versions do not report it; the install below will say if it matters.
    ;;
esac
step "device: $DEV_NAME ($UDID)"

# ── Signing identity ─────────────────────────────────────────────────────────────────
# `security find-identity` only lists certificates; it never asks for the private key. The one
# keychain prompt of a deploy comes from the single codesign call further down.
step "finding the Apple Development identity"
IDENTITIES="$(security find-identity -v -p codesigning 2>/dev/null || true)"

# The parenthesised value in "Apple Development: Name (XXXXXXXXXX)" is the certificate's own ID,
# not the team, so the certificate's subject OU is what identifies the team. Reading a
# certificate never touches its private key.
cert_team() {
  security find-certificate -c "$1" -p 2>/dev/null \
    | openssl x509 -noout -subject -nameopt sep_multiline 2>/dev/null \
    | sed -n 's/^ *OU=//p' | head -1 || true
}

# Prefer a certificate from this team; fall back to the first Apple Development one so the
# message below can name it. Guarded against an empty list, which is not an error here.
IDENTITY_LINE=""
FALLBACK_LINE=""
while IFS= read -r LINE; do
  [ -n "$LINE" ] || continue
  LINE_CN="$(printf '%s\n' "$LINE" | sed -n 's/.*"\(.*\)".*/\1/p')"
  if [ -z "$FALLBACK_LINE" ]; then FALLBACK_LINE="$LINE"; fi
  if [ "$(cert_team "$LINE_CN")" = "$TEAM_ID" ]; then
    IDENTITY_LINE="$LINE"
    break
  fi
done <<EOF
$(printf '%s\n' "$IDENTITIES" | grep -F "Apple Development" || true)
EOF
[ -n "$IDENTITY_LINE" ] || IDENTITY_LINE="$FALLBACK_LINE"
if [ -z "$IDENTITY_LINE" ]; then
  printf 'error: no Apple Development certificate is available to code signing on this Mac.\n' >&2
  printf '  Open Xcode > Settings > Accounts, select team %s, and use Manage Certificates > + > Apple Development.\n' "$TEAM_ID" >&2
  printf '  (If the certificate is there, its private key may be in a locked keychain.)\n' >&2
  exit 1
fi
# The hash is unambiguous; the common name is only for the messages and the summary.
IDENTITY_HASH="$(printf '%s\n' "$IDENTITY_LINE" | awk '{print $2}')"
IDENTITY="$(printf '%s\n' "$IDENTITY_LINE" | sed -n 's/.*"\(.*\)".*/\1/p')"
IDENTITY_TEAM="$(cert_team "$IDENTITY")"
if [ "$IDENTITY_TEAM" != "$TEAM_ID" ]; then
  note "note: $IDENTITY belongs to team ${IDENTITY_TEAM:-unknown}, not $TEAM_ID; signing will fail if the profile is for $TEAM_ID"
fi
note "$IDENTITY"

# ── Provisioning profile ─────────────────────────────────────────────────────────────
DEFAULT_PROFILE_DIRS="$HOME/Library/Developer/Xcode/UserData/Provisioning Profiles:$HOME/Library/MobileDevice/Provisioning Profiles"
PROFILE_DIRS="${SPLICE_IOS_PROFILE_DIRS:-$DEFAULT_PROFILE_DIRS}"

# Looks for a development profile that covers this phone and has not expired: an app-specific
# one for the bundle id, or the team wildcard ("iOS Team Provisioning Profile: *"), which Xcode's
# automatic signing hands out for an app that needs no special capabilities. Prints
# "path<TAB>expiry<TAB>team<TAB>kind" (kind: explicit|wildcard) or a one-line reason.
scan_profile() {
  /usr/bin/python3 - "$BUNDLE_ID" "$UDID" "$TEAM_ID" "$PROFILE_DIRS" <<'PY'
import datetime
import glob
import os
import plistlib
import subprocess
import sys

bundle_id, udid, team_id, dirs = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4].split(":")
now = datetime.datetime.now(datetime.timezone.utc)
utc = datetime.timezone.utc

candidates = []
wrong_device = []
expired = []
seen = 0
for directory in dirs:
    if not directory or not os.path.isdir(directory):
        continue
    for path in sorted(glob.glob(os.path.join(directory, "*.mobileprovision"))):
        seen += 1
        try:
            decoded = subprocess.run(
                ["/usr/bin/security", "cms", "-D", "-i", path],
                capture_output=True, check=True,
            ).stdout
            profile = plistlib.loads(decoded)
        except Exception:
            continue
        entitlements = profile.get("Entitlements") or {}
        app_id = str(entitlements.get("application-identifier") or "")
        if not app_id:
            continue
        if app_id.endswith("*"):
            # The team wildcard authorises any bundle id in the team. Xcode signs such an app
            # with its concrete application-identifier, so it installs like any other build.
            if app_id != "%s.*" % team_id:
                continue
            wildcard = True
        else:
            if not (app_id == "%s.%s" % (team_id, bundle_id) or app_id.endswith("." + bundle_id)):
                continue
            wildcard = False
        teams = profile.get("TeamIdentifier") or []
        if isinstance(teams, str):
            teams = [teams]
        if teams and team_id not in teams:
            continue
        devices = profile.get("ProvisionedDevices")
        if not devices or udid.upper() not in [str(d).upper() for d in devices]:
            # A profile can exist for this app id without (or no longer with) this phone.
            wrong_device.append(path)
            continue
        expiration = profile.get("ExpirationDate")
        if isinstance(expiration, datetime.datetime):
            if expiration.tzinfo is None:
                expiration = expiration.replace(tzinfo=utc)
            if expiration <= now:
                expired.append(path)
                continue
            stamp = expiration.astimezone(utc).strftime("%Y-%m-%d")
        else:
            stamp = "unknown"
        candidates.append((
            expiration if isinstance(expiration, datetime.datetime) else now,
            path, stamp, wildcard,
        ))

if candidates:
    # An app-specific profile beats the team wildcard; the newest wins within each kind.
    candidates.sort(key=lambda c: (not c[3], c[0]))
    _, path, stamp, wildcard = candidates[-1]
    print("%s\t%s\t%s\t%s" % (path, stamp, team_id, "wildcard" if wildcard else "explicit"))
    sys.exit(0)
if expired:
    print("every profile that covers this iPhone has expired; open Xcode once and Run on the iPhone to renew it")
elif wrong_device:
    print("a profile for %s exists but does not include this iPhone (%s); connect it, open Xcode once and Run, so the profile is refreshed" % (bundle_id, udid))
elif seen == 0:
    print("no provisioning profiles were found on this Mac (looked in %s)" % ", ".join(d for d in dirs if d))
else:
    print("no profile for %s exists yet" % bundle_id)
sys.exit(1)
PY
}

# Creates the profile with Xcode's automatic signing: a placeholder app with the real bundle id,
# built for the connected phone so the profile includes it. One-time; afterwards scan_profile
# finds the result.
generate_profile() {
  step "no usable profile yet: asking Xcode to create one for $BUNDLE_ID"
  local gen="$WORK/ProfileGen"
  mkdir -p "$gen/SpliceDevProfile.xcodeproj/xcshareddata/xcschemes" "$gen/SpliceDevProfile"

  cat >"$gen/SpliceDevProfile.xcodeproj/project.pbxproj" <<'PBX'
// !$*UTF8*$!
{
	archiveVersion = 1;
	classes = {
	};
	objectVersion = 56;
	objects = {

/* Begin PBXBuildFile section */
		1A0000000000000000000001 /* main.swift in Sources */ = {isa = PBXBuildFile; fileRef = 1A0000000000000000000002 /* main.swift */; };
/* End PBXBuildFile section */

/* Begin PBXFileReference section */
		1A0000000000000000000002 /* main.swift */ = {isa = PBXFileReference; lastKnownFileType = sourcecode.swift; path = main.swift; sourceTree = "<group>"; };
		1A0000000000000000000003 /* SpliceDevProfile.app */ = {isa = PBXFileReference; explicitFileType = wrapper.application; includeInIndex = 0; path = SpliceDevProfile.app; sourceTree = BUILT_PRODUCTS_DIR; };
/* End PBXFileReference section */

/* Begin PBXFrameworksBuildPhase section */
		1A0000000000000000000004 /* Frameworks */ = {
			isa = PBXFrameworksBuildPhase;
			buildActionMask = 2147483647;
			files = (
			);
			runOnlyForDeploymentPostprocessing = 0;
		};
/* End PBXFrameworksBuildPhase section */

/* Begin PBXGroup section */
		1A0000000000000000000005 = {
			isa = PBXGroup;
			children = (
				1A0000000000000000000006 /* SpliceDevProfile */,
				1A0000000000000000000007 /* Products */,
			);
			sourceTree = "<group>";
		};
		1A0000000000000000000006 /* SpliceDevProfile */ = {
			isa = PBXGroup;
			children = (
				1A0000000000000000000002 /* main.swift */,
			);
			path = SpliceDevProfile;
			sourceTree = "<group>";
		};
		1A0000000000000000000007 /* Products */ = {
			isa = PBXGroup;
			children = (
				1A0000000000000000000003 /* SpliceDevProfile.app */,
			);
			name = Products;
			sourceTree = "<group>";
		};
/* End PBXGroup section */

/* Begin PBXNativeTarget section */
		1A0000000000000000000008 /* SpliceDevProfile */ = {
			isa = PBXNativeTarget;
			buildConfigurationList = 1A000000000000000000000C /* Build configuration list for PBXNativeTarget "SpliceDevProfile" */;
			buildPhases = (
				1A0000000000000000000009 /* Sources */,
				1A0000000000000000000004 /* Frameworks */,
				1A000000000000000000000A /* Resources */,
			);
			buildRules = (
			);
			dependencies = (
			);
			name = SpliceDevProfile;
			productName = SpliceDevProfile;
			productReference = 1A0000000000000000000003 /* SpliceDevProfile.app */;
			productType = "com.apple.product-type.application";
		};
/* End PBXNativeTarget section */

/* Begin PBXProject section */
		1A000000000000000000000B /* Project object */ = {
			isa = PBXProject;
			attributes = {
				BuildIndependentTargetsInParallel = 1;
				LastSwiftUpdateCheck = 1500;
				LastUpgradeCheck = 1500;
				TargetAttributes = {
					1A0000000000000000000008 = {
						CreatedOnToolsVersion = 15.0;
					};
				};
			};
			buildConfigurationList = 1A000000000000000000000D /* Build configuration list for PBXProject "SpliceDevProfile" */;
			compatibilityVersion = "Xcode 14.0";
			developmentRegion = en;
			hasScannedForEncodings = 0;
			knownRegions = (
				en,
				Base,
			);
			mainGroup = 1A0000000000000000000005;
			productRefGroup = 1A0000000000000000000007 /* Products */;
			projectDirPath = "";
			projectRoot = "";
			targets = (
				1A0000000000000000000008 /* SpliceDevProfile */,
			);
		};
/* End PBXProject section */

/* Begin PBXResourcesBuildPhase section */
		1A000000000000000000000A /* Resources */ = {
			isa = PBXResourcesBuildPhase;
			buildActionMask = 2147483647;
			files = (
			);
			runOnlyForDeploymentPostprocessing = 0;
		};
/* End PBXResourcesBuildPhase section */

/* Begin PBXSourcesBuildPhase section */
		1A0000000000000000000009 /* Sources */ = {
			isa = PBXSourcesBuildPhase;
			buildActionMask = 2147483647;
			files = (
				1A0000000000000000000001 /* main.swift in Sources */,
			);
			runOnlyForDeploymentPostprocessing = 0;
		};
/* End PBXSourcesBuildPhase section */

/* Begin XCBuildConfiguration section */
		1A000000000000000000000E /* Debug */ = {
			isa = XCBuildConfiguration;
			buildSettings = {
				ALWAYS_SEARCH_USER_PATHS = NO;
				CLANG_ENABLE_MODULES = YES;
				CLANG_ENABLE_OBJC_ARC = YES;
				COPY_PHASE_STRIP = NO;
				DEBUG_INFORMATION_FORMAT = dwarf;
				ENABLE_TESTABILITY = YES;
				GCC_OPTIMIZATION_LEVEL = 0;
				GCC_PREPROCESSOR_DEFINITIONS = (
					"DEBUG=1",
					"$(inherited)",
				);
				IPHONEOS_DEPLOYMENT_TARGET = 15.0;
				ONLY_ACTIVE_ARCH = YES;
				SDKROOT = iphoneos;
				SWIFT_ACTIVE_COMPILATION_CONDITIONS = DEBUG;
				SWIFT_OPTIMIZATION_LEVEL = "-Onone";
			};
			name = Debug;
		};
		1A000000000000000000000F /* Release */ = {
			isa = XCBuildConfiguration;
			buildSettings = {
				ALWAYS_SEARCH_USER_PATHS = NO;
				CLANG_ENABLE_MODULES = YES;
				CLANG_ENABLE_OBJC_ARC = YES;
				COPY_PHASE_STRIP = NO;
				DEBUG_INFORMATION_FORMAT = "dwarf-with-dsym";
				ENABLE_NS_ASSERTIONS = NO;
				IPHONEOS_DEPLOYMENT_TARGET = 15.0;
				SDKROOT = iphoneos;
				SWIFT_COMPILATION_MODE = wholemodule;
				SWIFT_OPTIMIZATION_LEVEL = "-O";
				VALIDATE_PRODUCT = YES;
			};
			name = Release;
		};
		1A0000000000000000000010 /* Debug */ = {
			isa = XCBuildConfiguration;
			buildSettings = {
				CODE_SIGN_STYLE = Automatic;
				CURRENT_PROJECT_VERSION = 1;
				DEVELOPMENT_TEAM = "@TEAM@";
				GENERATE_INFOPLIST_FILE = YES;
				INFOPLIST_KEY_UILaunchScreen_Generation = YES;
				INFOPLIST_KEY_UISupportedInterfaceOrientations_iPhone = UIInterfaceOrientationPortrait;
				LD_RUNPATH_SEARCH_PATHS = (
					"$(inherited)",
					"@executable_path/Frameworks",
				);
				MARKETING_VERSION = 1.0;
				PRODUCT_BUNDLE_IDENTIFIER = "@BUNDLE@";
				PRODUCT_NAME = "$(TARGET_NAME)";
				SWIFT_VERSION = 5.0;
				TARGETED_DEVICE_FAMILY = 1;
			};
			name = Debug;
		};
		1A0000000000000000000011 /* Release */ = {
			isa = XCBuildConfiguration;
			buildSettings = {
				CODE_SIGN_STYLE = Automatic;
				CURRENT_PROJECT_VERSION = 1;
				DEVELOPMENT_TEAM = "@TEAM@";
				GENERATE_INFOPLIST_FILE = YES;
				INFOPLIST_KEY_UILaunchScreen_Generation = YES;
				INFOPLIST_KEY_UISupportedInterfaceOrientations_iPhone = UIInterfaceOrientationPortrait;
				LD_RUNPATH_SEARCH_PATHS = (
					"$(inherited)",
					"@executable_path/Frameworks",
				);
				MARKETING_VERSION = 1.0;
				PRODUCT_BUNDLE_IDENTIFIER = "@BUNDLE@";
				PRODUCT_NAME = "$(TARGET_NAME)";
				SWIFT_VERSION = 5.0;
				TARGETED_DEVICE_FAMILY = 1;
			};
			name = Release;
		};
/* End XCBuildConfiguration section */

/* Begin XCConfigurationList section */
		1A000000000000000000000C /* Build configuration list for PBXNativeTarget "SpliceDevProfile" */ = {
			isa = XCConfigurationList;
			buildConfigurations = (
				1A0000000000000000000010 /* Debug */,
				1A0000000000000000000011 /* Release */,
			);
			defaultConfigurationIsVisible = 0;
			defaultConfigurationName = Release;
		};
		1A000000000000000000000D /* Build configuration list for PBXProject "SpliceDevProfile" */ = {
			isa = XCConfigurationList;
			buildConfigurations = (
				1A000000000000000000000E /* Debug */,
				1A000000000000000000000F /* Release */,
			);
			defaultConfigurationIsVisible = 0;
			defaultConfigurationName = Release;
		};
/* End XCConfigurationList section */
	};
	rootObject = 1A000000000000000000000B /* Project object */;
}
PBX
  sed -i '' -e "s/@TEAM@/$TEAM_ID/g" -e "s/@BUNDLE@/$BUNDLE_ID/g" \
    "$gen/SpliceDevProfile.xcodeproj/project.pbxproj"

  cat >"$gen/SpliceDevProfile.xcodeproj/xcshareddata/xcschemes/SpliceDevProfile.xcscheme" <<'SCHEME'
<?xml version="1.0" encoding="UTF-8"?>
<Scheme LastUpgradeVersion = "1500" version = "1.7">
   <BuildAction parallelizeBuildables = "YES" buildImplicitDependencies = "YES">
      <BuildActionEntries>
         <BuildActionEntry buildForTesting = "YES" buildForRunning = "YES" buildForProfiling = "YES" buildForArchiving = "YES" buildForAnalyzing = "YES">
            <BuildableReference BuildableIdentifier = "primary" BlueprintIdentifier = "1A0000000000000000000008" BuildableName = "SpliceDevProfile.app" BlueprintName = "SpliceDevProfile" ReferencedContainer = "container:SpliceDevProfile.xcodeproj"/>
         </BuildActionEntry>
      </BuildActionEntries>
   </BuildAction>
   <TestAction buildConfiguration = "Debug" selectedDebuggerIdentifier = "Xcode.DebuggerFoundation.Debugger.LLDB" selectedLauncherIdentifier = "Xcode.DebuggerFoundation.Launcher.LLDB" shouldUseLaunchSchemeArgsEnv = "YES">
      <Testables>
      </Testables>
   </TestAction>
   <LaunchAction buildConfiguration = "Debug" selectedDebuggerIdentifier = "Xcode.DebuggerFoundation.Debugger.LLDB" selectedLauncherIdentifier = "Xcode.DebuggerFoundation.Launcher.LLDB" launchStyle = "0" useCustomWorkingDirectory = "NO" ignoresPersistentStateOnLaunch = "NO" debugDocumentVersioning = "YES" debugServiceExtension = "internal" allowLocationSimulation = "YES">
      <BuildableProductRunnable runnableDebuggingMode = "0">
         <BuildableReference BuildableIdentifier = "primary" BlueprintIdentifier = "1A0000000000000000000008" BuildableName = "SpliceDevProfile.app" BlueprintName = "SpliceDevProfile" ReferencedContainer = "container:SpliceDevProfile.xcodeproj"/>
      </BuildableProductRunnable>
   </LaunchAction>
   <ProfileAction buildConfiguration = "Release" shouldUseLaunchSchemeArgsEnv = "YES" savedToolIdentifier = "" useCustomWorkingDirectory = "NO" debugDocumentVersioning = "YES">
      <BuildableProductRunnable runnableDebuggingMode = "0">
         <BuildableReference BuildableIdentifier = "primary" BlueprintIdentifier = "1A0000000000000000000008" BuildableName = "SpliceDevProfile.app" BlueprintName = "SpliceDevProfile" ReferencedContainer = "container:SpliceDevProfile.xcodeproj"/>
      </BuildableProductRunnable>
   </ProfileAction>
   <AnalyzeAction buildConfiguration = "Debug">
   </AnalyzeAction>
   <ArchiveAction buildConfiguration = "Release" revealArchiveInOrganizer = "YES">
   </ArchiveAction>
</Scheme>
SCHEME

  cat >"$gen/SpliceDevProfile/main.swift" <<'SWIFT'
import Foundation

// Placeholder app: building this lets Xcode's automatic signing create (or refresh) the
// development provisioning profile for the real Splice Dev bundle identifier. Nothing is
// shipped from it.
print("Splice Dev profile")
SWIFT

  local dest="$1"
  local index="$2"
  local log="$WORK/xcodebuild-$index.log"
  if xcodebuild \
    -project "$gen/SpliceDevProfile.xcodeproj" \
    -scheme SpliceDevProfile \
    -configuration Release \
    -destination "$dest" \
    -allowProvisioningUpdates \
    -allowProvisioningDeviceRegistration \
    DEVELOPMENT_TEAM="$TEAM_ID" \
    CODE_SIGN_STYLE=Automatic \
    -derivedDataPath "$gen/DerivedData" \
    build >"$log" 2>&1; then
    note "Xcode created or refreshed the signing assets"
    return 0
  fi
  printf '  xcodebuild could not build for %s; last lines of %s:\n' "$dest" "$log" >&2
  tail -n 12 "$log" | sed 's/^/    /' >&2
  # Account, certificate and portal problems will not get better on a retry.
  if grep -Eq 'No Accounts|No signing certificate|Unable to log in|session has expired|Communication with Apple failed|does not have permission|No profiles for' "$log"; then
    return 2
  fi
  return 1
}

profile_manual_steps() {
  printf '\nerror: no provisioning profile for %s could be obtained automatically. (%s)\n' \
    "$BUNDLE_ID" "${1:-no profile found}" >&2
  cat >&2 <<EOF

Do this once, in Xcode on this Mac:

  1. Xcode > Settings > Accounts: sign in with the Apple ID for team $TEAM_ID.
  2. Manage Certificates: make sure an Apple Development certificate exists for that team.
  3. File > New > Project > iOS > App: product name "Splice Dev Profile",
     bundle identifier $BUNDLE_ID, your team. Select the iPhone as the destination and
     press Run (⌘R) once.

Then run the deploy again; it finds the new profile and installs without rebuilding.
EOF
}

PROFILE_LINE=""
PROFILE_OK=0
if PROFILE_LINE="$(scan_profile)"; then PROFILE_OK=1; fi
if [ "$PROFILE_OK" != 1 ]; then
  # scan_profile prints a reason instead of a result when it fails.
  PROFILE_REASON="$PROFILE_LINE"
  PROFILE_LINE=""
  if [ "$NO_PROFILE_GEN" = 1 ]; then
    profile_manual_steps "$PROFILE_REASON"
    exit 1
  fi
  if generate_profile "platform=iOS,id=$UDID" 1; then
    :
  else
    status=$?
    if [ "$status" = 2 ]; then
      profile_manual_steps "Xcode could not create it: see the xcodebuild output above"
      exit 1
    fi
    step "retrying with a generic iOS destination"
    if ! generate_profile "generic/platform=iOS" 2; then
      profile_manual_steps "Xcode could not create it: see the xcodebuild output above"
      exit 1
    fi
  fi
  PROFILE_OK=0
  if PROFILE_LINE="$(scan_profile)"; then PROFILE_OK=1; fi
  if [ "$PROFILE_OK" != 1 ]; then
    profile_manual_steps "${PROFILE_LINE:-profile not found after Xcode ran}"
    exit 1
  fi
fi
IFS="$(printf '\t')" read -r PROFILE_PATH PROFILE_EXP _PROFILE_TEAM PROFILE_KIND <<<"$PROFILE_LINE"
case "$PROFILE_KIND" in
  wildcard) step "profile: team wildcard $(basename "$PROFILE_PATH") (expires $PROFILE_EXP)" ;;
  *) step "profile: $PROFILE_PATH (expires $PROFILE_EXP)" ;;
esac

# ── Embed the profile and its entitlements ──────────────────────────────────────────
cp "$PROFILE_PATH" "$APP/embedded.mobileprovision"
security cms -D -i "$PROFILE_PATH" >"$WORK/profile.plist"
plutil -extract Entitlements xml1 -o "$WORK/entitlements.plist" "$WORK/profile.plist"
PROFILE_APPID="$(plutil -extract Entitlements.application-identifier raw "$WORK/profile.plist")"
if [ "$PROFILE_KIND" = wildcard ]; then
  # The wildcard profile authorises TEAM.*; the app is signed for its own bundle id, which is
  # what Xcode does too (concrete application-identifier, team id, get-task-allow). The keychain
  # groups the profile carries for the team are dropped, as Xcode drops them for an app that
  # does not use the keychain.
  /usr/bin/python3 - "$WORK/entitlements.plist" "$TEAM_ID" "$BUNDLE_ID" <<'PY'
import plistlib
import sys

path, team, bundle = sys.argv[1], sys.argv[2], sys.argv[3]
with open(path, "rb") as handle:
    entitlements = plistlib.load(handle)
entitlements["application-identifier"] = "%s.%s" % (team, bundle)
entitlements.pop("keychain-access-groups", None)
with open(path, "wb") as handle:
    plistlib.dump(entitlements, handle)
PY
else
  [ "$PROFILE_APPID" = "$TEAM_ID.$BUNDLE_ID" ] \
    || die "the profile is for $PROFILE_APPID, but the app is $TEAM_ID.$BUNDLE_ID"
fi

# ── Sign, install, launch ───────────────────────────────────────────────────────────
if [ "$DRY_RUN" = 1 ]; then
  printf '\ncodesign --force --sign %s --timestamp=none --entitlements %s "%s"\n' \
    "$IDENTITY_HASH" "$WORK/entitlements.plist" "$APP"
  printf 'xcrun devicectl device install app --device %s "%s"\n' "$UDID" "$APP"
  printf 'xcrun devicectl device process launch --device %s --terminate-existing %s\n' "$UDID" "$BUNDLE_ID"
  exit 0
fi

# The single key-touching command in the whole deploy. The first time, macOS asks for the
# login keychain password: choose "Always Allow" and every later deploy signs silently.
step "signing $APP_NAME.app (the keychain may ask once; choose Always Allow)"
if ! codesign --force --sign "$IDENTITY_HASH" --timestamp=none \
  --entitlements "$WORK/entitlements.plist" "$APP" >"$WORK/codesign.log" 2>&1; then
  sed 's/^/  /' "$WORK/codesign.log" >&2
  if grep -Eq 'User interaction is not allowed|errSecInternalComponent|could not be found in the keychain' "$WORK/codesign.log"; then
    printf 'hint: the login keychain is locked or the prompt was dismissed. Unlock the Mac, run again,\n      and choose "Always Allow" when the key is requested.\n' >&2
  else
    printf 'hint: the signing identity and the profile must both belong to team %s.\n' "$TEAM_ID" >&2
  fi
  exit 1
fi
codesign --verify --strict "$APP" >/dev/null
step "signed with $IDENTITY"

install_hint() {
  local log="$1"
  if grep -qi 'developer mode' "$log"; then
    printf 'hint: Developer Mode is off on the iPhone. Settings > Privacy & Security > Developer Mode\n      > On, then restart the phone.\n' >&2
  elif grep -qi 'is locked\|device is locked' "$log"; then
    printf 'hint: the iPhone is locked. Unlock it and run the deploy again.\n' >&2
  elif grep -qi 'no devices\|not connected\|Device not found\|unable to connect' "$log"; then
    printf 'hint: the iPhone is not connected. Plug it in, unlock it, and trust this Mac when asked.\n' >&2
  elif grep -qi 'ApplicationVerificationFailed\|provisioning profile\|entitlement\|MismatchedApplicationIdentifier' "$log"; then
    printf 'hint: the phone rejected the profile or signature. Run the deploy again (it refreshes an\n      expired profile); if it still fails, open Xcode on this Mac and Run on the iPhone once.\n' >&2
  fi
}

step "installing on $DEV_NAME"
if ! xcrun devicectl device install app --device "$UDID" "$APP" >"$WORK/install.log" 2>&1; then
  tail -n 25 "$WORK/install.log" | sed 's/^/  /' >&2
  install_hint "$WORK/install.log"
  exit 1
fi

step "launching $BUNDLE_ID"
launch_failed=0
if ! xcrun devicectl device process launch --device "$UDID" --terminate-existing \
  "$BUNDLE_ID" >"$WORK/launch.log" 2>&1; then
  # Older devicectl releases lack --terminate-existing.
  if grep -qi 'terminate-existing\|unrecognized\|unknown option' "$WORK/launch.log"; then
    xcrun devicectl device process launch --device "$UDID" "$BUNDLE_ID" \
      >"$WORK/launch.log" 2>&1 || launch_failed=1
  else
    launch_failed=1
  fi
fi
if [ "$launch_failed" = 1 ]; then
  tail -n 15 "$WORK/launch.log" | sed 's/^/  /' >&2
  if grep -qi 'trust' "$WORK/launch.log"; then
    printf 'hint: the app is installed. Trust the developer once on the iPhone:\n      Settings > General > VPN & Device Management > Developer App > team %s > Trust.\n' "$TEAM_ID" >&2
  else
    printf 'note: the app is installed; open "Splice Dev" from the Home Screen.\n' >&2
  fi
fi

printf '\nSplice Dev installed on %s\n  app      %s\n  id       %s\n  build    %s (%s)\n  profile  %s (expires %s)\n  signer   %s\n' \
  "$DEV_NAME" "$APP_NAME.app" "$BUNDLE_ID" "$BUILD" "$LABEL" \
  "$(basename "$PROFILE_PATH")" "$PROFILE_EXP" "$IDENTITY"

if [ "$KEEP" != 1 ]; then
  rm -f "$ZIP"
  case "$0" in
    /tmp/*) rm -f "$0" ;;
  esac
fi
