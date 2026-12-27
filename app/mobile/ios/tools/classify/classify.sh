#!/bin/bash
# Classifies photos with the app's own rules and input decode (Bridge/PhotoClassifier.swift: `input(from:)`, then
# `classify`) on this Mac's Vision, built as a Mac Catalyst command-line tool: the iOS Simulator's Vision returns
# the labels of a black frame for every image.
#
#   app/mobile/ios/tools/classify/classify.sh photo1.jpg photo2.heic …
#   HZ_CLASSIFY_EDGE=160 app/mobile/ios/tools/classify/classify.sh …   # what a 160 px input would give
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
bridge="${here}/../../Bridge"
out="${TMPDIR:-/tmp}/hvatit-classify"
sdk="$(xcrun --sdk macosx --show-sdk-path)"
[ $# -gt 0 ] || { echo "usage: $0 image…" >&2; exit 2; }
if [ ! -x "${out}" ] || [ "${bridge}/PhotoClassifier.swift" -nt "${out}" ] || [ "${here}/main.swift" -nt "${out}" ] \
   || [ "${here}/stubs.swift" -nt "${out}" ]; then
  xcrun --sdk macosx swiftc -target "$(uname -m)-apple-ios17.0-macabi" -sdk "${sdk}" \
    -Fsystem "${sdk}/System/iOSSupport/System/Library/Frameworks" -L "${sdk}/System/iOSSupport/usr/lib" \
    -I "${sdk}/System/iOSSupport/usr/include" -O -o "${out}" \
    "${bridge}/PhotoClassifier.swift" "${here}/stubs.swift" "${here}/main.swift"
fi
exec "${out}" "$@"
