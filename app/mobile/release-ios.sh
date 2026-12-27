#!/usr/bin/env bash
# Signed release of the iOS app «Хватит жрать»: the Rust static library (release, aarch64-apple-ios), the Xcode
# project from app/mobile/ios/project.yml (XcodeGen), an archive signed with the App Store Connect API key
# (automatic, cloud-managed signing) or with a distribution certificate and profile (manual), checks of
# version, build, bundle id and entitlements, and the export for App Store Connect: uploaded by Xcode
# (TestFlight), uploaded by altool, or kept as an .ipa. .github/workflows/release-ios.yml runs the same script;
# docs/app/RELEASE.md explains the keys.
#
#   app/mobile/release-ios.sh [--upload xcode|altool|none] [--signing automatic|manual] [--internal-only]
#                             [--out DIR]
#   app/mobile/release-ios.sh simulator [--out DIR]   simulator app (ad hoc, no certificate) as a zip; no keys
#   app/mobile/release-ios.sh env-template [--manual]  a file for `op run --env-file` to fill in (1Password)
#
# --internal-only marks the build for internal TestFlight testing only. The Rust library always comes from this
# run (cargo rebuilds only what changed, HZ_SERVER included), never from an earlier build in the target directory.
#
# Environment. The release refuses to start without the keys and the build number:
#   APPLE_TEAM_ID                 Team ID of the Apple Developer Program membership (10 characters)
#   ASC_KEY_ID, ASC_ISSUER_ID     App Store Connect API key (Admin role for cloud-managed signing)
#   ASC_KEY_P8_BASE64             AuthKey_<ASC_KEY_ID>.p8 as base64; or ASC_KEY_P8 = its path
#   HZ_BUILD_NUMBER               CFBundleVersion, above every build uploaded before (CI: run number + offset)
#   HZ_VERSION                    CFBundleShortVersionString (default: [workspace.package] version of app/Cargo.toml)
#   HZ_EXPECT_BUNDLE_ID           fail unless the app's bundle id is this one (CI: ru.siriusfrk.hvatit)
#   HZ_SERVER                     the server the app opens on, baked into the build (ADR-0002 O2): a release
#                                 refuses to start without it; HZ_ALLOW_NO_SERVER=1 instead builds an app without
#                                 a server of its own, which starts with the choice of one
#   manual signing only: IOS_DIST_P12_BASE64 (or IOS_DIST_P12), IOS_DIST_P12_PASSWORD,
#                        IOS_APPSTORE_PROFILE_BASE64 (or IOS_APPSTORE_PROFILE)
#   CARGO_TARGET_DIR (default app/target), DEVELOPER_DIR (which Xcode), HZ_IOS_SCHEME, HZ_IOS_PROJECT
# Output: app/mobile/ios/build/release/ (the .xcarchive, the export, hvatit-<version>-<build>.ipa when kept).
#
# From 1Password, without exporting a secret into the shell: `env-template > release-ios.env` outside the
# repository, put in your vault, items and server, then
#   HZ_BUILD_NUMBER=42 op run --env-file=release-ios.env -- app/mobile/release-ios.sh
set -euo pipefail

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
APP_DIR=$ROOT/app
IOS_DIR=$APP_DIR/mobile/ios
SPEC=$IOS_DIR/project.yml

die() { echo "release-ios: $*" >&2; exit 1; }
note() { echo "==> $*" >&2; }
warn() { echo "warning: $*" >&2; }

usage() { # the header comment of this file
  awk 'NR > 1 && /^#/ { sub(/^# ?/, ""); print; next } NR > 1 { exit }' "${BASH_SOURCE[0]}"
}

