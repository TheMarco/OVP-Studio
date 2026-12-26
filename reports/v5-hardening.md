# OVP Studio V5 review follow-up

The review baseline is local commit `d288894`. Use `git diff d288894 HEAD` for the implementation changes. Studio creates one native project format. The unreleased earlier draft has no user migration requirement. Existing reference fixtures and developer compatibility checks remain available.

## What changed

| Area | Result | Evidence |
|---|---|---|
| Storage | A save stages chunks, checks the working snapshot, publishes the index and then reclaims obsolete chunks. Readers and writers coordinate with a lock. Failed publication retains the previous chunks. Unrelated files survive cleanup. | [Segment tests](../crates/ovp-format/src/segments.rs) and [editor save path](../crates/ovp-store/src/lib.rs) |
| Timing | Direction changes mirror the active rate curve, including hold jumps and keys outside a trim. The regression compares every displayed sample and nearby handles through two reversals. | [V5 reducer tests](../crates/ovp-domain/tests/v5.rs) |
| Interchange | FCPXML emits linear time points and reports retiming. EDL identifies the ascending source span for reverse or the single held frame for freeze, with a manual conform warning. OTIO carries the envelope identity, version and weights in OVP metadata and reports the compatibility limit. | [FCPXML](../crates/ovp-io/src/fcpxml.rs), [EDL](../crates/ovp-io/src/edl.rs) and [OTIO](../crates/ovp-io/src/otio.rs) |
| Editing | Removing a routed track keeps other routes and buses. Merge reports a conflict when either branch locks a track edited by the other. Invalid audio playback includes the operation index and speed path. | [Reducer](../crates/ovp-domain/src/reducer.rs) and [merge tests](../crates/ovp-domain/src/semantic.rs) |
| Sharing | Restore rejects invalid branch status before opening a journal. A complete collected directory inherits normal creation permissions under the caller’s umask. | [Collection and restore tests](../crates/ovp-session/src/package.rs) |
| SDK | `validate --package` checks the snapshot, full segment reconstruction, current media, VFR timing, LUTs and optional records. History restore checks every historical revision. Invalid transactions identify the constraint and pointer. Existing output paths are nonretryable. Index statistics use camel case and diff has help text. | [SDK guide](../OVP-Developer-Kit-v5/README.md) and [package checks](v5.json) |
| Specification | Published the exact time-map descriptor, inspector entry, [example](../OVP-Developer-Kit-v5/examples/timewarp.json) and three self-contained schemas. The spec defines transaction version selection, disabled effects, audio limits, non-monotonic envelopes, cleanup and history replay. | [Specification](../OVP-Developer-Kit-v5/OVP-Architecture-v5.md) and [schema library](../OVP-Developer-Kit-v5/schemas/) |
| Editors | The Mac timeline now owns the six-pixel snap calculation previously supplied by the caller. Tests distinguish six from seven pixels. VoiceOver labels and values cover transport, monitor, timeline, grading and toolbar controls. Both export menus offer SDR and ProRes. Experimental HDR remains in CLI checks. | [Mac views](../apps/macos/Sources/OVPStudio/Views/) and [timeline test](../apps/macos/scripts/verify_timeline_scale.swift) |
| Website | Clarified the workspace folder, repeated runs, package validation, speed limits, independently versioned contracts and export limitations. Published builds use absolute HTTPS social image URLs. Local builds omit that tag without a public base URL. | [Website build](../website/build.py) and [format guide](../website/templates/format.html) |

## Verification

- Targeted Rust checks passed for segment publication and recovery, the editor’s external-change guard, package restore, V5 editing, semantic merge, and 19 interchange tests. The comparison harness matched all 149 reference submissions.
- The extracted SDK built offline with cached dependencies. All 85 checksum entries verified. Its three source crates matched the workspace, all eight SDK tests passed and the CLI examples and North Atlantic tutorial ran from the extracted workspace.
- The [Mac package checks](v5.json) include a native collection with nonempty history, rejection of damaged media and a damaged chunk, a mid-ramp XML time point, reversed and frozen EDL ranges, and the nested transaction diagnostic. The [interchange check](interchange.json) compares decoded frames after offline import and explicit relink.
- The [offline workflow](v0.1-acceptance.json) uses `ovp mcp serve`. The [engine](large-edit-v5.json) and [offscreen AppKit](ui-scale.json) measurements cover 10,000 clips. The Swift app, TypeScript build and Tauri release check succeeded.
- Both local and publication-mode site builds passed the four-page link and asset check. Browser checks covered widths of 320, 390, 768, 1,024 and 1,440 pixels.

## Independent review

Compare the [time-map element](https://developer.apple.com/documentation/professional-video-applications/timemap) and [timing attributes](https://developer.apple.com/documentation/professional-video-applications/timing-attributes) with the sample export. The XML and decoded-frame checks here use the OVP tools. A receiving-editor check in Final Cut Pro and an interactive VoiceOver pass remain useful. The [verification report](v0.1-acceptance.md#remaining-release-gates) separates the remaining distribution, platform and device checks from the review fixes.
