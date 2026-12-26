## 13. Verification and limits

The V4 kit runs **59 Python contract and workflow tests** across three suites (`28` conformance + `8` operations with `OVP_FULL_10K=1` + `23` review/branch/intent/revert), **7 benchmark scorer checks**, **6 offline mock benchmark cases**, and the simulated Node.js `First-cut.html` harness (exact 240-frame RGB SHA-256 match). All suites were executed on macOS arm64 with Python 3.12 (`jsonschema==4.26.0`), Node.js v22, and Homebrew FFmpeg. No live LLM was scored; record client build, model ID/revision, task success, wrong edits, tokens/task, retries and elapsed p50/p95 across at least five runs per task on a frozen set plus held-out creative/visual/rejection tasks before comparing models.

The picture probes have two distinct recorded baselines:
- **macOS arm64 & Linux x86-64 FFmpeg:** Passed all 360 numbered single-clip frames (`fixture/check_frames.py`) and 18,432 / 18,432 interior samples on the two-layer `srgb/rgb/full` exposure dissolve (`golden/check_dissolve.py`), plus generated exact SDR transfer vectors (`srgb`, `rec709-scene`, `bt1886`).
- **Linux x86-64 MLT 7.30.0 (preserved in `evidence/linux-mlt-7.30-dissolve.json` & `fixture/mlt-results.json`):** Passed the numbered single-clip trim (`mlt_image_format=rgb`), failed all 18,432 pixels on the linear exposure dissolve.

No Apple Silicon VideoToolbox/Metal shader benchmark, MLT 7.42 `placebo` measurement, independent OCIO transform, real CPAL audio mixer test, live desktop WebView layout check, or live MCP pairing qualification has been executed yet.

### 13.1 V3 → V4 review disposition

| Concern raised in V3 review | Status in V4 kit / remaining production work |
|---|---|
| `timeline_query` schema mismatch & missing MCP `outputSchema`s | **Fixed in V4.** Single-source `tools/catalog.py` generates all 22 tools for both `mcp-tools.json` (`11,666` compact bytes) and `expanded-tools.json` with full Draft 2020-12 `inputSchema` + `outputSchema`. Locked by `test_catalog_alignment_and_errors`. |
| `clip.trim` unable to head-ripple extend at frame 0 | **Fixed in V4.** Signed `delta` variant added to `clip.trim` and `trim.linked` (`deltaFrames`). Verified in `test_26_head_ripple_delta_at_frame_zero`. |
| Asset-wide `duration` breaks real multi-stream containers | **Fixed in V4.** Moved `duration` onto each non-still `stream`, added optional `startOffset` and audio `sampleCount`, shipped lossless `tools/migrate.py` (`migrate_v3_to_v4`). Verified in `test_25` and `test_28`. |
| SQLite global proposal/note collisions, stale `ID_REUSE` on `decide()`, non-idempotent `revert()`, whole-array `effectOrder` false conflicts, silent head-trim revert drift | **Fixed in V4.** Scoped `proposals(project_id, branch_id, id)`, namespaced `notes(namespace, id)`, early `ID_REUSE` check in `review()`, idempotent `revert()` in `requests`, smart `effectOrder`/`trackOrder` delta inversion, semantic read-set guards blocking clip-timing reverts under later automation/transitions. Verified in `tests/review.py`. |
| Single-tx proposals only; no branch table in SQLite | **Fixed in V4.** Added `branches` and `commits(branch_id, parent_rev, ops)` plus `branch_create`, `branch_commit`, `branch_compare` across SQLite and MCP schemas. Production multi-commit branch squash/cherry-pick into `main` remains P3. |
| Under-built host intent compiler (`edit_compile`) | **Expanded in V4.** Implemented and tested 5 editorial intents: `trim.linked`, `move.linked`, `split.linked`, `remove.linked`, `roll.cut`. |
| Missing `core.crop` & SDR transfer ambiguity (`sRGB` vs `Rec.709` vs `BT.1886`) | **Fixed in V4.** Added `core.crop` with exact piecewise-curve overlap check (`test_27`), explicit `color.view` (`rec709-bt1886` vs `srgb`), SDR profile table with NCLC tags, and `golden/check_dissolve.py --transfer-vectors`. |
| ADR-002 scope & Tauri `WKWebView` z-order risk | **Sharpened in V4.** Rejected `libopenshot`; promoted VideoToolbox + Metal/wgpu linear RGBA16F compositor to primary `ENG-001` candidate; added transparent-`WKWebView` underlay evaluation to `VIEW-001`. |

