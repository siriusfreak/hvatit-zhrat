#!/usr/bin/env bash
# Signed release of the Android app «Хватит жрать»: the Rust library (cargo-ndk, release profile), the Gradle
# bundle of one flavor, the AAB signed with the Google Play upload key (jarsigner), checks of versionCode,
# versionName, package, signer and 16 KB pages, and on request a universal APK signed with the same key
# (sideloading, e.g. the `auto` flavor). .github/workflows/release-android.yml runs the same script.
# Keys, accounts and the whole procedure: docs/app/RELEASE.md.
#
#   app/mobile/release-android.sh [--flavor play|auto] [--apk] [--abis arm64-v8a,x86_64] [--out DIR]
#   app/mobile/release-android.sh verify-16k FILE...   .so, .apk or .aab ready for 16 KB pages (needs no keys)
#   app/mobile/release-android.sh env-template         a file for `op run --env-file` to fill in (1Password)
#
# The Rust library always comes from this run (release profile, this environment's HZ_SERVER; cargo rebuilds
# only what changed): nothing already in jniLibs is reused, because build-android.sh puts its debug library there.
#
# Environment (the names of app/mobile/android/app/build.gradle.kts). The release refuses to start without the
# keys and the build number:
#   HZ_UPLOAD_KEYSTORE_BASE64    the upload keystore (PKCS12 or JKS) as base64; or HZ_UPLOAD_KEYSTORE = its path
#   HZ_UPLOAD_KEYSTORE_PASSWORD  keystore password
#   HZ_UPLOAD_KEY_PASSWORD       key password (default: the keystore password, as PKCS12 requires)
#   HZ_UPLOAD_KEY_ALIAS          key alias (default: upload)
#   HZ_BUILD_NUMBER              versionCode, above every build uploaded before (CI: run number + HZ_BUILD_OFFSET)
#   HZ_VERSION                   versionName (default: [workspace.package] version in app/Cargo.toml)
#   HZ_EXPECT_APPLICATION_ID     fail unless the AAB's package is this one (CI: ru.siriusfrk.hvatit for Play)
#   HZ_SERVER                    the server the app opens on, baked into the build (ADR-0002 O2): a release
#                                refuses to start without it; HZ_ALLOW_NO_SERVER=1 instead builds an app without a
#                                server of its own, which starts with the choice of one
#   ANDROID_HOME, ANDROID_NDK_HOME, JAVA_HOME, BUNDLETOOL_JAR: found automatically when unset
# Gradle builds the bundle unsigned (the keys are kept from it and from cargo); this script signs it.
# Output: app/mobile/android/build/release/hvatit-<flavor>-<version>-<build>.aab (+ .apk, mapping, .sha256).
#
# From 1Password, without exporting a secret into the shell: `env-template > release-android.env` outside the
# repository, put in your vault, item and server, then
#   HZ_BUILD_NUMBER=42 op run --env-file=release-android.env -- app/mobile/release-android.sh --flavor play
set -euo pipefail

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
APP_DIR=$ROOT/app
ANDROID_DIR=$APP_DIR/mobile/android
JNI_DIR=$ANDROID_DIR/app/src/main/jniLibs
BUNDLETOOL_VERSION=1.18.3
BUNDLETOOL_SHA256=a099cfa1543f55593bc2ed16a70a7c67fe54b1747bb7301f37fdfd6d91028e29
PAGE=16384

die() { echo "release-android: $*" >&2; exit 1; }
note() { echo "==> $*" >&2; }
warn() { echo "warning: $*" >&2; }

usage() { # the header comment of this file
  awk 'NR > 1 && /^#/ { sub(/^# ?/, ""); print; next } NR > 1 { exit }' "${BASH_SOURCE[0]}"
}

env_template() {
  cat <<'EOF'
# For `op run --env-file` (1Password): op resolves the references for the child process only. Put in your vault
# and item name (docs/app/RELEASE.md, § 2) and your server; keep the file outside the repository.
HZ_UPLOAD_KEYSTORE_BASE64=op://<vault>/<upload key>/keystore-base64
HZ_UPLOAD_KEYSTORE_PASSWORD=op://<vault>/<upload key>/password
HZ_UPLOAD_KEY_ALIAS=op://<vault>/<upload key>/key-alias
# The server the app opens on (not a secret).
HZ_SERVER=https://<server>
EOF
}