env_template() {
  cat <<'EOF'
# For `op run --env-file` (1Password): op resolves the references for the child process only. Put in your vault
# and item names (docs/app/RELEASE.md, § 2) and your server; keep the file outside the repository.
APPLE_TEAM_ID=op://<vault>/<App Store Connect key>/team-id
ASC_KEY_ID=op://<vault>/<App Store Connect key>/key-id
ASC_ISSUER_ID=op://<vault>/<App Store Connect key>/issuer-id
ASC_KEY_P8_BASE64=op://<vault>/<App Store Connect key>/p8-base64
# The server the app opens on (not a secret).
HZ_SERVER=https://<server>
EOF
  if [ "${1:-}" = --manual ]; then
    cat <<'EOF'
IOS_DIST_P12_BASE64=op://<vault>/<Apple Distribution>/p12-base64
IOS_DIST_P12_PASSWORD=op://<vault>/<Apple Distribution>/password
IOS_APPSTORE_PROFILE_BASE64=op://<vault>/<Apple Distribution>/profile-base64
EOF
  fi
}

missing_keys() {
  cat >&2 <<EOF
release-ios: refusing to build without the signing keys: $*

The release is signed and uploaded with the App Store Connect API key (docs/app/RELEASE.md, «Apple»). From
your secret manager, without exporting a secret into the shell; with 1Password:

  app/mobile/release-ios.sh env-template > ~/release-ios.env    # put in your vault, items and server
  HZ_BUILD_NUMBER=<next build> op run --env-file=\$HOME/release-ios.env -- app/mobile/release-ios.sh
EOF
  exit 2
}

workspace_version() {
  awk '/^\[workspace\.package\]/ { s = 1; next } /^\[/ { s = 0 } s && $1 == "version" { gsub(/"/, "", $3); print $3; exit }' \
    "$APP_DIR/Cargo.toml"
}

decode_to() { # base64 text, destination file (mode 600)
  (umask 077 && printf '%s' "$1" | tr -d ' \r\n\t' | base64 --decode >"$2") 2>/dev/null && [ -s "$2" ]
}

plist_get() { # plist, key
  /usr/libexec/PlistBuddy -c "Print :$2" "$1" 2>/dev/null
}

# --- project ----------------------------------------------------------------------------------------------------

deployment_target() { # iOS deployment target of project.yml, for cargo's C compilers (aws-lc, …)
  local t
  t=$(sed -n 's/^[[:space:]]*iOS:[[:space:]]*"\{0,1\}\([0-9][0-9.]*\)"\{0,1\}.*/\1/p' "$SPEC" | head -n 1)
  echo "${t:-17.0}"
}

TARGET_DIR=
RUST_SETTINGS=()
rust_lib() { # target triple, debug|release: builds the staticlib that project.yml force-loads
  local triple=$1 profile=$2 flags=(--locked) lib
  if [ "$profile" = release ]; then flags+=(--release); fi
  TARGET_DIR=${CARGO_TARGET_DIR:-$APP_DIR/target}
  mkdir -p "$TARGET_DIR"
  TARGET_DIR=$(cd "$TARGET_DIR" && pwd)
  lib=$TARGET_DIR/$triple/$profile/libhvatit_mobile.a
  command -v cargo >/dev/null || die "cargo not found"
  note "cargo rustc -p hz-mobile --crate-type staticlib --target $triple ($profile)"
  # Only the staticlib, as build-ios.sh does: hz-mobile's cdylib (Android) cannot link for iOS without Swift.
  (cd "$APP_DIR" && IPHONEOS_DEPLOYMENT_TARGET=$(deployment_target) CARGO_TARGET_DIR=$TARGET_DIR \
    cargo rustc -p hz-mobile --lib --crate-type staticlib --target "$triple" "${flags[@]}")
  [ -f "$lib" ] || die "cargo built no $lib"
  # Xcode links this library instead of running cargo again in its pre-build phase (scripts/build-rust.sh).
  RUST_SETTINGS=(HZ_SKIP_CARGO=1 "HZ_CARGO_TARGET_DIR=$TARGET_DIR")
}