### 13.2 Further release gates

| Category | Required check | Proposed release target |
|---|---|---|
| Edit equivalence | Replay UI, CLI, MCP and imported JSON versions against identical initial data | Same normalized edit content, same affected ranges, no unexpected entities changed |
| Storage | Fault injection before/after SQLite commit, snapshot flush, atomic rename, export publication and disk pressure | Recover every acknowledged revision or explicitly identify damaged media. Preserve old output on failure. |
| Concurrency | 1,000 conflicts, retries, head switches, late job results, duplicate notifications and restores | Zero silent lost edits. Repeated identical requests give the original receipt. |
| Timing | 24, 25, 30, 24000/1001, 30000/1001, 60000/1001, VFR, per-stream offsets, reordered frames, discontinuities | Correct source frame at every cut. Exact decoded PCM extent after priming. No cumulative drift in 60 minutes. |
| Picture | Alpha, `core.crop`, masks, orientation, mismatched SAR, scaling, ramps, full/limited range, `srgb`/`rec709`/`bt1886` transfer vectors, NCLC tags | Compare aligned reference patches within 1 code value at 8-bit on deterministic interior patches. |
| Transport | Rapid seek cancellation, device swap, forced GPU fallback and full-screen viewer | Latest request wins. No stale frame or callback stalls. No hidden change in export quality. |
| Large projects | 10,000 clips, 100,000 analysis labels and 60-minute timeline | Proposed p95 pointer feedback under 50 ms, commit event to linked UI under 100 ms excluding media generation. Measure cold and warm. |
| Mac performance | M3 Max, single-layer 4K 24/30 hardware-decodable footage and three-layer 1080p proxy | Sustain source cadence and continuous sound in the qualification scene. Report misses and sources. Three-layer 4K remains a stretch goal. |
| MCP and providers | Real Codex and Claude Code clients, unknown tool, invalid output, stale grant, cancelled job, network failure and duplicate billing request | Advertised capabilities only, no unauthorized egress, actionable result and no unapproved repeated spend |
| Packaging | Clean offline direct install (signed & notarized DMG) and project interchange on each supported OS | No missing ABI dependency, complete notices and SPDX inventory, tested signed update path |

## 14. Roadmap for Codex and Claude Code

**v0.1 cut line.** A solo editor on an Apple Silicon Mac imports verified local CFR picture and PCM, edits a 60-second SDR sequence, reviews a proposed linked trim, extends it manually, rejects stale approval, reopens after a forced restart and exports a checked master with synchronized sound. Support one picture track, two audio tracks, hard cuts, head and tail trims (including signed delta head-ripple at frame 0), split, move, gain, `core.crop`, and one exposure curve. Include undo, selective agent-run reversal, receipt inspection, history, diff and contact sheets. A dissolve stays disabled until the production Metal/wgpu path passes `golden/check_dissolve.py` and `--transfer-vectors`. Require an offline workflow. Broad codec support, generative providers, full plug-in hosting and cross-platform parity are later releases.

