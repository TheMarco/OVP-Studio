#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../../.."
app="${OVP_TEST_APP:-$PWD/apps/macos/dist/OVP Studio.app}"
lib="${OVP_TEST_LIB:-$app/Contents/Frameworks}"
relay="$app/Contents/MacOS/ovp-mcp"
if [[ -n "${OVP_TEST_LIB:-}" ]]; then relay="$lib/ovp-mcp"; fi
dir="$(mktemp -d /private/tmp/ovp-events.XXXXXXXX)"
trap 'rm -rf "$dir"' EXIT
mkdir "$dir/MacOS" "$dir/home" "$dir/tmp"
ln -s "$lib" "$dir/Frameworks"
cp "$relay" "$dir/MacOS/ovp-mcp"
swiftc -I apps/macos/Sources/COvpEngine -L "$lib" -Xlinker -rpath -Xlinker "$lib" \
    apps/macos/scripts/verify_live_events.swift -o "$dir/MacOS/OVPStudio"
TMPDIR="$dir/tmp" "$dir/MacOS/OVPStudio"
