#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../../.."
base=apps/macos/Sources/OVPStudio
lib="${OVP_TEST_APP:-$PWD/apps/macos/dist/OVP Studio.app}/Contents/Frameworks"
lib="${OVP_TEST_LIB:-$lib}"
dir="$(mktemp -d)"
trap 'rm -rf "$dir"' EXIT
driver=apps/macos/scripts/verify_ui_scale.swift
if [[ "${1:-}" == "--ask-studio" ]]; then driver=apps/macos/scripts/verify_ask_studio.swift; fi
swiftc -O -whole-module-optimization -swift-version 5 -I apps/macos/Sources/COvpEngine -L "$lib" \
    -Xlinker -rpath -Xlinker "$lib" "$base"/Models/*.swift "$base"/Engine/*.swift \
    "$base"/Views/{AskStudioModel,AskStudioView,GuidedHelp,CollaborationBar,MediaPoolDrop,MultitrackTimelineView,SidebarPanelsView,ProjectSettingsView,AngleGrid,BezierEditor,BusMixer,CaptionsPanel,ConfirmEdit,CreativeTools,FinishingTools,GroupPanel,LookPanel,PreviewRangePanel,ProxyBatchPanel,SourcePanel,SourceTranscript,VoiceoverPanel}.swift "$driver" -o "$dir/check"
if [[ "${1:-}" == "--agent-import" || "${1:-}" == "--branch-import" || "${1:-}" == "--collaboration" || "${1:-}" == "--ask-studio" ]]; then
    mkdir "$dir/home" "$dir/tmp"
    HOME="$dir/home" CFFIXED_USER_HOME="$dir/home" TMPDIR="$dir/tmp" "$dir/check" "$1"
    exit 0
fi
"$dir/check" > "$dir/report.json"
cp "$dir/report.json" reports/ui-scale.json
cat reports/ui-scale.json