| Phase and issue | Delivery | Acceptance |
|---|---|---|
| P0 · VIEW-001 | Build minimal Tauri 2 window testing **both** `CAMetalLayer` underlay behind a transparent `WKWebView` cutout **and** front child `NSView` + detached monitor fallback, with transport generation and CPAL audio clock. Run before editor UI investment. | M3 Max report covering 100 rapid seeks, resize, React overlay z-order, occlusion, display change, device switch and 10 minutes of playback. Target drift <1 frame after preroll, zero stale presents, no unbounded surface growth. |
| P0 · ENG-001 | Build and benchmark the **primary candidate**: FFmpeg/VideoToolbox decode → native Metal linear RGBA16F compositor (+ `wgpu` portability check) → VideoToolbox/FFmpeg encode. Optional MLT 7.42 (`placebo`) head-to-head only if warranted (`libopenshot` rejected). | Pass `fixture/check_frames.py`, `golden/check_dissolve.py`, and `--transfer-vectors` (`srgb`, `rec709-scene`, `bt1886`), verify zero-copy `CVMetalTextureCache` residency, check licensing inputs and record ADR-002. |
| P0 · FMT-001 | Port strict parser, v3→v4 migration (`migrate.py`), checked rational arithmetic, per-stream duration/`startOffset`/`sampleCount` and RFC 8785 JCS serialization to pure Rust (`ovp-format`, `ovp-time`). | Match all 28 conformance vectors, source frame 23, `B(5)=8008` at `30000/1001`, and cross-language Rust/Python/Node canonical bytes. |
| P1a · CMD-001 | Build pure Rust reducer (`ovp-domain`) covering all 34 operations (including signed `delta` trims and `core.crop`), 5-intent `edit_compile` and dry run. Block unimplemented runtime features explicitly. | 100% parity with Python conformance & operations suites (including 10k-clip `sequence.time`), no lost curves, overflow tests. |
| P1b · STORE-001 | Local single-writer SQLite store (`ovp-store`) with branch-ready schema (`branches`, `commits(branch_id, parent_rev, ops)`, scoped `proposals`, namespaced `notes`), smart order-array & semantic-read-set `run_revert`, checkpoints and snapshot materializer. | Survive process death before/after every write, stale lock, low disk and volume disappearance. Match `rehearsal.json` and all 23 `tests/review.py` cases. |
| P1c · MCP-001 | Local stdio MCP server with OS-keyring pairing, all 22 unified tools (discovery + expanded validation locked), grant filtering, response envelopes, and private branch isolation. | Two real client profiles (Codex + Claude Code), per-request grant check, no identity from socket, rejection observed across restart. |
| P2a · MEDIA-001 | Probe and ingest restricted CFR/PCM profile, persist per-stream `duration`/`startOffset`/`sampleCount` and VFR `timing/<indexHash>.json`, relink by verified SHA-256. | Preserve PTS, stream offsets, metadata, stream choice and sample count. Show explicit offline state. |
| P2b · UI-001 | React 19 timeline, native monitor, inspector (`schemas/inspector.json`), keyboard commands and accessible list. | Identical accepted receipt from pointer drag, typed tail, keyboard, and staged MCP intent. Zero per-frame WebView pixel transport. |
| P2c · AUDIO-001 | Single 48 kHz planar f32 Rust mixer (evaluating Audacity Studio extraction) shared by CPAL monitor and export bounce. | Exact PCM sample extent, verified pan/gain/fade/priming, underrun reporting without hiding export dropouts. |
| P2d · SHIP-001 | Offline review, checked export, direct signed + notarized macOS DMG install and SPDX license bundle. | Complete v0.1 acceptance story and clean-machine source/license audit. |
| P3 · ASSIST-001 | Transcript, silence and loudness analysis (`audio_summary`), advisory claims, reviewed multi-commit branch squash/cherry-pick into `main`, and live LLM benchmark harness. | Real-model and moderated filmmaker tests with measured error rates, costs, and held-out creative tasks. |
| P4 · SUITE-001 | NeuralChroma plates, Audacity Studio stems (`handoff.schema.json`), budgeted external jobs, OCIO and validated plugin workers. | Traceable return assets, compensated sound, verified color and zero duplicate provider spend. |
| P5 · IO-001 | OTIO/FCPXML/AAF interchange with loss reports, Windows/Linux (`wgpu`/D3D11/VAAPI) packaging, variable retimes and HDR delivery. | Per-feature loss reports, round trips and signed multi-platform qualification. |