missing_keys() {
  cat >&2 <<EOF
release-android: refusing to build without the upload key: $*

The release is signed with the Google Play upload key (docs/app/RELEASE.md, «Ключ загрузки»). From your
secret manager, without exporting a secret into the shell; with 1Password:

  app/mobile/release-android.sh env-template > ~/release-android.env    # put in your vault, item and server
  HZ_BUILD_NUMBER=<next versionCode> op run --env-file=\$HOME/release-android.env -- \\
    app/mobile/release-android.sh --flavor play
EOF
  exit 2
}

# The server baked into the app (HZ_SERVER, ADR-0002 O2). A store build names it, so that a forgotten variable
# cannot ship an app that opens on no server, or on the wrong one: it also keeps the Health sync ids of the app
# people have (hz-core, health.rs). HZ_ALLOW_NO_SERVER=1 builds an app that starts with the choice of a server.
check_server() {
  if [ -n "${HZ_SERVER:-}" ]; then
    note "the app's own server: $HZ_SERVER"
  elif [ "${HZ_ALLOW_NO_SERVER:-}" = 1 ]; then
    note "no server of its own: the app starts with the choice of a server"
  else
    die "HZ_SERVER is not set: the server the app opens on, e.g. HZ_SERVER=https://food.example.org (HZ_ALLOW_NO_SERVER=1: an app that starts with the choice of a server)"
  fi
}

sha256() {
  if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1" | awk '{ print $1 }'; else shasum -a 256 "$1" | awk '{ print $1 }'; fi
}

# --- tools ------------------------------------------------------------------------------------------------------

find_sdk() {
  local d
  for d in "${ANDROID_HOME:-}" "${ANDROID_SDK_ROOT:-}" "$HOME/Library/Android/sdk" "$HOME/Android/Sdk" /usr/local/lib/android/sdk; do
    if [ -n "$d" ] && { [ -d "$d/build-tools" ] || [ -d "$d/platform-tools" ]; }; then
      echo "$d"
      return 0
    fi
  done
  return 1
}

newest_dir() { # the newest version-named subdirectory of $1
  local v
  [ -d "$1" ] || return 1
  v=$(find "$1" -mindepth 1 -maxdepth 1 -type d -exec basename {} \; | sort -V | tail -n 1)
  [ -n "$v" ] || return 1
  echo "$1/$v"
}

find_ndk() {
  local sdk
  if [ -n "${ANDROID_NDK_HOME:-}" ] && [ -d "$ANDROID_NDK_HOME" ]; then
    echo "$ANDROID_NDK_HOME"
    return 0
  fi
  sdk=$(find_sdk) || return 1
  newest_dir "$sdk/ndk"
}

