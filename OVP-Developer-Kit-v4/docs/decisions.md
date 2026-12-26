# OVP 4 · A shared edit model for people and agents

**Architecture, product specification and engineering handoff for Marco van Hylckama Vlieg**  
24 December 2026 · Revision 4 · Wire contract `4.0.0-draft.1` · macOS arm64 first

OVP means Open Video Project here. The name is provisional. This revision supersedes V3 (`3.0.0-draft.1`) as the implementation baseline for P0–P1 Rust development. It closes the concrete schema, editorial, storage, and color gaps identified in V3 while preserving V3's strict evidence discipline: native timeline performance, live LLM quality, and release licensing still require target-hardware measurement.

## What changed from V3 to V4

1. **Per-stream duration and start offset (`project.schema.json`, `reference.py`, `migrate.py`).** Moved `duration` off `asset` onto each non-still `stream` (`video`, `audio`), added optional `startOffset` (rational container delay) and audio `sampleCount` consistency checks, and shipped a lossless `migrate_v3_to_v4()` helper. Real multi-stream `.mov`/`.mp4` containers no longer force truncating streams or risking render overrun.
2. **Signed `delta` on `clip.trim` (`transaction.schema.json`, `reference.py`).** `clip.trim` now accepts either nonnegative absolute `to` OR signed `delta`, fixing V3's inability to ripple-extend a clip's head when `start == 0` (including the kit's own `opening` fixture).
3. **Unified 22-tool MCP catalog with 100% discovery/validation alignment (`catalog.py`, `mcp-tools.json`, `expanded-tools.json`).** Fixed V3's `timeline_query` schema conflict (`startFrame`/`endFrame` vs nested `frames`), added full Draft 2020-12 `outputSchema`s for all 22 tools (including new `branch_create` and `branch_compare`), kept compact discovery under 12 KB (`11,666` bytes), and added a conformance test locking discovery and validation together.
4. **Expanded host intent compiler (`intent.schema.json`, `workflow.py`).** Grew `edit_compile` from 1 intent (`trim.linked`) to 5 validated editorial intents: `trim.linked` (absolute or signed delta, place or ripple), `move.linked`, `split.linked`, `remove.linked` (right-to-left ripple safe), and `roll.cut` (transition and linked-audio aware).
5. **Branch-ready, scoped, semantically safe local store (`journal.sql`, `workflow.py`).** Upgraded SQLite to track `branches` and `commits(branch_id, parent_rev, ops)`, scoped `proposals` by `(project_id, branch_id, id)`, isolated `notes` by namespace (`system.review` vs `actor.*`), added early `ID_REUSE` detection during `review()`, made `run_revert` idempotent, implemented smart order-array inversion (preserving later human-added effects/tracks in `effectOrder`/`trackOrder`), and added semantic read-set guards blocking head-trim/speed reverts underneath later clip-local keyframes or transitions.
6. **Built-in `core.crop` and explicit SDR transfer registry (`contracts.py`, `golden/check_dissolve.py`).** Added `core.crop` with exact piecewise-curve overlap validation (`left+right < 1`, `top+bottom < 1`), allowed `color.view` to distinguish `rec709-bt1886` vs `srgb`, and added exact SDR transfer vectors (`srgb/rgb/full`, `bt709/rgb/full`, `bt709/yuv/limited` + NCLC tags) to prevent macOS QuickTime gamma drift.
7. **Sharper P0 architecture (`ADR-002`, `VIEW-001`, clean Chapters 1–14).** Rejected `libopenshot` (Qt + floating-point fps), promoted VideoToolbox + native Metal/wgpu linear RGBA16F compositor to the primary `ENG-001` candidate (MLT 7.42 optional comparator only), added `CAMetalLayer`-underlay-behind-transparent-`WKWebView` evaluation to `VIEW-001`, and renumbered the full spec sequentially into Chapters 1–14.

## The first film

An editor stages a shorter opening, hears the last line and restores a pause. A grade arrives from the agent that saw the shorter cut. Both the pause and the carefully placed exposure keys matter. The tool should say “Your shot is 24 frames longer. The exposure animation is unchanged. Check the last 24 frames.” It should show the updated ending and let the editor approve or reject the grade independently.

Run `tools/rehearsal.py` with Python. The first proposal survives closing and reopening SQLite. The reviewer accepts the 96-frame cut. A second proposal grades it. A human extends it to 120. The host regenerates the second review at the new head and accepts only that fresh review. Reverting the grading run leaves the 120-frame cut intact. `evidence/rehearsal.json` captures the original and updated review digests, changed paths and final shot.

## Reading guide

| Chapters | File | Use it for |
|---|---|---|
| Executive & ADRs | `docs/decisions.md` | Changelog, architectural decisions, glossary and non-goals |
| Chapters 1–2 | `docs/product.md` | Product outcomes, desktop workspace, interaction and human review |
| Chapters 3–5 | `docs/normative.md` | Document model, per-stream timing, SDR color registry, 34 ops, conflicts and migration |
| Chapter 6 | `docs/agents.md` | Unified 22-tool MCP discovery/validation, 5 intents, branches, SQLite journal and CLI |
| Chapters 7–10 | `docs/runtime.md` | Rust workspace, Tauri underlay/native viewer, Metal/VideoToolbox, AI jobs, plugins, licenses |
| Chapters 11–12 | `docs/research.md` | NeuralChroma and Audacity Studio source reviews, engine evidence, dissolve and SDR probes |
| Chapters 13–14 | `docs/backlog.md` | Verification matrix, v0.1 cut line, P0–P5 roadmap, open questions and reference register |
| Appendices A–M | `OVP-Architecture-v4.md` | Complete machine-readable schemas and fixture embedded in the single-file edition |

## Architectural Decisions (ADRs)

| ID | Status | Decision |
|---|---|---|
| ADR-001 | Accepted for draft | One portable snapshot with keyed entities and per-stream media timing (`duration`, `startOffset`). Every mutation passes through a typed transaction. Preserve complete curves with signed clip-local coordinates. |
| ADR-002 | Proposed · Awaiting M3 Max | **Primary candidate:** FFmpeg (`libavformat`/`libavcodec` + VideoToolbox) decode → native Metal (with `wgpu` portability evaluation) linear RGBA16F compositor → VideoToolbox/FFmpeg encode + single Rust audio mixer. **`libopenshot` rejected** (mandatory Qt, double-precision fps, `QImage` CPU path). Pinned MLT 7.42 (`placebo`) remains an optional comparator only; MLT 7.30's default dissolve failed all 18,432 pixels. Record final choice only after M3 Max benchmark. |
| ADR-003 | Accepted for draft | Agent work starts on private proposal branches (`proposal_stage` or `branch_create`). Main is protected behind human review bound to exact `reviewDigest` and `expectedRevision`. The host compiles high-level intents (`edit_compile`) and enforces semantic read-set safety on rebase and revert. |
| ADR-004 | Accepted for draft | Keep live branch-ready SQLite history in local app data. Export portable snapshots and approved sidecars (`timing/`, `color/`). Never sync a live SQLite journal across cloud folders. |
| ADR-005 | Accepted for draft | Pin VFR presentation indices, per-stream offsets, `blendSpace`, and exact SDR transfer math (`srgb/rgb/full`, `bt709/rgb/full`, `bt709/yuv/limited`) with explicit NCLC tags. Record provenance separately from fast candidate fingerprinting. |
| ADR-006 | Proposed | GPL-3.0-or-later desktop application targeting direct signed and notarized distribution (not Mac App Store, which is incompatible with GPLv3), with independently authored Apache-2.0 wire contracts and SDK schemas where rights permit. Verify every shipping build profile. |

## Non-goals through v0.1

No simultaneous distributed writers, arbitrary JSON Patch authority, unattended paid generation, HDR mastering, binary plugin compatibility, full FCPXML/AAF fidelity, Mac App Store distribution, or automatic cross-editor visual parity. No promise of real-time 4K before M3 Max measurement. Keep unsupported project data readable and preserve originals.

## Glossary

- **Snapshot** is a self-contained description of the edit (`project.json`). Referenced media, fonts, timing maps and color resources travel separately.
- **Projection** is a bounded read at a revision (with explicit `units` metadata). Never save it over a whole project.
- **Intent** describes an editorial gesture (e.g., `trim.linked`, `roll.cut`). The host compiles it into explicit, reviewable typed operations.
- **Branch** is a named commit lineage rooted at a snapshot revision. `main` is protected; private branches let an agent iterate across multiple transactions before staging review.
- **Run** groups related work by an authenticated actor. A **proposal** is one immutable candidate from a run. A **review** evaluates that candidate against a target head and binds an exact `reviewDigest`.
- **Revision** is a global monotonic integer identifying an accepted state in a local lineage. A **digest** identifies canonical RFC 8785 (JCS) content. A **transaction ID** makes retries idempotent within `(actor, branch, tx)`.
- **Handle** means spare source frames/samples beyond a cut in editorial prose, or an opaque resource reference in an API. Wire field names disambiguate the two.
- **Conform** means reconciling media streams, presentation timing, delays and color interpretation with the intended edit.
