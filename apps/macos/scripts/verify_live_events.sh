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
if [[ "${1:-}" == --agent-trial && -n "${OVP_TEST_CHROME:-}" ]]; then
    command -v node >/dev/null
    [[ -x "$OVP_TEST_CHROME" ]] || { echo 'Set OVP_TEST_CHROME to a Chromium executable.' >&2; exit 1; }
    mkdir "$dir/browser"
    apps/desktop/node_modules/.bin/esbuild apps/desktop/tests/agent_timeline.jsx \
        --bundle --jsx=automatic --outfile="$dir/browser/timeline.js" >&2
    cat > "$dir/browser/index.html" <<'HTML'
<!doctype html><meta charset="utf-8"><title>Studio timeline trial</title>
<link rel="stylesheet" href="timeline.css">
<style>main { width:1200px; height:370px; display:flex } .timeline-region { width:100%; height:100% }</style>
<main></main><script src="timeline.js"></script>
HTML
fi
ln -s "$lib" "$dir/Frameworks"
cp "$relay" "$dir/MacOS/ovp-mcp"
cp apps/macos/scripts/verify_live_events.swift "$dir/main.swift"
swiftc -I apps/macos/Sources/COvpEngine -L "$lib" -Xlinker -rpath -Xlinker "$lib" \
    "$dir/main.swift" apps/macos/scripts/verify_agent_trial.swift -o "$dir/MacOS/OVPStudio"
TMPDIR="$dir/tmp" "$dir/MacOS/OVPStudio" "$@"
