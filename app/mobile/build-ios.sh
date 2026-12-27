#!/bin/bash
# Builds the iOS app «Хватит жрать»; for the simulator also boots one, installs, launches and screenshots.
#
#   app/mobile/build-ios.sh [sim|device] [debug|release] [--e2e] [-- app arguments…]
#
#   app/mobile/build-ios.sh sim                        # debug build, iOS 27.3 simulator, launch, screenshot
#   app/mobile/build-ios.sh sim -- -hz-selftest        # with the bridge selftest (HZSELFTEST lines, see README)
#   app/mobile/build-ios.sh sim release -- -hz-selftest
#   HZ_NO_LAUNCH=1 app/mobile/build-ios.sh sim --e2e   # the e2e build and the UI driver (README "End-to-end")
#   DEVELOPMENT_TEAM=XXXXXXXXXX app/mobile/build-ios.sh device release
#
# --e2e (simulator, debug only): hz-mobile's `e2e` feature (the test account's login without a browser when the
# launch environment has HZ_E2E_USER / HZ_E2E_PASS, the e2e marks on request) and Swift's HZ_E2E condition
# (Bridge/E2E.swift), built for testing, so the UI driver (UITests/E2EDriverUITests.swift) is built with it.
#
# Environment:
#   CARGO_TARGET_DIR   cargo's target directory (default app/target)
#   DEVELOPMENT_TEAM   Apple team id, required for device builds (signing, provisioning)
#   HZ_SIM_NAME        simulator to use or create (default "Hvatit iPhone")
#   HZ_SIM_DEVICE      device type of a new simulator (default com.apple.CoreSimulator.SimDeviceType.iPhone-18-Pro)
#   HZ_SIM_RUNTIME     runtime of a new simulator (default com.apple.CoreSimulator.SimRuntime.iOS-27-3)
#   HZ_SCREENSHOT      PNG written after the launch (default app/mobile/ios/build/screenshot.png)
#   HZ_LAUNCH_WAIT     seconds between the launch and the screenshot (default 8)
#   HZ_NO_LAUNCH=1     build and install only
#   HZ_CONSOLE=1       launch attached to the app's stdout/stderr (--console-pty, Ctrl-C ends it), no screenshot
#   HZ_SERVER          the app's own server, compiled into the Rust side (default: none, the app starts with the
#                      choice of a server; `make ios-sim` passes the one of private/local.mk)
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
app_dir="$(cd "${here}/.." && pwd)"
ios_dir="${here}/ios"
bundle_id="ru.siriusfrk.hvatit"

die() { echo "build-ios: $*" >&2; exit 1; }
step() { printf '\n== %s\n' "$*"; }

# Both positional arguments are optional; `--` ends them (`sim -- -hz-selftest` is a debug build); `--e2e` may
# stand anywhere before it.
e2e=0
positional=()
while [ $# -gt 0 ] && [ "$1" != "--" ]; do
  case "$1" in
    --e2e) e2e=1 ;;
    *) positional+=("$1") ;;
  esac
  shift
done
dest=sim
config=debug
if [ "${#positional[@]}" -gt 0 ]; then dest="${positional[0]}"; fi
if [ "${#positional[@]}" -gt 1 ]; then config="${positional[1]}"; fi
if [ "${#positional[@]}" -gt 2 ]; then
  die "unexpected argument '${positional[2]}' (app arguments go after --)"
fi
if [ $# -gt 0 ]; then shift; fi
launch_args=("$@")

case "${dest}" in
  sim) triple=aarch64-apple-ios-sim ;;
  device) triple=aarch64-apple-ios ;;
  *) die "first argument: sim or device (got '${dest}')" ;;
esac
case "${config}" in
  debug) xc_config=Debug; profile=debug; cargo_profile=() ;;
  release) xc_config=Release; profile=release; cargo_profile=(--release) ;;
  *) die "second argument: debug or release (got '${config}')" ;;
