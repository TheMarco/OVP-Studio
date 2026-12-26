#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../../.."
base=apps/macos/Sources/OVPStudio
lib="${OVP_TEST_APP:-$PWD/apps/macos/dist/OVP Studio.app}/Contents/Frameworks"
lib="${OVP_TEST_LIB:-$lib}"
dir="$(mktemp -d)"
trap 'rm -rf "$dir"' EXIT
swiftc -O -whole-module-optimization -swift-version 5 -I apps/macos/Sources/COvpEngine -L "$lib" \
    -Xlinker -rpath -Xlinker "$lib" "$base"/Models/*.swift "$base"/Engine/*.swift \
    "$base"/Views/{MultitrackTimelineView,SidebarPanelsView}.swift apps/macos/scripts/verify_ui_scale.swift -o "$dir/check"
"$dir/check" > "$dir/report.json"
cp "$dir/report.json" reports/ui-scale.json
cat reports/ui-scale.json