# The server baked into the app (HZ_SERVER, ADR-0002 O2). A store build names it, so that a forgotten variable
# cannot ship an app that opens on no server, or on the wrong one: it also keeps the Health sync ids of the app
# people have (hz-core, health.rs). HZ_ALLOW_NO_SERVER=1 builds an app that starts with the choice of a server.
check_server() { # [store]
  if [ -n "${HZ_SERVER:-}" ]; then
    note "the app's own server: $HZ_SERVER"
  elif [ "${1:-}" != store ] || [ "${HZ_ALLOW_NO_SERVER:-}" = 1 ]; then
    note "no server of its own: the app starts with the choice of a server"
  else
    die "HZ_SERVER is not set: the server the app opens on, e.g. HZ_SERVER=https://food.example.org (HZ_ALLOW_NO_SERVER=1: an app that starts with the choice of a server)"
  fi
}

PROJECT=
SCHEME=
generate_project() {
  command -v xcodegen >/dev/null || die "xcodegen not found (brew install xcodegen)"
  [ -f "$SPEC" ] || die "$SPEC does not exist"
  note "xcodegen generate"
  (cd "$IOS_DIR" && xcodegen generate --spec "$SPEC" --quiet)
  if [ -n "${HZ_IOS_PROJECT:-}" ]; then
    PROJECT=$HZ_IOS_PROJECT
  else
    local found=()
    while IFS= read -r p; do found+=("$p"); done < <(find "$IOS_DIR" -maxdepth 1 -name '*.xcodeproj' -type d)
    [ ${#found[@]} -eq 1 ] || die "expected one .xcodeproj in $IOS_DIR, found ${#found[@]} (set HZ_IOS_PROJECT)"
    PROJECT=${found[0]}
  fi
  if [ -n "${HZ_IOS_SCHEME:-}" ]; then
    SCHEME=$HZ_IOS_SCHEME
  else
    local name schemes
    name=$(basename "$PROJECT" .xcodeproj)
    schemes=$(xcodebuild -list -json -project "$PROJECT" | /usr/bin/python3 -I -c \
      'import json, sys; print("\n".join(json.load(sys.stdin)["project"].get("schemes", [])))')
    if grep -qx "$name" <<<"$schemes"; then
      SCHEME=$name
    elif [ "$(grep -c . <<<"$schemes")" -eq 1 ]; then
      SCHEME=$schemes
    else
      die "cannot tell the app scheme among: $(tr '\n' ' ' <<<"$schemes")(set HZ_IOS_SCHEME)"
    fi
  fi
  note "project $(basename "$PROJECT"), scheme $SCHEME"
}

# --- simulator (CI) ---------------------------------------------------------------------------------------------

simulator() {
  local out=$IOS_DIR/build/release
  while [ $# -gt 0 ]; do
    case "$1" in
      --out) out=${2:?--out needs a directory}; shift 2 ;;
      *) die "simulator: unknown argument $1" ;;
    esac
  done
  local version=${HZ_VERSION:-} build=${HZ_BUILD_NUMBER:-1}
  [ -n "$version" ] || version=$(workspace_version)
  check_server
  rust_lib aarch64-apple-ios-sim debug
  generate_project
  local derived=$IOS_DIR/build/simulator
  # No certificate and no team: signed ad hoc ("-"), so the HealthKit entitlement is in the app as on a phone.
  note "xcodebuild build (iphonesimulator, ad-hoc signature)"
  xcodebuild build -project "$PROJECT" -scheme "$SCHEME" -configuration Debug -sdk iphonesimulator \
    -destination 'generic/platform=iOS Simulator' -derivedDataPath "$derived" \
    "${RUST_SETTINGS[@]}" CODE_SIGN_IDENTITY=- DEVELOPMENT_TEAM= \
    CURRENT_PROJECT_VERSION="$build" MARKETING_VERSION="$version"
  local app
  app=$(find "$derived/Build/Products/Debug-iphonesimulator" -maxdepth 1 -name '*.app' -type d | head -n 1)
  [ -n "$app" ] || die "no .app in $derived/Build/Products/Debug-iphonesimulator"
  mkdir -p "$out"
  local zip=$out/hvatit-simulator-$version-$build.zip
  rm -f "$zip"
  ditto -c -k --sequesterRsrc --keepParent "$app" "$zip"
  note "done: $zip"
  if [ -n "${GITHUB_OUTPUT:-}" ]; then echo "app_zip=$zip" >>"$GITHUB_OUTPUT"; fi
}

# --- release ----------------------------------------------------------------------------------------------------

TMP=
KEYCHAIN=
OLD_KEYCHAINS=()
INSTALLED_PROFILE=
cleanup() {
  if [ -n "$KEYCHAIN" ]; then
    if [ ${#OLD_KEYCHAINS[@]} -gt 0 ]; then
      security list-keychains -d user -s "${OLD_KEYCHAINS[@]}" >/dev/null 2>&1 || true
    fi
    security delete-keychain "$KEYCHAIN" >/dev/null 2>&1 || true
  fi
  if [ -n "$INSTALLED_PROFILE" ]; then rm -f "$INSTALLED_PROFILE"; fi
  if [ -n "$TMP" ]; then rm -rf "$TMP"; fi
}

setup_manual_signing() { # p12 file, p12 password, profile file -> sets PROFILE_UUID, PROFILE_BUNDLE_ID
  local p12=$1 p12pass=$2 profile=$3 kcpass
  local plist=$TMP/profile.plist
  security cms -D -i "$profile" >"$plist" 2>/dev/null || die "the provisioning profile cannot be decoded"
  PROFILE_UUID=$(plist_get "$plist" UUID) || die "the profile has no UUID"
  local team app_id
  team=$(plist_get "$plist" TeamIdentifier:0) || die "the profile has no team"
  [ "$team" = "$APPLE_TEAM_ID" ] || die "the profile belongs to team $team, not $APPLE_TEAM_ID"
  app_id=$(plist_get "$plist" Entitlements:application-identifier) || die "the profile has no application-identifier"
  PROFILE_BUNDLE_ID=${app_id#"$team".}
  if plist_get "$plist" ProvisionedDevices:0 >/dev/null; then
    die "the profile lists devices: an App Store profile is needed"
  fi
  note "profile $(plist_get "$plist" Name) ($PROFILE_UUID) for $PROFILE_BUNDLE_ID"

  local dir="$HOME/Library/Developer/Xcode/UserData/Provisioning Profiles"
  mkdir -p "$dir"
  if [ ! -f "$dir/$PROFILE_UUID.mobileprovision" ]; then
    cp "$profile" "$dir/$PROFILE_UUID.mobileprovision"
    INSTALLED_PROFILE=$dir/$PROFILE_UUID.mobileprovision
  fi

  # A keychain of its own, removed on exit; its password is random and never leaves this process.
  kcpass=$(openssl rand -hex 24)
  KEYCHAIN=$TMP/hvatit-signing.keychain-db
  while IFS= read -r k; do OLD_KEYCHAINS+=("$k"); done < <(security list-keychains -d user | sed -e 's/^[[:space:]]*"//' -e 's/"$//')
  security create-keychain -p "$kcpass" "$KEYCHAIN"
  security set-keychain-settings -lut 7200 "$KEYCHAIN"
  security unlock-keychain -p "$kcpass" "$KEYCHAIN"
  # `security import` takes the .p12 password only as an argument (visible to `ps` for a moment).
  security import "$p12" -k "$KEYCHAIN" -P "$p12pass" -T /usr/bin/codesign -T /usr/bin/security >/dev/null ||
    die "the distribution certificate cannot be imported (wrong IOS_DIST_P12_PASSWORD?)"
  security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$kcpass" "$KEYCHAIN" >/dev/null
  security list-keychains -d user -s "$KEYCHAIN" "${OLD_KEYCHAINS[@]}"
  security find-identity -v -p codesigning "$KEYCHAIN" | grep -q 'Apple Distribution' ||
    die "the .p12 holds no Apple Distribution identity"
}

release() {
  local upload=xcode signing=automatic internal_only=0 out=$IOS_DIR/build/release
  while [ $# -gt 0 ]; do
    case "$1" in
      --upload) upload=${2:?--upload needs xcode, altool or none}; shift 2 ;;
      --signing) signing=${2:?--signing needs automatic or manual}; shift 2 ;;
      --internal-only) internal_only=1; shift ;;
      --out) out=${2:?--out needs a directory}; shift 2 ;;
      -h | --help) usage; exit 0 ;;
      *) die "unknown argument $1 (see --help)" ;;
    esac
  done
  case "$upload" in xcode | altool | none) ;; *) die "--upload must be xcode, altool or none" ;; esac
  case "$signing" in automatic | manual) ;; *) die "--signing must be automatic or manual" ;; esac

  # The keys come first: nothing is built without them.
  local p8_b64=${ASC_KEY_P8_BASE64:-} p8=${ASC_KEY_P8:-}
  local p12_b64=${IOS_DIST_P12_BASE64:-} p12=${IOS_DIST_P12:-} p12pass=${IOS_DIST_P12_PASSWORD:-}
  local prof_b64=${IOS_APPSTORE_PROFILE_BASE64:-} prof=${IOS_APPSTORE_PROFILE:-}
  # Neither cargo build scripts nor Xcode build phases get to see the secrets.
  export -n ASC_KEY_P8_BASE64 IOS_DIST_P12_BASE64 IOS_DIST_P12_PASSWORD IOS_APPSTORE_PROFILE_BASE64 2>/dev/null || true
  [[ "${APPLE_TEAM_ID:-}" =~ ^[A-Z0-9]{10}$ ]] || missing_keys "APPLE_TEAM_ID is not a 10-character Team ID"
  [ -n "${ASC_KEY_ID:-}" ] || missing_keys "ASC_KEY_ID is empty"
  [ -n "${ASC_ISSUER_ID:-}" ] || missing_keys "ASC_ISSUER_ID is empty"
  [ -n "$p8" ] || [ -n "$p8_b64" ] || missing_keys "neither ASC_KEY_P8 nor ASC_KEY_P8_BASE64 is set"
  if [ "$signing" = manual ]; then
    [ -n "$p12" ] || [ -n "$p12_b64" ] || missing_keys "manual signing: neither IOS_DIST_P12 nor IOS_DIST_P12_BASE64 is set"
    [ -n "$p12pass" ] || missing_keys "manual signing: IOS_DIST_P12_PASSWORD is empty"
    [ -n "$prof" ] || [ -n "$prof_b64" ] || missing_keys "manual signing: no App Store provisioning profile"
  fi
  local build=${HZ_BUILD_NUMBER:-}
  [[ "$build" =~ ^[1-9][0-9]{0,8}$ ]] || die "HZ_BUILD_NUMBER must be the next build number, a positive integer (got '$build')"
  local version=${HZ_VERSION:-}
  [ -n "$version" ] || version=$(workspace_version)
  [[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "version '$version' is not X.Y.Z (app/Cargo.toml or HZ_VERSION)"
  check_server store

  [ "$(uname -s)" = Darwin ] || die "an iOS release needs macOS with Xcode"
  local t
  for t in xcodebuild xcrun security codesign ditto openssl; do command -v "$t" >/dev/null || die "$t not found"; done
  note "$(xcodebuild -version | tr '\n' ' ')"

  TMP=$(mktemp -d)
  trap cleanup EXIT
  chmod 700 "$TMP"
  mkdir -p "$TMP/private_keys"
  if [ -z "$p8" ]; then
    p8=$TMP/private_keys/AuthKey_$ASC_KEY_ID.p8
    decode_to "$p8_b64" "$p8" || die "ASC_KEY_P8_BASE64 is not valid base64"
  fi
  grep -q 'BEGIN PRIVATE KEY' "$p8" || die "$p8 is not an App Store Connect .p8 key"
  local auth=(-allowProvisioningUpdates -authenticationKeyPath "$p8" -authenticationKeyID "$ASC_KEY_ID"
    -authenticationKeyIssuerID "$ASC_ISSUER_ID")

  local signing_settings=(DEVELOPMENT_TEAM="$APPLE_TEAM_ID")
  PROFILE_UUID=
  PROFILE_BUNDLE_ID=
  if [ "$signing" = manual ]; then
    if [ -z "$p12" ]; then
      p12=$TMP/distribution.p12
      decode_to "$p12_b64" "$p12" || die "IOS_DIST_P12_BASE64 is not valid base64"
    fi
    if [ -z "$prof" ]; then
      prof=$TMP/appstore.mobileprovision
      decode_to "$prof_b64" "$prof" || die "IOS_APPSTORE_PROFILE_BASE64 is not valid base64"
    fi
    setup_manual_signing "$p12" "$p12pass" "$prof"
    signing_settings+=(CODE_SIGN_STYLE=Manual "CODE_SIGN_IDENTITY=Apple Distribution"
      PROVISIONING_PROFILE_SPECIFIER="$PROFILE_UUID" OTHER_CODE_SIGN_FLAGS="--keychain $KEYCHAIN")
  else
    signing_settings+=(CODE_SIGN_STYLE=Automatic)
  fi
  note "version $version ($build), team $APPLE_TEAM_ID, $signing signing, upload: $upload"

  # 1. Rust and the project.
  rust_lib aarch64-apple-ios release
  generate_project

  # 2. Archive.
  mkdir -p "$out"
  local archive=$out/hvatit-$version-$build.xcarchive
  rm -rf "$archive"
  note "xcodebuild archive"
  xcodebuild archive -project "$PROJECT" -scheme "$SCHEME" -configuration Release \
    -destination 'generic/platform=iOS' -archivePath "$archive" "${auth[@]}" "${RUST_SETTINGS[@]}" \
    "${signing_settings[@]}" CURRENT_PROJECT_VERSION="$build" MARKETING_VERSION="$version"

  # 3. What App Store Connect will read from it.
  local app info bundle_id
  app=$(find "$archive/Products/Applications" -maxdepth 1 -name '*.app' -type d | head -n 1)
  [ -n "$app" ] || die "no .app in the archive"
  info=$app/Info.plist
  bundle_id=$(plist_get "$info" CFBundleIdentifier)
  [ "$(plist_get "$info" CFBundleVersion)" = "$build" ] ||
    die "CFBundleVersion is $(plist_get "$info" CFBundleVersion), not $build: Info.plist must use \$(CURRENT_PROJECT_VERSION)"
  [ "$(plist_get "$info" CFBundleShortVersionString)" = "$version" ] ||
    die "CFBundleShortVersionString is $(plist_get "$info" CFBundleShortVersionString), not $version: Info.plist must use \$(MARKETING_VERSION)"
  if [ -n "${HZ_EXPECT_BUNDLE_ID:-}" ] && [ "$bundle_id" != "$HZ_EXPECT_BUNDLE_ID" ]; then
    die "the bundle id is $bundle_id, expected $HZ_EXPECT_BUNDLE_ID"
  fi
  if [ -n "$PROFILE_BUNDLE_ID" ] && [ "$PROFILE_BUNDLE_ID" != "$bundle_id" ]; then
    die "the profile is for $PROFILE_BUNDLE_ID, the app is $bundle_id"
  fi
  codesign --verify --deep --strict "$app" || die "the archived app does not pass codesign --verify"
  local ents
  ents=$(codesign -d --entitlements - --xml "$app" 2>/dev/null | /usr/bin/python3 -I -c \
    'import plistlib, sys; print("\n".join(sorted(plistlib.loads(sys.stdin.buffer.read()))))' || true)
  grep -qx 'com.apple.developer.healthkit' <<<"$ents" || die "the signed app has no HealthKit entitlement"
  if ! grep -qx 'com.apple.developer.healthkit.background-delivery' <<<"$ents"; then
    warn "no HealthKit background delivery entitlement in the signed app"
  fi

  # 4. Export: upload to App Store Connect, or an .ipa.
  local destination="upload"
  if [ "$upload" != xcode ]; then destination="export"; fi
  local options=$TMP/ExportOptions.plist
  {
    cat <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>method</key><string>app-store-connect</string>
  <key>destination</key><string>$destination</string>
  <key>teamID</key><string>$APPLE_TEAM_ID</string>
  <key>signingStyle</key><string>$signing</string>
  <key>manageAppVersionAndBuildNumber</key><false/>
  <key>uploadSymbols</key><true/>
  <key>stripSwiftSymbols</key><true/>
EOF
    if (( internal_only )); then echo '  <key>testFlightInternalTestingOnly</key><true/>'; fi
    if [ "$signing" = manual ]; then
      cat <<EOF
  <key>signingCertificate</key><string>Apple Distribution</string>
  <key>provisioningProfiles</key>
  <dict>
    <key>$bundle_id</key><string>$PROFILE_UUID</string>
  </dict>
EOF
    fi
    echo '</dict>'
    echo '</plist>'
  } >"$options"
  plutil -lint "$options" >/dev/null || die "ExportOptions.plist is not valid"

  local export_dir=$out/export-$build
  rm -rf "$export_dir"
  note "xcodebuild -exportArchive (destination $destination)"
  xcodebuild -exportArchive -archivePath "$archive" -exportOptionsPlist "$options" -exportPath "$export_dir" "${auth[@]}"

  local ipa=
  if [ "$destination" = export ]; then
    local exported
    exported=$(find "$export_dir" -maxdepth 1 -name '*.ipa' | head -n 1)
    [ -n "$exported" ] || die "no .ipa in $export_dir"
    ipa=$out/hvatit-$version-$build.ipa
    mv "$exported" "$ipa"
  fi
  if [ "$upload" = altool ]; then
    note "xcrun altool --upload-package"
    xcrun altool --upload-package "$ipa" --api-key "$ASC_KEY_ID" --api-issuer "$ASC_ISSUER_ID" --p8-file-path "$p8" \
      --show-progress || die "altool upload failed"
  fi

  note "done: $bundle_id $version ($build)"
  case "$upload" in
    xcode | altool) note "uploaded: App Store Connect → TestFlight shows the build after processing (10–30 min)" ;;
    none) note "kept: $ipa (upload later with Transporter or: $0 --upload altool)" ;;
  esac
  if [ -n "${GITHUB_OUTPUT:-}" ]; then
    {
      echo "archive=$archive"
      echo "export_dir=$export_dir"
      if [ -n "$ipa" ]; then echo "ipa=$ipa"; fi
      echo "bundle_id=$bundle_id"
      echo "version=$version"
      echo "build=$build"
    } >>"$GITHUB_OUTPUT"
  fi
  if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
    local where=$upload
    if (( internal_only )); then where="$where, TestFlight internal testing only"; fi
    {
      echo "### iOS $version ($build)"
      echo
      echo "| | |"
      echo "|---|---|"
      echo "| bundle id | \`$bundle_id\` |"
      echo "| signing | $signing |"
      echo "| upload | $where |"
      echo "| Xcode | $(xcodebuild -version | head -n 1) |"
    } >>"$GITHUB_STEP_SUMMARY"
  fi
}

case "${1:-}" in
  simulator) shift; simulator "$@" ;;
  env-template) shift; env_template "$@" ;;
  -h | --help | help) usage ;;
  *) release "$@" ;;
esac
