#!/usr/bin/env bash
# Builds the Android app (Rust library + APK), optionally installs it on a device or an emulator, starts it and
# takes a screenshot.
#
#   app/mobile/build-android.sh [--flavor auto|play] [--release] [--abi arm64-v8a|x86_64]... [--bundle] [--e2e]
#                               [--no-run] [--avd NAME] [--gpu MODE] [--selftest] [--shot FILE.png] [--wait SECONDS]
#
#   --flavor    auto (default: photo library scanner, READ_MEDIA_IMAGES) or play (Photo Picker only)
#   --release   release build (R8, `android-release` profile: AGP keeps the native symbol table for Play Console and
#               strips the APK's copy; signed only when HZ_UPLOAD_KEYSTORE & co. are set)
#   --abi       ABIs of the Rust library, repeatable (default arm64-v8a; x86_64 for x86 emulators)
#   --bundle    also build the .aab (bundle<Flavor><Type>)
#   --e2e       debug builds for automated runs: hz-mobile's feature `e2e` (hz-core's `e2e-login`: a launch with
#               `--es HZ_E2E_USER … --es HZ_E2E_PASS …` signs that account in without the Custom Tab; the e2e marks'
#               bounds in logcat as `HZMARK` lines). Never with --release
#   --no-run    build only
#   --avd       emulator to start when no device is connected (default hz36), headless
#   --gpu       emulator renderer (default swiftshader_indirect; host, guest, software are the others)
#   --selftest  start with `--ez hz_selftest true` (debug builds) and print the HZSELFTEST lines of logcat
#   --shot      where to save the screenshot (default: build/android-shot.png under the Gradle project)
#   --wait      seconds between start and screenshot (default 8)
#
# Needs: rustup with the Android targets (app/rust-toolchain.toml), cargo-ndk, the Android SDK with NDK
# 29.0.14206865 (ANDROID_HOME, default ~/Library/Android/sdk), JDK 17+ (JAVA_HOME).
# HZ_SERVER: the app's own server, compiled into the Rust side (default: none, the app starts with the choice of a
# server; `make android` passes the one of private/local.mk).
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
workspace="$(cd "$here/.." && pwd)"     # app/ (Cargo workspace)
gradle_dir="$here/android"              # app/mobile/android (Gradle project)
jnilibs="$gradle_dir/app/src/main/jniLibs"
package="ru.siriusfrk.hvatit"
ndk_version="29.0.14206865"
min_sdk=26

flavor=auto
build_type=debug
abis=()
bundle=false
e2e=false
run=true
avd=hz36
gpu=swiftshader_indirect
selftest=false
shot=""
wait_s=8

die() { echo "build-android: $*" >&2; exit 1; }
say() { echo "▸ $*"; }

while [[ $# -gt 0 ]]; do
    case "$1" in
        --flavor) flavor="${2:?}"; shift ;;
        --release) build_type=release ;;
        --abi) abis+=("${2:?}"); shift ;;
        --bundle) bundle=true ;;
        --no-run) run=false ;;
        --avd) avd="${2:?}"; shift ;;
        --gpu) gpu="${2:?}"; shift ;;
        --selftest) selftest=true ;;
        --shot) shot="${2:?}"; shift ;;
        --wait) wait_s="${2:?}"; shift ;;
        --e2e) e2e=true ;;
        -h|--help) sed -n '2,24p' "$0"; exit 0 ;;
        *) die "unknown option $1 (see --help)" ;;
    esac
    shift