esac
if [ "${e2e}" = "1" ] && { [ "${dest}" != "sim" ] || [ "${config}" != "debug" ]; }; then
  die "--e2e is for debug builds in the simulator (it signs a test account in from the launch environment)"
fi
cargo_features=()
xc_action=build
xc_conditions=()
if [ "${e2e}" = "1" ]; then
  cargo_features=(--features e2e)
  xc_action=build-for-testing
  xc_conditions=('SWIFT_ACTIVE_COMPILATION_CONDITIONS=$(inherited) HZ_E2E')
fi
if [ "${dest}" = "device" ] && [ -z "${DEVELOPMENT_TEAM:-}" ]; then
  die "device builds are signed with your Apple team: DEVELOPMENT_TEAM=<10-character team id> $0 device ${config}
(the id is in Xcode → Settings → Accounts or developer.apple.com → Membership; simulator builds need none)"
fi

export PATH="${HOME}/.cargo/bin:/opt/homebrew/opt/rustup/bin:/opt/homebrew/bin:${PATH}"
for tool in cargo rustup xcodebuild xcrun python3; do
  command -v "${tool}" >/dev/null || die "${tool} not found"
done
command -v xcodegen >/dev/null || die "xcodegen not found: brew install xcodegen"

target_dir="${CARGO_TARGET_DIR:-${app_dir}/target}"
mkdir -p "${target_dir}"
target_dir="$(cd "${target_dir}" && pwd)"
lib="${target_dir}/${triple}/${profile}/libhvatit_mobile.a"

step "Rust: hz-mobile staticlib for ${triple} (${profile}${cargo_features[*]+" ${cargo_features[*]}"})"
cd "${app_dir}"
rustup target add "${triple}" >/dev/null
# hz-mobile's [lib] also lists cdylib (Android), which cannot link without the Swift side: iOS asks for the
# staticlib alone.
IPHONEOS_DEPLOYMENT_TARGET=17.0 CARGO_TARGET_DIR="${target_dir}" \
  cargo rustc -p hz-mobile --lib --crate-type staticlib --target "${triple}" ${cargo_profile[@]+"${cargo_profile[@]}"} \
  ${cargo_features[@]+"${cargo_features[@]}"}
[ -f "${lib}" ] || die "cargo did not produce ${lib}"
echo "   $(du -h "${lib}" | cut -f1)  ${lib}"

step "XcodeGen"
xcodegen generate --spec "${ios_dir}/project.yml" --quiet

derived="${ios_dir}/build/DerivedData"
log_dir="${ios_dir}/build"
mkdir -p "${log_dir}"
# The library is built: Xcode's pre-build phase only checks it (HZ_SKIP_CARGO).
settings=(HZ_SKIP_CARGO=1 "HZ_CARGO_TARGET_DIR=${target_dir}")

xcodebuild_logged() {
  local log="$1"; shift
  if ! xcodebuild "$@" >"${log}" 2>&1; then
    grep -E "error:|BUILD FAILED" "${log}" | grep -v "^ *export " | sort -u | head -40 >&2
    die "xcodebuild failed, full log: ${log}"
  fi
  grep -E "^/.*: warning:" "${log}" | sort -u | head -20 || true
  echo "   log: ${log}"
}

if [ "${dest}" = "device" ]; then
  step "xcodebuild ${xc_config} for devices (team ${DEVELOPMENT_TEAM})"
  xcodebuild_logged "${log_dir}/xcodebuild-device.log" \
    -project "${ios_dir}/Hvatit.xcodeproj" -scheme Hvatit -configuration "${xc_config}" \
    -sdk iphoneos -destination 'generic/platform=iOS' -derivedDataPath "${derived}" \
    -allowProvisioningUpdates DEVELOPMENT_TEAM="${DEVELOPMENT_TEAM}" "${settings[@]}" build
  echo "app: ${derived}/Build/Products/${xc_config}-iphoneos/Hvatit.app"
  exit 0
fi