find_readelf() {
  local ndk tool
  if ndk=$(find_ndk 2>/dev/null); then
    for tool in "$ndk"/toolchains/llvm/prebuilt/*/bin/llvm-readelf; do
      if [ -x "$tool" ]; then
        echo "$tool"
        return 0
      fi
    done
  fi
  command -v llvm-readelf 2>/dev/null || command -v readelf 2>/dev/null
}

find_build_tool() { # zipalign or apksigner of the newest build-tools
  local sdk bt
  sdk=$(find_sdk) || return 1
  bt=$(newest_dir "$sdk/build-tools") || return 1
  [ -x "$bt/$1" ] || return 1
  echo "$bt/$1"
}

bundletool() {
  local jar=${BUNDLETOOL_JAR:-}
  if [ -z "$jar" ]; then
    jar=${XDG_CACHE_HOME:-$HOME/.cache}/hvatit-release/bundletool-all-$BUNDLETOOL_VERSION.jar
    if [ ! -f "$jar" ] || [ "$(sha256 "$jar")" != "$BUNDLETOOL_SHA256" ]; then
      mkdir -p "$(dirname "$jar")"
      note "downloading bundletool $BUNDLETOOL_VERSION"
      curl -fsSL --retry 3 -o "$jar.part" \
        "https://github.com/google/bundletool/releases/download/$BUNDLETOOL_VERSION/bundletool-all-$BUNDLETOOL_VERSION.jar"
      if [ "$(sha256 "$jar.part")" != "$BUNDLETOOL_SHA256" ]; then
        rm -f "$jar.part"
        die "bundletool checksum mismatch"
      fi
      mv "$jar.part" "$jar"
    fi
  fi
  java -jar "$jar" "$@"
}

# --- 16 KB pages ------------------------------------------------------------------------------------------------

READELF=
check_so() { # every PT_LOAD segment of the library aligned to 16 KB or more
  local so=$1 name=${2:-$1} aligns a bad=0
  if [ -z "$READELF" ]; then
    READELF=$(find_readelf) || die "llvm-readelf not found (set ANDROID_NDK_HOME)"
  fi
  aligns=$("$READELF" -lW "$so" | awk '$1 == "LOAD" { print $NF }')
  [ -n "$aligns" ] || die "$name: no LOAD segments (not an ELF library?)"
  for a in $aligns; do
    if (( a < PAGE )); then bad=1; fi
  done
  if (( bad )); then
    echo "FAIL $name: LOAD alignment $(echo "$aligns" | tr '\n' ' ')(must be 0x4000 or more)" >&2
    return 1
  fi
  echo "ok   $name: LOAD alignment $(echo "$aligns" | sort -u | tr '\n' ' ')"
}

check_libs_in_zip() { # the .so entries of an APK or AAB that match $2
  local zip=$1 pattern=$2 dir entry failed=0 count=0
  dir=$(mktemp -d)
  while IFS= read -r entry; do
    count=$((count + 1))
    unzip -p "$zip" "$entry" >"$dir/lib.so"
    check_so "$dir/lib.so" "$(basename "$zip"):$entry" || failed=1
  done < <(unzip -Z1 "$zip" | grep -E "$pattern" || true)
  rm -rf "$dir"
  if (( count == 0 )); then warn "$(basename "$zip"): no native libraries inside"; fi
  return "$failed"
}

verify_16k() {
  local f failed=0 zipalign config
  [ $# -gt 0 ] || die "verify-16k: name at least one .so, .apk or .aab"
  for f in "$@"; do
    [ -f "$f" ] || die "verify-16k: $f does not exist"
    case "$f" in
      *.so)
        check_so "$f" || failed=1
        ;;
      *.apk)
        check_libs_in_zip "$f" '^lib/[^/]+/[^/]+\.so$' || failed=1
        zipalign=$(find_build_tool zipalign) || die "zipalign not found (Android SDK build-tools 35 or newer)"
        if "$zipalign" -c -P 16 4 "$f" >/dev/null 2>&1; then
          echo "ok   $(basename "$f"): uncompressed libraries sit on 16 KB boundaries"
        else
          "$zipalign" -c -P 16 -v 4 "$f" | grep -v '(OK' >&2 || true
          echo "FAIL $(basename "$f"): zipalign -c -P 16" >&2
          failed=1
        fi
        ;;
      *.aab)
        check_libs_in_zip "$f" '^[^/]+/lib/[^/]+/[^/]+\.so$' || failed=1
        config=$(bundletool dump config --bundle="$f")
        if grep -q 'PAGE_ALIGNMENT_16K' <<<"$config"; then
          echo "ok   $(basename "$f"): the bundle asks Play for 16 KB alignment of native libraries"
        else
          echo "FAIL $(basename "$f"): no PAGE_ALIGNMENT_16K in the bundle config (old AGP or legacy packaging)" >&2
          failed=1
        fi
        ;;
      *)
        die "verify-16k: $f is not a .so, .apk or .aab"
        ;;
    esac
  done
  return "$failed"
}

# --- release ----------------------------------------------------------------------------------------------------

workspace_version() {
  awk '/^\[workspace\.package\]/ { s = 1; next } /^\[/ { s = 0 } s && $1 == "version" { gsub(/"/, "", $3); print $3; exit }' \
    "$APP_DIR/Cargo.toml"
}

TMP=
cleanup() {
  if [ -n "$TMP" ]; then rm -rf "$TMP"; fi
}

release() {
  local flavor=play want_apk=0 abis=arm64-v8a out=$ANDROID_DIR/build/release
  while [ $# -gt 0 ]; do
    case "$1" in
      --flavor) flavor=${2:?--flavor needs play or auto}; shift 2 ;;
      --apk) want_apk=1; shift ;;
      --abis) abis=${2:?--abis needs a comma-separated list}; shift 2 ;;
      --out) out=${2:?--out needs a directory}; shift 2 ;;
      -h | --help) usage; exit 0 ;;
      *) die "unknown argument $1 (see --help)" ;;
    esac
  done
  case "$flavor" in play | auto) ;; *) die "--flavor must be play or auto" ;; esac

  # The keys come first: nothing is built without them.
  local storepass=${HZ_UPLOAD_KEYSTORE_PASSWORD:-} keypass=${HZ_UPLOAD_KEY_PASSWORD:-} ks_b64=${HZ_UPLOAD_KEYSTORE_BASE64:-}
  local ks=${HZ_UPLOAD_KEYSTORE:-} alias=${HZ_UPLOAD_KEY_ALIAS:-upload}
  [ -n "$keypass" ] || keypass=$storepass
  # Neither cargo build scripts nor Gradle plugins get to see the keys, only keytool and jarsigner do. Without
  # HZ_UPLOAD_KEYSTORE in its environment Gradle also leaves the bundle unsigned (build.gradle.kts).
  export -n HZ_UPLOAD_KEYSTORE HZ_UPLOAD_KEYSTORE_PASSWORD HZ_UPLOAD_KEY_PASSWORD HZ_UPLOAD_KEY_ALIAS \
    HZ_UPLOAD_KEYSTORE_BASE64 2>/dev/null || true
  check_server
  [ -n "$storepass" ] || missing_keys "HZ_UPLOAD_KEYSTORE_PASSWORD is empty"
  [ -n "$ks" ] || [ -n "$ks_b64" ] || missing_keys "neither HZ_UPLOAD_KEYSTORE nor HZ_UPLOAD_KEYSTORE_BASE64 is set"
  local build=${HZ_BUILD_NUMBER:-}
  if ! [[ "$build" =~ ^[1-9][0-9]{0,9}$ ]] || (( build > 2100000000 )); then
    die "HZ_BUILD_NUMBER must be the next versionCode, 1..2100000000 (got '$build')"
  fi
  local version=${HZ_VERSION:-}
  [ -n "$version" ] || version=$(workspace_version)
  [[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "version '$version' is not X.Y.Z (app/Cargo.toml or HZ_VERSION)"

  local t
  for t in java keytool jarsigner unzip zip curl awk; do
    command -v "$t" >/dev/null || die "$t not found"
  done
  local java_spec
  java_spec=$(java -XshowSettings:properties -version 2>&1 | awk -F'= ' '/java.specification.version/ { print $2 }')
  if ! [ "${java_spec%%.*}" -ge 17 ] 2>/dev/null; then die "AGP 9 needs JDK 17 or newer (java is ${java_spec:-unknown})"; fi
  local sdk apksigner
  sdk=$(find_sdk) || die "Android SDK not found (set ANDROID_HOME)"
  export ANDROID_HOME=$sdk
  apksigner=$(find_build_tool apksigner) || die "apksigner not found in $sdk/build-tools"

  TMP=$(mktemp -d)
  trap cleanup EXIT
  chmod 700 "$TMP"
  if [ -z "$ks" ]; then
    ks=$TMP/upload.keystore
    if ! (umask 077 && printf '%s' "$ks_b64" | tr -d ' \r\n\t' | base64 --decode >"$ks") 2>/dev/null; then
      die "HZ_UPLOAD_KEYSTORE_BASE64 is not valid base64"
    fi
  fi
  [ -s "$ks" ] || die "keystore $ks is empty or missing"

  local listing cert_sha256 sigalg
  if ! listing=$(HZ__STOREPASS=$storepass keytool -list -v -keystore "$ks" -storepass:env HZ__STOREPASS -alias "$alias" 2>&1); then
    die "cannot open the keystore with this password and alias '$alias': $(echo "$listing" | head -n 1)"
  fi
  cert_sha256=$(awk '/SHA256:/ { print $2; exit }' <<<"$listing")
  [ -n "$cert_sha256" ] || die "no SHA-256 fingerprint for alias '$alias'"
  case "$(awk -F': ' '/Subject Public Key Algorithm/ { print $2; exit }' <<<"$listing")" in
    *RSA*) sigalg=SHA256withRSA ;;
    *EC*) sigalg=SHA256withECDSA ;;
    *) die "the upload key must be RSA or EC" ;;
  esac
  note "upload key '$alias', certificate SHA-256 $cert_sha256"
  note "flavor $flavor, version $version ($build)"

  # 1. The Rust library at the android-release profile, API level = minSdk (the cargo-ndk call of build-android.sh).
  local min_sdk
  min_sdk=$(sed -n 's/^[[:space:]]*minSdk[[:space:]]*=[[:space:]]*\([0-9][0-9]*\).*/\1/p' "$ANDROID_DIR/app/build.gradle.kts" 2>/dev/null | head -n 1 || true)
  min_sdk=${min_sdk:-26}
  command -v cargo-ndk >/dev/null || die "cargo-ndk not found (cargo install --locked cargo-ndk --version 4.1.2)"
  local ndk abi
  ndk=$(find_ndk) || die "Android NDK not found (set ANDROID_NDK_HOME)"
  local targets=()
  IFS=, read -r -a abi_list <<<"$abis"
  for abi in "${abi_list[@]}"; do targets+=(-t "$abi"); done
  [ ${#targets[@]} -gt 0 ] || die "--abis is empty"
  if [ -n "${RUSTFLAGS:-}" ]; then warn "RUSTFLAGS would replace the 16 KB flags of app/.cargo/config.toml: ignored"; fi
  # A debug library of build-android.sh, one built with another HZ_SERVER, or other ABIs' leftovers must not end
  # up in the release: jniLibs holds exactly what this cargo run produces.
  rm -rf "$JNI_DIR"
  note "cargo ndk ${targets[*]} -P $min_sdk (NDK $(basename "$ndk"))"
  # Profile `android-release` (app/.cargo/config.toml): release, but the library keeps its symbol table, which
  # AGP extracts for Play Console's native crash reports (debugSymbolLevel) and strips from the packed copy.
  (cd "$APP_DIR" && env -u RUSTFLAGS -u CARGO_ENCODED_RUSTFLAGS ANDROID_NDK_HOME="$ndk" \
    cargo ndk "${targets[@]}" -P "$min_sdk" -o "$JNI_DIR" build -p hz-mobile --lib --profile android-release --locked)
  # cargo-ndk copies every cdylib of the build, gpui-mobile's own too: only the app's library belongs in the app.
  if [ -d "$JNI_DIR" ]; then find "$JNI_DIR" -name '*.so' ! -name libhvatit_mobile.so -delete; fi
  # The ABIs that have the app's library; Gradle packs exactly these (-Phz.abis, abiFilters).
  local so built_abis=""
  while IFS= read -r so; do
    check_so "$so" "${so#"$ANDROID_DIR"/}" || die "a native library is not aligned to 16 KB pages"
    built_abis="$built_abis${built_abis:+,}$(basename "$(dirname "$so")")"
  done < <(find "$JNI_DIR" -name libhvatit_mobile.so 2>/dev/null | sort)
  [ -n "$built_abis" ] || die "cargo-ndk left no libhvatit_mobile.so in $JNI_DIR"
  if [ "$built_abis" != "$(tr ',' '\n' <<<"$abis" | sort | paste -sd, -)" ]; then
    die "cargo-ndk built $built_abis, asked for $abis"
  fi

  # 2. The bundle. Without HZ_UPLOAD_KEYSTORE Gradle has no release signingConfig: the AAB comes out unsigned
  # and is signed below.
  local cap bundle_dir mapping_dir built
  cap=$(printf '%s' "${flavor:0:1}" | tr '[:lower:]' '[:upper:]')${flavor:1}
  bundle_dir=$ANDROID_DIR/app/build/outputs/bundle/${flavor}Release
  mapping_dir=$ANDROID_DIR/app/build/outputs/mapping/${flavor}Release
  rm -rf "$bundle_dir" "$mapping_dir"
  note "gradle :app:bundle${cap}Release (ABIs $built_abis)"
  (cd "$ANDROID_DIR" && ./gradlew --stacktrace -Phz.versionCode="$build" -Phz.versionName="$version" \
    -Phz.abis="$built_abis" ":app:bundle${cap}Release")
  built=$(find "$bundle_dir" -maxdepth 1 -name '*.aab' | head -n 1)
  [ -n "$built" ] || die "no AAB in $bundle_dir"

  # 3. Sign with the upload key. A foreign signature (a debug key, say) is removed first.
  local aab=$TMP/app.aab
  cp "$built" "$aab"
  if ! grep -q 'jar is unsigned' <<<"$(jarsigner -verify "$aab" 2>&1 || true)"; then
    if keytool -printcert -jarfile "$aab" 2>/dev/null | grep -q "SHA256: $cert_sha256"; then
      note "the AAB is already signed with the upload key"
    else
      warn "the AAB carries another signature: replacing it"
      zip -q -d "$aab" 'META-INF/*.SF' 'META-INF/*.RSA' 'META-INF/*.EC' 'META-INF/*.DSA' 'META-INF/MANIFEST.MF' ||
        [ $? -eq 12 ] || die "could not remove the old signature"
    fi
  fi
  if grep -q 'jar is unsigned' <<<"$(jarsigner -verify "$aab" 2>&1 || true)"; then
    HZ__STOREPASS=$storepass HZ__KEYPASS=$keypass jarsigner -keystore "$ks" \
      -storepass:env HZ__STOREPASS -keypass:env HZ__KEYPASS -sigalg "$sigalg" -digestalg SHA-256 \
      "$aab" "$alias" >/dev/null || die "jarsigner failed"
  fi
  grep -q 'jar verified' <<<"$(jarsigner -verify "$aab" 2>&1 || true)" || die "the signed AAB does not verify"
  keytool -printcert -jarfile "$aab" | grep -q "SHA256: $cert_sha256" || die "the AAB is not signed with the upload key"

  # 4. What Play reads from it.
  local got_code got_name app_id
  got_code=$(bundletool dump manifest --bundle="$aab" --xpath=/manifest/@android:versionCode | tr -d '[:space:]')
  got_name=$(bundletool dump manifest --bundle="$aab" --xpath=/manifest/@android:versionName | tr -d '[:space:]')
  app_id=$(bundletool dump manifest --bundle="$aab" --xpath=/manifest/@package | tr -d '[:space:]')
  [ "$got_code" = "$build" ] || die "versionCode of the AAB is '$got_code', not $build: does the Gradle build read -Phz.versionCode?"
  [ "$got_name" = "$version" ] || die "versionName of the AAB is '$got_name', not $version: does the Gradle build read -Phz.versionName?"
  if [ -n "${HZ_EXPECT_APPLICATION_ID:-}" ] && [ "$app_id" != "$HZ_EXPECT_APPLICATION_ID" ]; then
    die "the AAB's package is $app_id, expected $HZ_EXPECT_APPLICATION_ID"
  fi
  verify_16k "$aab" || die "the AAB is not ready for 16 KB devices"

  mkdir -p "$out"
  local base=$out/hvatit-$flavor-$version-$build mapping=
  cp "$aab" "$base.aab"
  local outputs=("$base.aab")
  # R8's mapping, for readable Java/Kotlin stack traces in Play Console (the native symbols are inside the AAB).
  if [ -f "$mapping_dir/mapping.txt" ]; then
    mapping=$base-mapping.txt
    cp "$mapping_dir/mapping.txt" "$mapping"
    outputs+=("$mapping")
  fi

  # 5. On request: the universal APK of the same bundle, signed with the same key.
  if (( want_apk )); then
    (umask 077 && printf '%s' "$storepass" >"$TMP/ks.pass" && printf '%s' "$keypass" >"$TMP/key.pass")
    bundletool build-apks --bundle="$aab" --output="$TMP/universal.apks" --mode=universal \
      --ks="$ks" --ks-key-alias="$alias" --ks-pass="file:$TMP/ks.pass" --key-pass="file:$TMP/key.pass" >/dev/null
    rm -f "$TMP/ks.pass" "$TMP/key.pass"
    unzip -p "$TMP/universal.apks" universal.apk >"$base.apk"
    "$apksigner" verify --print-certs "$base.apk" | grep -qi "SHA-256 digest: $(tr -d ':' <<<"$cert_sha256")" ||
      die "the APK is not signed with the upload key"
    verify_16k "$base.apk" || die "the APK is not ready for 16 KB devices"
    outputs+=("$base.apk")
  fi

  local f
  (cd "$out" && for f in "${outputs[@]}"; do echo "$(sha256 "$f")  $(basename "$f")"; done) >"$base.sha256"
  note "done: $app_id $version ($build)"
  printf '  %s\n' "${outputs[@]}" "$base.sha256" >&2

  if [ -n "${GITHUB_OUTPUT:-}" ]; then
    {
      echo "aab=$base.aab"
      if (( want_apk )); then echo "apk=$base.apk"; fi
      if [ -n "$mapping" ]; then echo "mapping=$mapping"; fi
      echo "sha256=$base.sha256"
      echo "application_id=$app_id"
      echo "version=$version"
      echo "build=$build"
    } >>"$GITHUB_OUTPUT"
  fi
  if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
    {
      echo "### Android \`$flavor\` $version ($build)"
      echo
      echo "| | |"
      echo "|---|---|"
      echo "| package | \`$app_id\` |"
      echo "| upload certificate SHA-256 | \`$cert_sha256\` |"
      for f in "${outputs[@]}"; do echo "| $(basename "$f") | $(du -h "$f" | cut -f1) |"; done
    } >>"$GITHUB_STEP_SUMMARY"
  fi
}

case "${1:-}" in
  verify-16k) shift; verify_16k "$@" ;;
  env-template) env_template ;;
  -h | --help | help) usage ;;
  *) release "$@" ;;
esac