### Open questions

1. Does `CAMetalLayer` underlay behind a transparent `WKWebView` preserve sync and clean resize at 4K under memory pressure, or are a front child `NSView` / detached viewer required? `VIEW-001` owns the answer.
2. Does direct VideoToolbox + Metal/wgpu linear RGBA16F compositing hit all M3 Max cadence targets without needing MLT at all? `ENG-001` owns ADR-002.
3. Can rewrap `essenceHash` equivalence survive decoder upgrades and container offsets across real camera corpora? `MEDIA-001` must test before automating it.
4. How much approval friction do editors tolerate for compatible rebases vs. full multi-commit branch reviews? `ASSIST-001` must measure without ever reusing a stale `reviewDigest`.
5. Which licensing and model-weight combinations may ship in direct notarized bundles? `SHIP-001` owns legal clearance.

### Working agreement

Treat the schema and written semantics as one contract. If a test exposes disagreement, first create a minimal failing case, record the decision, and update `tools/contracts.py`, `tools/catalog.py`, docs, and tests together. A unit test proves only its assertions. A successful synthetic render proves its fixture. Never claim a professional feature from a library name or an unexecuted control. Add a new schema version before changing the meaning of a committed field.

### Reference register

`evidence/github-files.json` and `evidence/upstream-files.json` record immutable source paths, Git blobs and revisions for reinspection.

- [NeuralChroma repository](https://github.com/TheMarco/NeuralChroma) and [Audacity Studio repository](https://github.com/TheMarco/Audacity-Studio)
- [MLT framework design](https://www.mltframework.org/docs/framework/) and [libopenshot release history](https://github.com/OpenShot/libopenshot/releases)
- [Apple VideoToolbox and Metal resource lifetime discussion](https://developer.apple.com/videos/play/wwdc2020/10090/) and [wgpu](https://github.com/gfx-rs/wgpu)
- [FFmpeg legal and build guidance](https://ffmpeg.org/legal.html) and [FFmpeg license file](https://github.com/FFmpeg/FFmpeg/blob/be264a6faeff209d9492a767c0969e88e78baa40/LICENSE.md)
- [OTIO timeline behavior](https://opentimelineio.readthedocs.io/en/latest/tutorials/otio-timeline-structure.html), [OTIO license](https://github.com/AcademySoftwareFoundation/OpenTimelineIO/blob/8d601ce3c8591942306ffb65d46acddec9c6fb7b/LICENSE.txt), [OCIO overview](https://opencolorio.readthedocs.io/en/latest/) and [OCIO license](https://github.com/AcademySoftwareFoundation/OpenColorIO/blob/3bbdb9a5771cd6003a5fc0224a8c4564351b93db/LICENSE)
- [Blender COPYING](https://github.com/blender/blender/blob/198e0f583f3b55feb315929cad67cc8ce539c6b3/COPYING), [libplacebo project](https://github.com/haasn/libplacebo) and [OpenFX](https://github.com/AcademySoftwareFoundation/openfx)
- [Tauri capabilities](https://v2.tauri.app/security/capabilities/), [Tauri WebView API](https://docs.rs/tauri/latest/tauri/webview/struct.Webview.html) and [MCP Rust SDK](https://github.com/modelcontextprotocol/rust-sdk)
- [MCP tools profile](https://modelcontextprotocol.io/specification/2025-11-25/server/tools), [transports](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports) and [2026-07-28 protocol overview](https://modelcontextprotocol.io/specification/2026-07-28/basic)
- [Apache Software Foundation on GPL compatibility](https://www.apache.org/licenses/GPL-compatibility.html), [JSON Schema 2020-12](https://json-schema.org/draft/2020-12) and [RFC 8785](https://www.rfc-editor.org/rfc/rfc8785)
- Optional components to qualify by model and build: [whisper.cpp](https://github.com/ggml-org/whisper.cpp), [SAM 2](https://github.com/facebookresearch/sam2) and [ComfyUI](https://github.com/Comfy-Org/ComfyUI).