step "Simulator"
sim_name="${HZ_SIM_NAME:-Hvatit iPhone}"
sim_runtime="${HZ_SIM_RUNTIME:-com.apple.CoreSimulator.SimRuntime.iOS-27-3}"
sim_device="${HZ_SIM_DEVICE:-com.apple.CoreSimulator.SimDeviceType.iPhone-18-Pro}"
xcrun simctl list runtimes -j | python3 -I -c '
import json, sys
ids = [r["identifier"] for r in json.load(sys.stdin)["runtimes"] if r.get("isAvailable")]
sys.exit(0 if sys.argv[1] in ids else 1)' "${sim_runtime}" \
  || die "simulator runtime ${sim_runtime} is not installed (Xcode → Settings → Components)"
sim_query() {
  xcrun simctl list devices -j | python3 -I -c '
import json, sys
what, runtime, name, udid = sys.argv[1:5]
for rt, devices in json.load(sys.stdin)["devices"].items():
    for d in devices:
        if what == "udid" and rt == runtime and d["name"] == name and d.get("isAvailable"):
            print(d["udid"]); sys.exit()
        if what == "state" and d["udid"] == udid:
            print(d["state"]); sys.exit()' "$@"
}
udid="$(sim_query udid "${sim_runtime}" "${sim_name}" -)"
if [ -z "${udid}" ]; then
  udid="$(xcrun simctl create "${sim_name}" "${sim_device}" "${sim_runtime}")"
  echo "   created «${sim_name}» ${udid}"
  echo "   (a new simulator's healthd and usernotificationsd answer only about 2 minutes after its first boot:"
  echo "    the selftest waits up to 3 minutes for health.status and notify.status)"
fi
if [ "$(sim_query state - - "${udid}")" != "Booted" ]; then
  xcrun simctl boot "${udid}"
fi
xcrun simctl bootstatus "${udid}" -b >/dev/null
echo "   «${sim_name}» ${udid} booted"

step "xcodebuild ${xc_action} ${xc_config} for the simulator (ad-hoc signing, so the HealthKit entitlement applies)"
xcodebuild_logged "${log_dir}/xcodebuild-sim.log" \
  -project "${ios_dir}/Hvatit.xcodeproj" -scheme Hvatit -configuration "${xc_config}" \
  -sdk iphonesimulator -destination "id=${udid}" -derivedDataPath "${derived}" \
  CODE_SIGN_IDENTITY=- "${settings[@]}" ${xc_conditions[@]+"${xc_conditions[@]}"} "${xc_action}"
app="${derived}/Build/Products/${xc_config}-iphonesimulator/Hvatit.app"
[ -d "${app}" ] || die "no app at ${app}"

step "Install"
xcrun simctl install "${udid}" "${app}"
echo "   ${bundle_id} on ${udid}"
if [ "${e2e}" = "1" ]; then
  echo "   e2e: the UI driver is built (HvatitUITests/E2EDriverUITests/testDrive); README \"End-to-end\" runs it"
fi
[ "${HZ_NO_LAUNCH:-0}" = "1" ] && exit 0

step "Launch ${launch_args[*]+"${launch_args[*]}"}"
if [ "${HZ_CONSOLE:-0}" = "1" ]; then
  exec xcrun simctl launch --console-pty --terminate-running-process "${udid}" "${bundle_id}" \
    ${launch_args[@]+"${launch_args[@]}"}
fi
xcrun simctl launch --terminate-running-process "${udid}" "${bundle_id}" ${launch_args[@]+"${launch_args[@]}"}
sleep "${HZ_LAUNCH_WAIT:-8}"
shot="${HZ_SCREENSHOT:-${log_dir}/screenshot.png}"
mkdir -p "$(dirname "${shot}")"
xcrun simctl io "${udid}" screenshot "${shot}" >/dev/null
echo "   screenshot: ${shot}"
echo "   logs: xcrun simctl spawn ${udid} log stream --predicate 'subsystem == \"${bundle_id}\"'"
