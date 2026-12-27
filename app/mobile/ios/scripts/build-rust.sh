#!/bin/bash
# Xcode pre-build phase: builds hz-mobile's staticlib for the SDK Xcode is building (simulator or device) into
# $HZ_RUST_LIB, which OTHER_LDFLAGS force-loads. Settings come from project.yml (HZ_APP_DIR, HZ_CARGO_TARGET_DIR,
# HZ_RUST_PROFILE, HZ_RUST_LIB); HZ_SKIP_CARGO=1 links a library built beforehand (build-ios.sh does that).
set -euo pipefail

if [ "${HZ_SKIP_CARGO:-0}" = "1" ]; then
  if [ ! -f "${HZ_RUST_LIB}" ]; then
    echo "error: HZ_SKIP_CARGO=1 but ${HZ_RUST_LIB} does not exist" >&2
    exit 1
  fi
  echo "Rust staticlib built beforehand: ${HZ_RUST_LIB}"
  exit 0
fi

case "${PLATFORM_NAME}" in
  iphonesimulator) triple=aarch64-apple-ios-sim ;;
  iphoneos) triple=aarch64-apple-ios ;;
  *) echo "error: unsupported platform ${PLATFORM_NAME}" >&2; exit 1 ;;
esac
profile=()
[ "${HZ_RUST_PROFILE}" = "release" ] && profile=(--release)

# Xcode exports SDKROOT, ARCHS, PLATFORM_* … for the iOS SDK. cargo also compiles build scripts and proc macros
# for the Mac, and those break when they see the iOS SDK: run cargo in a clean environment.
path="${HOME}/.cargo/bin:/opt/homebrew/opt/rustup/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin"
cd "${HZ_APP_DIR}"
echo "cargo rustc -p hz-mobile --lib --crate-type staticlib --target ${triple} ${profile[*]+"${profile[*]}"} (target dir ${HZ_CARGO_TARGET_DIR})"
# The workspace builds hz-mobile as staticlib + cdylib (Android); the cdylib cannot link without the Swift side,
# so iOS asks for the staticlib alone.
env -i HOME="${HOME}" USER="${USER:-}" TMPDIR="${TMPDIR:-/tmp}" PATH="${path}" LANG=en_US.UTF-8 \
  DEVELOPER_DIR="${DEVELOPER_DIR}" IPHONEOS_DEPLOYMENT_TARGET="${IPHONEOS_DEPLOYMENT_TARGET}" \
  CARGO_TARGET_DIR="${HZ_CARGO_TARGET_DIR}" ${RUSTUP_HOME:+RUSTUP_HOME="${RUSTUP_HOME}"} ${CARGO_HOME:+CARGO_HOME="${CARGO_HOME}"} \
  ${HZ_SERVER:+HZ_SERVER="${HZ_SERVER}"} \
  cargo rustc -p hz-mobile --lib --crate-type staticlib --target "${triple}" ${profile[@]+"${profile[@]}"}