done
[[ "$flavor" == auto || "$flavor" == play ]] || die "--flavor must be auto or play"
# The form login takes a password from the launch Intent: it never ships (hz-core refuses it without debug asserts).
[[ "$build_type" == release ]] && $e2e && die "--e2e is for debug builds only"
# macOS ships bash 3.2: with `set -u` an empty array must be expanded as ${a[@]+"${a[@]}"}.
[[ ${#abis[@]} -gt 0 ]] || abis=(arm64-v8a)
for abi in "${abis[@]}"; do
    [[ "$abi" == arm64-v8a || "$abi" == x86_64 ]] || die "unsupported ABI $abi"
done

# ── toolchain ────────────────────────────────────────────────────────────────────────────────────────────────────
export ANDROID_HOME="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-$HOME/Library/Android/sdk}}"
[[ -d "$ANDROID_HOME" ]] || die "Android SDK not found: set ANDROID_HOME"
export ANDROID_NDK_HOME="${ANDROID_NDK_HOME:-$ANDROID_HOME/ndk/$ndk_version}"
[[ -d "$ANDROID_NDK_HOME" ]] || die "NDK $ndk_version not found at $ANDROID_NDK_HOME"
if [[ -z "${JAVA_HOME:-}" && -x /usr/libexec/java_home ]]; then
    JAVA_HOME="$(/usr/libexec/java_home -v 21 2>/dev/null || /usr/libexec/java_home -v 17 2>/dev/null || true)"
    export JAVA_HOME
fi
[[ -n "${JAVA_HOME:-}" ]] || die "JAVA_HOME must point to a JDK 17+"
[[ -d /opt/homebrew/opt/rustup/bin ]] && export PATH="/opt/homebrew/opt/rustup/bin:$PATH"
export PATH="$HOME/.cargo/bin:$ANDROID_HOME/platform-tools:$ANDROID_HOME/emulator:$PATH"
command -v cargo-ndk >/dev/null || die "cargo-ndk is missing: cargo install --locked cargo-ndk@4.1.2"
host_tag="$(uname -s | tr '[:upper:]' '[:lower:]')-x86_64"   # the NDK ships darwin-x86_64 (universal) and linux-x86_64
readelf="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/$host_tag/bin/llvm-readelf"
[[ -x "$readelf" ]] || die "llvm-readelf not found in the NDK ($readelf)"

# ── Rust ─────────────────────────────────────────────────────────────────────────────────────────────────────────
# The profiles of app/.cargo/config.toml: `android-dev` for debug APKs (dev without wgpu's Vulkan debug labels,
# which crash the emulator's driver), `android-release` (release with the symbol table AGP extracts).
cargo_profile=(--profile android-dev)
[[ "$build_type" == release ]] && cargo_profile=(--profile android-release)
targets=()
for abi in "${abis[@]}"; do targets+=(-t "$abi"); done
features=()
$e2e && features=(--features e2e)
# A stale library of an ABI not built this time must not end up in the APK.
rm -rf "$jnilibs"
say "cargo ndk ${abis[*]} ($build_type$($e2e && echo ', e2e'))"
(cd "$workspace" && cargo ndk "${targets[@]}" -P "$min_sdk" -o "$jnilibs" build -p hz-mobile --lib "${cargo_profile[@]}" \
    ${features[@]+"${features[@]}"})
# cargo-ndk copies every cdylib the build produced, gpui-mobile's own included: only ours belongs in the APK.
for so in "$jnilibs"/*/*.so; do
    [[ "$(basename "$so")" == libhvatit_mobile.so ]] || rm -f "$so"
done

# 16 KB pages: every LOAD segment of every .so aligned to ≥ 0x4000 (Google Play, Android 15+ devices).
for so in "$jnilibs"/*/*.so; do
    aligns="$("$readelf" -lW "$so" | awk '$1 == "LOAD" { print $NF }')"
    [[ -n "$aligns" ]] || die "$so: no LOAD segments?"
    for a in $aligns; do
        (( a >= 16384 )) || die "$so has a LOAD segment aligned to $a (< 16 KB)"
    done
    say "$(basename "$(dirname "$so")")/$(basename "$so"): $(du -h "$so" | cut -f1), LOAD align $(sort -u <<< "$aligns" | tr '\n' ' ')"
done

# ── Gradle ───────────────────────────────────────────────────────────────────────────────────────────────────────
[[ -f "$gradle_dir/local.properties" ]] || echo "sdk.dir=$ANDROID_HOME" > "$gradle_dir/local.properties"
cap() { echo "$(tr '[:lower:]' '[:upper:]' <<< "${1:0:1}")${1:1}"; }
variant="$(cap "$flavor")$(cap "$build_type")"
tasks=(":app:assemble$variant")
$bundle && tasks+=(":app:bundle$variant")
say "gradle ${tasks[*]}"
abi_list="$(IFS=,; echo "${abis[*]}")"
(cd "$gradle_dir" && ./gradlew --console=plain "-Phz.abis=$abi_list" "${tasks[@]}")

apk_dir="$gradle_dir/app/build/outputs/apk/$flavor/$build_type"
apks=("$apk_dir"/*.apk)
apk="${apks[0]}"
[[ -f "$apk" ]] || die "no APK in $apk_dir"
say "APK: $apk ($(du -h "$apk" | cut -f1))"
if $bundle; then
    aabs=("$gradle_dir/app/build/outputs/bundle/$flavor$(cap "$build_type")"/*.aab)
    say "AAB: ${aabs[0]}"
fi
$run || exit 0
[[ "$apk" != *-unsigned.apk ]] || die "the release APK is unsigned: set HZ_UPLOAD_KEYSTORE, HZ_UPLOAD_KEYSTORE_PASSWORD, HZ_UPLOAD_KEY_ALIAS, HZ_UPLOAD_KEY_PASSWORD to install it"

# ── device ───────────────────────────────────────────────────────────────────────────────────────────────────────
device_ready() { adb get-state >/dev/null 2>&1; }
if ! device_ready; then
    log="$gradle_dir/build/emulator-$avd.log"
    mkdir -p "$(dirname "$log")"
    say "starting emulator $avd (headless, -gpu $gpu), log $log"
    nohup emulator -avd "$avd" -no-window -no-audio -no-boot-anim -no-snapshot-save -gpu "$gpu" >"$log" 2>&1 &
    adb wait-for-device
fi
for _ in $(seq 1 180); do
    [[ "$(adb shell getprop sys.boot_completed 2>/dev/null | tr -d '\r')" == 1 ]] && break
    sleep 2
done
[[ "$(adb shell getprop sys.boot_completed 2>/dev/null | tr -d '\r')" == 1 ]] || die "the device did not finish booting"

say "install"
adb install -r "$apk" >/dev/null
adb logcat -c || true
start=(adb shell am start -W -n "$package/.MainActivity")
$selftest && start+=(--ez hz_selftest true)
say "start ${start[*]:3}"
"${start[@]}" >/dev/null

sleep "$wait_s"
shot="${shot:-$gradle_dir/build/android-shot.png}"
mkdir -p "$(dirname "$shot")"
adb exec-out screencap -p > "$shot"
say "screenshot: $shot"
if $selftest; then
    say "self-test (logcat)"
    for _ in $(seq 1 30); do
        adb logcat -d -s hvatit:I | grep -q 'HZSELFTEST {"summary"' && break
        sleep 2
    done
    adb logcat -d -s hvatit:I | grep HZSELFTEST || die "no HZSELFTEST lines in logcat"
fi
