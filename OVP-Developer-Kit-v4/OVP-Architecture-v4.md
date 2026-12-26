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

## 1. Product decision

**A person can change an edit after the agent leaves, and an agent can continue from the person's last saved revision.** Both must see the same source, timing, effects, tracks, alternatives and undo history. A recipient without a model subscription can open, finish and export the cut offline. A script on a render machine can do the same without opening a window.

Deliver the first version for an independent filmmaker assembling dialogue, generated shots, sound design, graphics and alternate takes. The hardest handoff happens when someone makes a small, carefully timed adjustment while an agent is still working. Preserve that adjustment. Give the agent a concise account of the change and enough visual evidence to revise its proposal.

### 1.1 The acceptance story

Open fixture/project.json. The opening starts at exactly one second. At 24000/1001 fps, source frame 23 is still visible and frame 24 starts at 1.001 seconds. Round-to-nearest would shift the entire shot.

| Step | Accepted revision | Length | Source frames inclusive | Visible consequence |
|---|---:|---:|---|---|
| Open | 0 | 144 | 23–166 | 6.006 seconds |
| Stage | 0 | 144 | 23–166 | A 96-frame preview, separate from the film |
| Accept cut | 1 | 96 | 23–118 | 4.004 seconds |
| Human extension | 2 | 120 | 23–142 | 5.005 seconds |
| Grade reviewed again | 3 | 120 | 23–142 | Added frames visible in the refreshed review |
| Revert grade run | 4 | 120 | 23–142 | Earlier cut and later human extension survive |

The three-length pixel test in tools/run_slice.py exercises the raw strict reducer and a rejected stale direct write followed by a new marker. The SQLite scenario in tools/rehearsal.py exercises proposal re-evaluation and selective reversal. These are two independent histories starting from the same snapshot.

### 1.2 Product outcomes

- A filmmaker can import, trim, undo, close, reopen and export without a network account. Preserve offline media references and any unfamiliar data.
- A coding agent can read a small slice, dry-run and apply an edit using stable IDs. It can request the actual surrounding frames and inspect the outcome.
- A creator can ask for an alternate ending, retain work on main, compare timing and picture, and accept just the intended operations.
- A sound editor can return a cleaned line with an exact sample count. A still-image editor can return a new plate. Both create named takes with explicit provenance.
- A release candidate must pass five moderated first-use sessions covering import, trim, review and export, plus five experienced-editor sessions covering split, linking, offline relink and conflict resolution. Record task completion, errors, recovery and time. Initial target is four out of five unaided completions per task in each group. Use individual failures to improve design.

## 2. Desktop product and interaction design

### 2.1 Workspace

Design for a 16-inch laptop with a high-resolution display. At 1440 × 900 logical pixels start with a 48 px project bar, 282 px media column, 330 px inspector, a flexible native program monitor and a 315 px timeline. Reserve 28 px for project/job status. User-resizable panels and independent layouts are local preferences. At compact widths combine the library and inspector in a tabbed drawer. Keep the monitor and timeline continuously available. The timeline occupies full width below the media workspace.

```text
 Project / main   r42     Undo   Redo    Saved                     Export
 ┌────────────────┬──────────────────────────────────┬─────────────────┐
 │ Library Script │ Source   Program    Reference    │ Inspector Agent │
 │ Search         │                                  │ Opening · V1    │
 │ Bins / takes   │         Native picture           │ Tail    96 fr   │
 │ Shot list      │                                  │ Source  1/1 s   │
 │                │  [timecode]  ◀   ▶   ▶|   Fit    │ Exposure −1 EV  │
 ├────────────────┴──────────────────────────────────┴─────────────────┤
 │ Select   Split   Snap   Ripple scope   Zoom       Main cut   Review │
 │ V2  Art     │               [graphic]                              │
 │ V1  Picture │ [opening]     [response]     [exterior]               │
 │ A1  Voice   │ [linked dialogue     ]     [alternate]                │
 │ A2  FX      │           [room ]             [door]                  │
 └─────────────────────────────────────────────────────────────────────┘
```

Use quiet neutral surfaces. Reserve one accent for committed selection, another for pending changes. Hatching identifies removed material. A solid line marks the proposed edge. Use labels and line patterns in addition to color. Panel headers carry only the current object, action or status. Prefer the project's own media over ornamental stock imagery. Use a 4 px spacing unit, 12–14 px dense text, larger section headings and tabular numerals for timing. Provide high contrast, reduced motion, visible keyboard focus, accessible names and configurable shortcuts.

### 2.2 One action in four views

| Input | What the user sees | What the editor records |
|---|---|---|
| Drag tail or type 96 | Ghost edge, delta −48 frames, final source frame 118, thumbnail at the last included frame | One staged clip.trim operation |
| Edit the transaction's to field | The same ghost edge, handles, preview, timecode and delta update | The same operation with validated units |
| An external agent stages the trim | A review row reads “Opening · shorten by 48 frames”. Affected tracks are highlighted. | Proposed operation and immutable base revision |
| Accept and undo | Draft marks disappear. Undo restores the old length at a new revision. | One receipt followed by a compensating revision |

During a direct drag, sample pointer movement once per display update. Use a local ghost, then validate the resulting operation with Rust on release. Ordinary direct edits may commit on release. The review workspace requires explicit Apply for proposed edits. Escape discards a gesture. Undo during a text edit remains within that field until commit. Losing focus must not silently accept invalid JSON. The saved project view always exposes the committed version. Provide a readable source diff and copyable selected entity without requiring a creator to understand JSON.

### 2.3 Interaction details

- **Import.** Choose reference or copy. Display pending hash/probe progress, stream choice, duration, frame rate, aspect and interpretation. A bin search first matches filenames and tags. Optional semantic results include the timestamped evidence. A generated take can be auditioned at the current cut before committing.
- **Timeline.** Snap to the closest eligible boundary within six CSS pixels, compare in screen space and commit integer units. Resolve ties by explicit target, then playhead, edges and markers. A modifier disables snapping. Zoom about pointer time. Let users step one frame or one audio sample in a focused accurate field. Prevent accidental ripple beyond the displayed scope. Locked targets explain why an edit failed.
- **Transport.** J, K and L shuttle, Space plays or pauses, arrows step, I and O mark ranges. Display the last included frame for creative review while storing an exclusive end. A range typed as inclusive IN/OUT converts the OUT by adding one exactly once. Distinguish a tail boundary from a frame being viewed. Shortcuts yield to editable fields.
- **Inspector.** Bind to entity IDs and registry parameter descriptions. Show units, available source handles, keyframe navigation, reset and multi-select mixed values. Never coerce a mixed selection to the first element's value until a user supplies a new value.
- **Agent panel.** Scope by selection, scene, tracks or whole sequence. Pair a short reason with before/after thumbnails and a list of operations grouped by creative intent. Show cost, destination and egress before approval. Proposed replacements retain existing takes. Show Awaiting review, Needs refresh, Conflict, Accepted or Rejected with the reviewer’s reason. A stale result remains a named candidate. Expose cancel, compare and discard at the point of use.
- **Recovery.** A pending external file or unresolved media is actionable from the viewer. Offer locate by digest, relink, proxy preview or open saved copy. During output failure show the failing track, effect or service. Preserve the selected clip and current draft through an engine restart.

### 2.4 React and Tauri contract

Use React 19, TypeScript strict mode, Vite and a Tauri 2 host. Keep playhead, zoom, temporary edit and selection local. Update normalized snapshots only from ordered Rust events. Selectors subscribe by entity ID. Render tracks using viewport-culled strips and waveform tiles. Maintain an accessible list view and keyboard navigation for the same items. Use interval indexes for range queries and pointer hit testing. Do not rebuild a 10,000-clip React tree for each frame.

UI methods include project_open, project_inspect, project_validate, project_commit, timeline_query, history_restore, branch_create, branch_compare, preview_configure, preview_seek, transport_set, job_submit, job_cancel and export_preflight. Commands return typed results or an error. Events include project.changed with parent, revision, branch, paths and invalidated ranges, preview.presented with source time and generation, job.progress, job.completed and session.warning. Coalesce progress only. Send frame handles and geometry across the control boundary. A WebView should never receive a continuous stream of base64 4K images. Tauri permissions, scoped grants and CSP limit the local shell. Keep credential and filesystem authority in native code.

### 2.5 Review details

Keep the original take and proposed take synchronized around the cut. Mark additions with a solid edge, removals with hatching, and out-of-range keys with a chevron and count. Offer Reveal hidden keys, Show outlying markers and Set edge fade without changing clip selection. Show a placeholder as a named striped slot. Distinguish planned footage from an unintentional offline source.

On a compatible head change, display the previous and current head and changed tail next to the refreshed preview. Disable the old Accept action. On conflict, jump to the intersecting range, preserve the agent's proposal, and offer revise or reject with feedback. Run reversal lists both kept human changes and blocked dependencies. Receiving a note or reserving a range does not add an undo step to the film.

## 3. What makes the JSON usable

Keep three kinds of document. Each serves a different task.

| Document | Reader and writer | Lifetime |
|---|---|---|
| Project snapshot | A filmmaker, importer, renderer or coding agent. Any conforming reader can reconstruct the edit from JSON and identified assets. | Saved, diffable and portable. Contains no credentials, active selection, thumbnails or operating-system handles. |
| Transaction | A gesture, CLI command, agent or plugin proposes a named change against a branch revision. | Immutable after submission. History retains the accepted request and receipt separately from the project. |
| Projection | A timeline viewport, inspector, review sheet, search result or model context requests only relevant data. | Derived at a specific revision with stable entity references. Never written back as a complete project. |

### 3.1 Small changes stay small

This is the complete editorial record for the opening clip. The key `opening` is its identity within the sequence. Its display name can change. The position is expressed in the target track's units, source time in rational seconds.

```json
{
  "opening": {
    "name": "Opening",
    "trackId": "v1",
    "source": {
      "kind": "asset",
      "assetId": "roll",
      "streamId": "picture"
    },
    "start": 0,
    "length": 144,
    "sourceIn": {
      "n": 1,
      "d": 1
    },
    "speed": {
      "n": 1,
      "d": 1
    },
    "enabled": true,
    "effects": {},
    "effectOrder": []
  }
}
```

Dragging the right edge to 96, typing the exclusive tail in the inspector, or asking an agent to end at that frame produces this same request shape.

```json
{
  "apiVersion": "4.0.0-draft.1",
  "projectId": "film",
  "branchId": "main",
  "baseRevision": 0,
  "transactionId": "cut96",
  "description": "End the opening at frame 96",
  "operations": [
    {
      "op": "clip.trim",
      "sequenceId": "main",
      "clipId": "opening",
      "edge": "tail",
      "to": 96,
      "mode": "place"
    }
  ]
}
```

There is **one editorial change**. The service separately advances the revision. A marker, neighboring clip, media record, plugin setting or project-wide UUID never changes merely because an editor dragged the handle.

```diff
/sequences/main/clips/opening/length
- 144
+ 96
```

The inspector derives duration, end, source handles and timecode. Do not persist both start and end alongside length. Do not store a separate copy of the animation in the graph editor. A scalar can be promoted to a keyframed value in place. The JSON below drives an EV control, a timeline curve and a render evaluation.

```json
{
  "type": "color.exposure",
  "version": "1.0.0",
  "enabled": true,
  "params": {
    "stops": {
      "keys": [
        {
          "at": 0,
          "value": -1,
          "toNext": "linear"
        },
        {
          "at": 48,
          "value": 0,
          "toNext": "hold"
        }
      ]
    }
  }
}
```

A transcript edit, storyboard reorder or natural-language instruction must compile to ordinary typed edits before application. Retain high-level intent in the transaction description. A future implementation may resolve the same creative request differently. Replaying the accepted commands must never require rerunning the model.

### 3.2 Addressing and ordering

1. Look up assets and sequences by project-scoped ID. Tracks, clips, transitions and markers have IDs within a sequence. Effects have IDs within a clip. A full handle is project + sequence + entity kind + ID, with owning clip for effects. A copied sequence can reuse its internal keys. Client-generated IDs should start with a letter, use a readable prefix and a random suffix. Predictable names in the fixtures make review easy.
2. An ID appears only as its map key. No embedded ID can drift away from it. Renames never change keys. Never recycle identities within retained history except explicit undo or restoration. Store tombstones in the journal. The small in-memory reference checks active collisions.
3. Use order arrays only when order is a creative decision. Track order goes from bottom to top, effect order from first to last. Each must be an exact permutation of its map keys. Clip order comes from start time. Keyframe order is chronological. Object insertion order has no semantic meaning.
4. Keep `clips` at sequence level. Moving between like tracks changes `trackId` and placement. The inspector address and external references survive. For UI display, index by track and interval, then query visible ranges. Use Rust maps, JavaScript Map or null-prototype records with own-key checks. The strings toString, constructor and prototype have no special authority. Never use the visible row number, text label or timeline array offset as a persistent identity.
5. A name search can return multiple candidates. Tool responses include exact IDs, source names, positions, duration, track kind and available handles. Return an ambiguity result unless the selection scope makes one candidate explicit. Re-resolve annotations after a revision change.
6. Put machine-local connections, data grants, selection, playhead, zoom and open panels outside the document. A collaborator opening an unfamiliar project receives no execution permissions.

### 3.3 Layout and external edits

```text
Film.ovp/
  project.json                 Portable snapshot of the checked-out branch
  media/                       Optional originals, named within the project
  derived/                     Accepted takes, masks and external renders
  recipes/                     Sanitized generation or processing parameters
  analysis/                    Source-bound transcripts and shot annotations
  color/                       Config and LUT bundles with manifest hashes
  timing/                      Verified presentation indices, named by digest
  cache/                       Proxies, peaks, thumbnails and decoded frame cache
```

A saved project can travel as JSON plus its referenced files. A local journal is optional for import and required for live revision history. A collaborator who opens a snapshot without the journal creates a new history root at its declared revision. Store the journal under local app data and carry an explicit history export only by request. Treat independent imports as distinct session lineages. A device must invalidate old sessions and approvals when a document is reimported. Branch names and local history never change render semantics.

Use UTF-8 without BOM, standard JSON, two spaces and one terminating newline. Reject duplicate keys before building maps. Disallow nonfinite numbers and integers outside ±9,007,199,254,740,991. Require canonical integer tokens for all timing and revision fields in production. Use the schema for structure, the Rust validator for semantics, and a separate media/capability preflight before rendering. Strict readers preserve unfamiliar optional extension objects and enter inspection mode on unknown required capabilities. Pretty-print in a fixed schema field order and sort map keys. For interoperable digests, validate first and apply RFC 8785 to the normalized object in production. A render digest excludes editorial-only metadata through an explicit versioned projection. Do not hash the bytes of arbitrary pretty prints for conflict checks.

A full project editor can save JSON while the app is closed. At open, compare the last materialized file digest and journal head. External changes receive a field-level comparison and a new transactional import with a service-assigned revision. Preserve the last valid document when parsing fails. When the app is live, stage externally saved content as a separate proposal, preserve its bytes before any recovery overwrite, and display diagnostics beside the affected entity. A stale external snapshot cannot replace the in-memory session automatically. For unsupported differences allow importing as an independent branch with complete validation. The inspector's advanced JSON tab exposes the selected entity and previews the typed operations the change will generate.

## 4. Normative content and timing

### 4.1 Media identity, per-stream bounds and SDR color registry

An asset has a display name, locator, lowercase SHA-256 of the media bytes, stream map and provenance. Hash before making it a portable canonical asset. A provisional import can be displayed in a local pending tray. It cannot impersonate a verified original. A relink changes the locator only after a host probe confirms the same hash. Different bytes make a new asset. Use a relative, percent-encoded URI under an approved project root wherever possible. Resolve once after decoding, verify the actual final location and read through a scoped handle. External file locators require explicit grants. Redirect all remote results through local ingest.

Stream identity is explicit. A container can have one picture stream, multiple language soundtracks and a commentary track. Store container index, rational stream time base, **per-stream `duration`** (on every non-still stream) and a stable key per stream. Do not collapse multi-stream containers to a single asset-wide duration: real `.mov`/`.mp4` cameras and recorders routinely differ in video vs audio length or AAC priming delay. Record optional nonnegative `startOffset` (rational seconds relative to normalized container zero) on each non-still stream and optional `sampleCount` on audio streams (verified against `sampleCount / sampleRate == duration`). A clip on that stream must fit within `[startOffset, startOffset + duration]`. Stream origin, edit lists, VFR presentation index, keyframes, orientation, pixel aspect, alpha type and channel information come from the source probe keyed by asset hash, stream and probe version. Preserve a signed raw origin separately in probe metadata. A saved VFR presentation index is portable and authoritative. The canonical zero is the normalized presentation start of the container. An audio stream starting later retains its delay. Treat uncovered intervals as explicit gaps at ingest or fail conform. Never stretch to fit without consent.

The compact `color` field carries a profile identifier resolved through the versioned SDR transfer registry (and OCIO manifests for wide-gamut/custom projects). Production shaders must never conflate sRGB, Rec.709 scene OETF, and BT.1886 display EOTF — at linear mid-gray `0.18`, they diverge by up to 21 eight-bit code values (`118`, `104`, `125` respectively). `project.color.view` explicitly distinguishes `rec709-bt1886` from `srgb`:

| Profile ID | QuickTime/MP4 NCLC | Transfer math | Intended use |
|---|---|---|---|
| `srgb/rgb/full` | `1-13-0` | Piecewise sRGB (`12.92 / 0.04045 / 2.4`), full 0–255 | Graphics, UI slates, stills, `golden/check_dissolve.py` cards |
| `bt709/rgb/full` | `1-1-0` | Rec.709 primaries, full range, declared OETF (`4.5 / 0.018 / 0.45`) or BT.1886 (`γ=2.4`) | Lossless RGB mezzanine and `fixture/numbered.mov` |
| `bt709/yuv/limited` | `1-1-1` | Rec.709 matrix, studio range 16–235 (8-bit) / 64–940 (10-bit), Rec.709 OETF / BT.1886 display view | Standard SDR camera footage and H.264/HEVC/ProRes delivery |

A profile guessed from resolution is a visible fallback. An explicitly assigned interpretation travels with the project. A verified color bundle manifest maps the OCIO config hash to all dependent LUTs.

### 4.2 Time types

| Field | Exact interpretation |
|---|---|
| Sequence fps | Positive reduced rational frames per second. Store 24000/1001 rather than a decimal display label. |
| Video and caption start, length, transition handles and automation | Whole sequence frames. The interval includes start and excludes start + length. |
| Audio start, length, transition handles and automation | Individual 48 kHz sample frames, one simultaneous value per channel. A dialogue trim can move by one sample independently of picture. |
| SourceIn | Nonnegative reduced rational seconds relative to normalized asset origin. Zero is 0/1. Never infer this unit from source frame rate. |
| Speed | Positive reduced ratio of source elapsed time to output elapsed time. Use 1/1 for unretimed media. Reverse, freeze and variable speed curves require a new feature with exact mapping rules. |
| Marker frame and length | Absolute video frames in the sequence. A zero-length marker is a point. Markers stay fixed on track-only ripple. A point at the sequence end is legal. |
| Timecode | Display mapping only. Drop-frame display changes numbering. It never drops source frames or changes the stored rate. |

Use exact fractions with checked wide intermediates. Reject overflow of the final wire range. Do not use JavaScript Number multiplication for large time products. Use BigInt in a client-side preview or call the Rust time service. Positive speed and time denominators must be reduced. A source frame displayed over [PTSᵢ, PTSᵢ₊₁) is selected by the last presentation time at or before the sample. Decode from a safe preceding keyframe and reorder to presentation order. The last frame uses the verified stream end. A missing or nonmonotonic presentation index needs repair or explicit conform.

```text
rate      = video fps or 48000 for audio
end       = start + length
source(t) = sourceIn + (t - start) × speed / rate
B(f)      = floor(f × 48000 × fps.d / fps.n)
samples for [a,b) = [B(a),B(b))
```

When converting the entire output, take the maximum nominal clip end in rational seconds, including disabled clips. If delivering picture, round up to whole sequence frames and use B at both export boundaries. Extend black and silence through the final picture boundary. For a standalone audio bounce use the exact requested sample interval. With 30000/1001, the first five frame durations in samples are 1601, 1602, 1601, 1602 and 1602. Never round each duration independently. At 24000/1001 the 96-frame fixture would span 192,192 samples. The packaged MOV is intentionally silent.

### 4.3 Structural invariants and effects

- A video track accepts video, stills, titles, an unresolved video slot and a nested picture stream. Audio also allows its own typed unresolved slot. Audio accepts a selected audio stream or nested audio. Caption tracks accept text. Enforce explicit mix settings on audio only. A video clip never plays implicit audio. Paired input creates two clips with distinct IDs. `linkGroup` associates clips for selection. Each touched clip appears in the submitted edit.
- Require nonoverlapping nominal clips per track. Allow gaps. A disabled clip reserves its interval. Picture gaps are transparent over lower layers and black over an empty canvas. Audio gaps are silent. Draw caption layers above the picture stack, preserving relative order.
- Require sufficient stream coverage for the exact half-open clip range and any transition handles. Stills and titles have zero sourceIn and unit speed. Nested sequences have matching fps, unit speed and an acyclic graph up to 16 levels. An accepted edit to a child validates all parents and invalidates their affected ranges.
- A transition connects adjacent clips with a shared boundary C. Its interval is [C−before,C+after). Both sides must have their own nominal duration and the opposite source handle. The outgoing source extends by after, the incoming starts before its sourceIn by before. Check overlap with neighboring transitions. Use center-sampled weight (i+0.5)/(before+after). Interpolate premultiplied picture in the declared blend space. Use cosine and sine of weight × π/2 for equal-power audio. Clamp parameter evaluation at outer keys. A disabled input contributes black-transparent picture or silence.
- Keyframes are local to a clip in that track's units. Coordinates are signed integers and increase strictly. Keep points outside the visible interval. `toNext` applies from that key up to the following key. Hold the outer values outside the curve. A tail trim leaves every key unchanged. A head shift by d subtracts d from all local coordinates. A split copies the full curve to both halves and subtracts the split offset only on the right. Reject coordinate overflow. Never synthesize boundary points during these operations. A transition uses the extended source mapping. A slip leaves local animation untouched. Two halves of a split may share effect keys because their owning clip IDs differ.
- `core.opacity.amount` multiplies premultiplied color and alpha. `color.exposure.stops` multiplies linear RGB by 2 raised to stops. `audio.gain.db` multiplies samples by 10 raised to db/20. `core.crop` trims normalized source edges (`left`, `right`, `top`, `bottom` in `[0, 1]`, requiring `left + right < 1` and `top + bottom < 1` at every evaluated frame, transparent outside). `core.transform` first fits the oriented source preserving its aspect, then scales and rotates clockwise around center, then translates X right and Y down as fractions of canvas size. Sampling at pixel centers, transparent outside. Keep the effect order explicit. Every UI control reads ranges, units and defaults from the same registry (`schemas/inspector.json`) that generates the wire constraints.
- An external effect carries a package hash, namespaced type, version and params. Its installed manifest controls validation. Preserve unknown implementations. Mark unavailable effects in preview and block a fidelity export. The reference validator deliberately rejects unrecognized effect execution.

### 4.4 Mixed-rate editing and linked operations

The host owns these calculations. When the user snaps a linked audio clip to a picture interval [a,b), write start B(a) and length B(b)−B(a) for a newly aligned whole take. Preserve an existing intentional offset as an integer number of samples. A trim to the same boundary on two tracks explicitly emits two operations. For a linked move use the difference between the absolute old and new B boundaries. Preserve the sound's sample length by default. A one-sample mismatch between its tail and a new video grid line can follow from the fractional cadence. Show it without silently resampling. An explicit conform command can choose to trim or extend with verified available sound.

An isolated dialogue edit can be one sample long. A cross-track drag between picture and audio is invalid. Dragging paired clips across a locked track fails the entire verified edit. A lock guards local arrangement and controls. Global track stacking and a change inside a referenced child may still affect the result. A protected region intended to survive autonomous editing needs a separate grant policy checked against the transitive change set.

### 4.5 Metadata, provenance and alternatives

Keep accepted take IDs and SHA-256 source identity with the asset. `provenance.parents` lists project asset IDs. Require valid references and an acyclic lineage. Store the provider, model identifier, take name and a hash of an optional sanitized recipe. The recipe can contain prompt, seed string, settings, actual input digests and output digest. Results remain usable without the original provider. Seeds cannot guarantee identical future generations. Keep sensitive prompts private by default during sharing. A deliberate redaction produces a new share manifest.

Store human-authored scene notes, approved transcript corrections and time-linked story intent in namespaced extensions or durable sidecars. An annotation sidecar includes format version, asset hash, stream ID, model version where applicable, source-time spans and confidence. Regenerate derived search indexes, peaks, thumbnails and embeddings when the source or model changes. Never classify accepted synthetic media or edited captions as disposable cache.

### 4.6 Validation pipeline

| Layer | Failure behavior |
|---|---|
| Decode and validate schema | Report path, expected shape, offending operation and concise diagnostic. Keep the last good snapshot. |
| Validate domain | Check IDs, map permutations, rates, keyframes, source bounds, nesting, handles and final overlaps atomically. |
| Check session policy | Check project scope, branch, actor, locks, protected ranges, paths, egress and costs. A transaction never supplies its authenticated author. |
| Resolve media and capabilities | Missing footage can open as offline. A production render demands the specified bytes, stream identity, fonts, effects and color transforms. |
| Compile render plan | Check backend representation precisely. Report unsupported nodes by ID. An explicit proxy or diagnostic preview carries a visible warning. |

### 4.7 Compatibility and migration

Schema, transaction, plugin and negotiated transport versions evolve independently. Unknown required features open in inspection mode. Preserve optional extensions and unsupported project bytes losslessly. Emit migration reports with old and new digests, version, warnings and the original file location.

From v3 (`3.0.0-draft.1`) to v4 (`4.0.0-draft.1`), copy the original first or call `tools/migrate.py` (`migrate_v3_to_v4`). Move each `asset.duration` onto every non-still stream of that asset, drop any unused duration on still-only assets with a warning, and set `schemaVersion` to `4.0.0-draft.1`. Every entity key, length, source time, curve, link, fade, transition, marker and extension is preserved verbatim.

From v2 copy the original first, upgrade to v3 semantics (add `blendSpace=linear`, build VFR presentation sidecars where required, preserve curves without inferring keys lost to v2 slicing), then apply the v3→v4 per-stream duration migration. Preserve old journals in their original lineages. Do not reinterpret old requests as new transactions.

From an older array-based interchange, lift identity to map keys and retain track and effect order. Convert both audio endpoints through B. Retain unmapped effects, styles and stream choices in a conversion report and block an ambiguous conversion.

### 4.8 Media identity and timing that travel with the film

1. Assign a stable logical asset ID on ingest. For fast candidate lookup compute SHA-256 over the ASCII tag OVP-FP1, an unsigned 64-bit big-endian file length, then three records. Each record is offset, byte length and bytes, with integers encoded as above. Read up to 1 MiB at offsets 0, floor((size−window)/2), size−window. Set window to min(size,1 MiB). Include repeated offsets on small files. The fingerprint never authorizes a relink.
2. Show a pending local import immediately while full-file verification runs. Retain the stable asset key when it becomes portable. Version 4's normal saved assets require the byte hash and per-stream durations. Save unfinished narrative slots as explicit placeholders. Verify file identity again if size, modification generation or location changes during ingest.
3. For verified rewraps keep distinct container hashes. An optional essenceHash groups candidates under a specified normalization profile. For the first lossless profile, stream the canonical descriptors for selected streams followed by length-prefixed decoded planes in presentation order, with explicit channel order and sample type. Record format, plane packing, ordered stream keys, normalization algorithm, decoder build and sidecar IDs in a share manifest. Do not compare hashes across profiles. Verify timing, source timecode, reel, interpretation, channel layout and selected content before a reviewed asset.add plus clip.replace. Never infer equivalence from an essence hash alone.
4. Preserve optional reel and sourceTimecode with signed startFrame, reduced rate and dropFrame. Treat absent values as unknown. Reject invalid drop-frame combinations before conform. A source label is independent of its timeline position.
5. For VFR require indexHash on the video stream. Store the portable sidecar in timing/<indexHash>.json and hash the canonical index. The schema records assetHash, streamId, positive timeBase, raw origin, strictly increasing presentation ticks and endExclusive. Given normalized rational source seconds t, select the largest PTS ≤ origin + t / timeBase. Fail outside coverage. Decode order and keyframe hints may be regenerated. Presentation order may not. The supplied lookup tests negative origins, timestamp edges and mismatched digests. Duplicate PTS and discontinuities require a new reviewed conform. Split oversized indices into independently verifiable parts in a future minor profile.
6. For generated shots preserve real elapsed time by default. Stream conform=sample selects by presentation timestamp at each sequence frame start, allowing duplicate or skipped frames. Never reinterpret 24 fps as 25 merely to match the timeline. Explicit motion interpolation or duration conversion creates a prepared derivative with a source map, model and approval. Short takes remain visibly short unless a reviewed retime or alternate fills the slot.
7. A placeholder is a keyed clip with source kind placeholder, mediaKind video or audio, brief, zero sourceIn and unit speed. Reserve its duration and track. Preview a labeled slate or silence with a warning. Block final export with PLACEHOLDER_UNRESOLVED. A resolved take replaces its source without changing the clip identity. The reference validates the slot. Render blocking is a production preflight obligation.
8. blendSpace is mandatory. The linear baseline applies exposure in linear light and interpolates premultiplied channels with center samples. The optional encoded709 mode applies the Rec.709 encoding to straight linear RGB, associates alpha, blends, unassociates safely, decodes and re-associates for subsequent linear processing. Zero alpha yields zero RGB. Pin transfer constants and input domain by color profile. Reject unsupported modes at preflight. Only the linear mode is eligible for v0.1. Never silently substitute the selected blend space.

## 5. Transaction semantics

### 5.1 The commit path

The UI and CLI may generate transaction IDs independently. The session supplies the verified actor and the branch grant. The caller includes projectId, branchId, transactionId, baseRevision, a human-readable description and a bounded ordered list of operations. Assign a new transactionId when the intent changes. Preserve the same ID and exact payload when retrying an uncertain request.

1. Parse strict JSON and validate the request. Check actor and scope before returning any state. Resolve immutable media candidates and grants before entering the pure reducer.
2. Under a single-writer lock, look up the actor-scoped transaction ID in the project ledger. If actor, branch and normalized request match, return the stored receipt even when the branch has advanced. Reject changed payloads as ID_REUSE. A new actor has its own namespace.
3. Read the branch head. A direct request requires the current head. Review of an immutable branch follows §5.3. Apply operations in order to a private working copy. Locks and references are checked at each relevant operation. Check layout and graph invariants at the end, allowing transient overlap in an atomic swap. Reject the whole request on failure. Validate the transitive affected ranges and grant boundaries.
4. On validation only, return a preview of changed editorial paths with the proposed next revision. Another commit can consume that number. No side effects. A review authorization binds the exact payload, target branch, head, actor and limits. Recheck the head at commit.
5. For a no-op use §5.4. Otherwise allocate a monotonic, never reused project revision. In one database transaction insert the revision, receipt and pending snapshot marker, then update the head with a compare-and-swap on the expected parent. Require one affected row. Acknowledge success after the durable commit. Publish a change event. Coalesce writes under §6.2. Materialize portable JSON by writing and syncing a temporary sibling and renaming. On platforms supporting directory sync, flush that too. Record the materialized digest.
6. A crash after database commit can leave the portable snapshot stale. Reconcile the recorded previous digest, pending digest and bytes on disk. If the bytes match neither expected version, preserve an external edit for review. Never report a committed operation as failed just because materialization is pending. Display “Saved in history · project file pending” with Retry and Export snapshot actions.
7. Event clients track parentRevision and branch, then resync on a gap. Global project revision numbers can skip when another branch advances. A render ticket carries the captured revision, sequence, timestamp, quality profile and generation. Drop obsolete results without flashing them in the viewer.

### 5.2 Operation catalog

The exact 34 variants are in the transaction schema. Unlisted mutations require a new version or an explicitly reviewed whole-snapshot import. No string expression can execute code. All positions below use the declared target track's units.

| Command | Meaning |
|---|---|
| project.rename | Update the display name. Leave paths intact. |
| asset.add / asset.relink | Register a verified, unique asset or change only its approved locator after verifying the same bytes. |
| sequence.add | Create a new keyed sequence. Local track and clip IDs may be retained from a duplicated sequence. |
| track.add / track.order | Insert a track at an index or set the complete stacking order. Reorder is a sequence-level edit. |
| track.lock / track.enable / track.mix | Set a lock with owner permission, include or exclude a track, or set audio bus gain and pan. |
| clip.insert | Place at the supplied start. Ripple shifts existing starts at or after that point by the new length. Reject an insertion inside an unsplit clip. |
| clip.move | Set destination track and start within this sequence, preserving source time and effect identity. Source and destination must be unlocked and of the same kind. |
| clip.trim | The edge is `head` or `tail`, with either an absolute nonnegative boundary `to` OR a signed integer `delta` (mutually exclusive). For `tail`, `to` sets the new exclusive end and `delta` changes `length`. For `head`, `to` or `delta` moves the head cut point and maps the offset onto `sourceIn` and local keyframes. In `place` mode, `start` moves (requiring `start >= 0`) and the old end is preserved. In `ripple` mode, `start` stays fixed (even when extending head with negative `delta` at `start == 0`), `sourceIn` and `length` adjust, and followers shift by the length delta. |
| clip.split | Split strictly inside at an absolute track position. Keep the left ID, supply a new right ID, advance sourceIn exactly and preserve full automation curves on both sides. First remove any attached transitions in the same batch. |
| clip.slip / clip.replace | Slip changes only the source origin. Replace changes the source and origin, preserving start, length, speed, ID and effects. Verify kind, duration and parent lineage. |
| clip.remove | Lift leaves a gap. Ripple moves subsequent starts back by the removed length. Remove touching transitions. |
| clip.enable | Keep occupied time and toggle contribution. |
| effect.put / effect.remove | Insert or replace a validated effect at the requested resulting index, or remove the effect and its order entry. Use effect.param to change a single parameter. |
| transition.put / transition.remove | Upsert or remove a keyed transition. Check locks on old and new endpoints, adjacency, handles and type. |
| marker.put / marker.remove | Upsert or remove a keyed point or range. Preserve and flag outlying markers without lengthening the program. |
| style.put | Define or replace a keyed text style. Resolve the font by digest and invalidate referring clips. |

Clip-level ripple operates on one track. Use sequence.time for whole-sequence changes. For a linked edit, compute all touched members against the captured revision and emit explicit operations. Apply removals right-to-left per track. Avoid shifting a clip twice by accidentally combining implicit ripple with an explicit move. Prefer one batch of place edits from a solved final layout for complex synchronized cuts. An ordinary slip does not change the local keyframes. A locked track cannot be unlocked by an agent without the corresponding scope.

### 5.3 Additional editing commands

These ten transaction variants extend the original 24 to make the 34-operation catalog. They run in the same private draft as the other commands. Check target existence, track locks and deletion guards when applying each operation. Validate final bounds, rates, effects, transitions, nesting and layout before accepting the batch. A late failure leaves the original project intact.

#### Changing one property

All five commands below require sequenceId and clipId in addition to op. Each changes only the named property, preserving stable IDs. For linked operations the host compiles the intended scope into one batch.

| Command | Additional input | Editorial rule |
|---|---|---|
| clip.rename | name | Change only the display label. |
| clip.speed | speed = {n,d} | Positive reduced source time per unit of output time. Keep start, length, sourceIn and the local effect clock. Recheck coverage and transition handles. No automatic audio pitch correction. |
| clip.link | linkGroup | Assign one member to a sequence-local group. A null value removes the field. Single-member groups are allowed. |
| effect.param | effectId, param, value | Replace one existing scalar or the complete curve of that parameter. Require the effect descriptor's value domain. Keep other parameters, effect order and enabled state. Show an explicit automation replacement warning when a new scalar would remove an existing curve. |
| clip.fade | edge, length | Set a head or tail envelope in whole track units. Zero clears that edge. Omit the fades object if empty. Store only positive fields. The sum of head and tail must fit within the clip. |

A fade belongs to one clip. It needs no neighboring source handles. With length L and zero-based distance i inward from the specified edge, multiply by clamp((i + 0.5) / L, 0, 1) for L greater than zero. This is a linear gain on each audio channel or a multiplier on premultiplied RGB and alpha after clip effects, before any transition. Hold the endpoint gain outside the visible interval for a transition handle. The fade reveals lower layers or the project background. A split retains the outer head on the left and the outer tail on the right. Reject a split inside a fade unless the batch first changes the fade to fit. The reference checks envelope structure and bounds. Native rendering and audio gain need separate integration tests.

#### Removing entities

| Command | Required target | Guard |
|---|---|---|
| track.remove | sequenceId, trackId | Require an empty unlocked track. Remove the map entry and corresponding order entry together. |
| sequence.remove | sequenceId | Keep the main sequence. Refuse removal while nested elsewhere or while any local track is locked. |
| asset.remove | assetId | No current clip or asset provenance parent list may reference this asset. |
| style.remove | styleId | No current title or caption may use the style. |

Remove dependents before their targets within a batch. A missing target gives NOT_FOUND. A live reference gives IN_USE. Removing an entity never deletes source files. History, proposals, other branches, extensions, jobs and exports can still retain media. Production garbage collection requires a separate reachability pass and permission to delete.

#### Whole-sequence time edit

The following single command removes the first frame from a sequence after the host has established clean cut boundaries.

```json
{
  "op": "sequence.time",
  "sequenceId": "main",
  "mode": "remove",
  "atFrame": 0,
  "frameCount": 1
}
```

Let a = atFrame, b = a + frameCount. Use [a,b) in video and caption tracks. In every audio track use [B(a),B(b)), where B(f) = floor(f × 48000 × fps.d / fps.n). Use exact arithmetic. With fps 30000/1001, a = 1 and b = 2, the gap is 1,602 samples. Preserve lengths and relative sample offsets by moving each suffix by that fixed delta. A downstream audio edge can fall a sample off a picture grid line. Show that residual. Never resample implicitly.

- **insert** opens an empty interval. Shift all clips beginning at or after its start forward by its width.
- **remove** drops wholly contained clips. Shift clips beginning at or after the exclusive end earlier by the width.
- Keep sequence markers fixed, including outlying notes. Marker moves require explicit additional edits. Empty trailing time has no representation beyond the last clip, so inserting into an empty suffix has no effect.
- Check every track, including disabled tracks. Abort on an affected locked track. Leave untouched locked tracks alone. TIME_CROSSING means a clip straddles an insertion point or a removal boundary. The host can preview explicit splits with stable right IDs and retry the splice in the same batch. No hidden retiming or guessed clip IDs.
- Keep a transition if both sides survive with the same shift. Otherwise return DETACH_TRANSITION and require explicit removal. A group member outside the edited interval keeps its own placement. Revalidate nested parents and show any affected linked offsets before acceptance.

The Python implementation visits clips and transitions once during planning. Receipt paths describe actual snapshot changes. A single command may change thousands of paths. Preserve pathCount and retrieve the full difference by revision. Do not replay a truncated list as editing instructions.

#### Test coverage

Run from the kit root.

```sh
python3 -B tests/operations.py
OVP_FULL_10K=1 python3 -B tests/operations.py
```

Both commands run the same eight tests. The default scale case exercises one command through the reducer on 10,000 one-frame clips across two tracks. The extended mode also validates the input, submits a full transaction, validates the result, computes the digest and checks the receipt. The first frame on each track disappears, the remaining 9,998 clips shift one frame, and the receipt reports 10,000 changed paths with 128 inline. This tests correctness and bounded receipt size. Desktop timeline latency, persistent storage and media throughput remain separate measurements.

### 5.4 Proposal state, private branches and approval

A direct write against an unexpected revision still fails. Keep that behavior for unattended, destructive or already approved work. A staged proposal receives a three-way evaluation. The client cannot bypass review by changing baseRevision.

| Action | Write and result |
|---|---|
| Stage | Validate the transaction at its original base. Store the exact request, author, run, target and digest as an immutable candidate. The main head and undo stack do not advance. |
| Review | Compute the diff between base and target, then validate the candidate on target. Return expectedRevision, resultDigest, requestDigest, author, runId, pathCount, visible paths and reviewDigest. A conflict returns the reason and allows rejection. |
| Accept | Verify reviewer grant, exact review digest, current target, media and caps again. Under one writer transaction append the accepted revision if changed, store receipt, update proposal state and record reviewer. |
| Reject | Require a reason. Persist it beside the original proposal and add a scoped project note. No film revision. The author can learn the outcome by polling. |
| Retry | Return an identical completed decision for an identical request. Reject altered intent under a previously used identity. A changed request gets a new ID. |
| Revise | Fork a new candidate and link to the superseded proposal in the event log. Never edit an already reviewed payload in place. |

An agent's default work runs off `main`, either as an immutable single-transaction proposal (`proposal_stage`) or as a multi-edit private branch (`branch_create` → `branch_commit` → `branch_compare`). The SQLite journal tracks branch heads and commit `parent_rev` pointers from day 1, and every proposal is scoped by `(project_id, branch_id, id)`. The workspace rejects direct agent writes to `main`. `review()` checks `requests` for `ID_REUSE` early so duplicate transaction IDs surface as rejectable conflicts before `decide()`. Multi-commit branch squash/cherry-pick into `main` remains a reviewed production workflow.

**Rebase rules.** On every review reconstruct base, current and proposed states. In the pilot, a project rename commutes with commands that do not rename the project. An exposure effect insertion can follow a pure tail extension of the same clip when the other changes are confined to the project name. This rule requires identical source, speed, start, effect stack, track membership and locks. The extra exposed interval uses held end values, so show the added frames. Re-evaluate on the new head and bind the updated review to its result digest. The receipt records `rebasedFrom`, `previousRevision` and `revision`. An older approval always fails.

For all other stale edits the pilot returns `REVISION_CONFLICT`. Production can expand the whitelist by recording read and write sets for entity properties, source intervals, track occupancy, transitions, links, graph ancestry and temporal effect handles. Compute interval intersection in the owning unit. Account for all intermediate edits even if a field returned to its starting value. Reject overlapping writes, removed identities, changed source mapping, a newly protected region or invalidated handles. Do not infer independence from different JSON paths alone. Never replay a provider call to resolve a timeline conflict.

**Undo and selective reversal.** Ordinary undo is an append-only restore of the latest authorized action. Selective reversal of an agent run (`run_revert`) instead folds the accepted changes in reverse order into a new candidate with an explicit idempotent `transactionId`. Check after-images plus all later non-run paths for equal, ancestor or descendant writes, with two production-grade refinements exercised in V4:
1. **Order-array delta inversion (`effectOrder` / `trackOrder`):** If a run only inserted new effect or track IDs without reordering existing entries, reverting removes just those inserted IDs from the current order array so later independent human-added effects or tracks survive intact. Reordering conflicts still fail `REVERT_CONFLICT`.
2. **Semantic read-set guards:** Even when JSON paths are disjoint, reverting a clip's local time frame (`start`, `sourceIn`, or `speed`) is blocked with `REVERT_CONFLICT` if a later non-run edit added or modified clip-local automation (`effects`, `fades`) on that clip, and reverting any clip boundary/timing is blocked if a later non-run edit attached a transition touching that clip.

Simulate the inverse, validate locks and the complete result, show its exact diff, then append a new revision on confirmation and record the idempotent receipt in `requests`. If another user edited a dependent field, offer a separate recovery branch. Never erase later work. A same-value round trip by a different writer still counts as an intervening edit. Run IDs are bound to a single actor.

### 5.5 Receipts and errors

Scope idempotency by lineage, project, authenticated actor, target branch and transaction ID. A different caller's ID has independent meaning. Return the original persisted receipt for an exact retry, including its original time. A changed payload in the same scope fails ID_REUSE. Keep receipt lookup separate from permission checks. If an operation is valid yet makes no editorial change, return unchanged with zero paths, current digest and current revision. It creates no undo entry. The workspace persists a successful direct no-op receipt.

Use RFC 8785 canonical bytes and SHA-256 over the whole resulting snapshot, including revision, for resultDigest. Exclude receipt, actor, approval and UTC timestamp, which live outside the snapshot. A render cache uses a different versioned dependency digest. JSON integer -1 and numeric -1.0 serialize alike under JCS. Raw pretty-printed bytes are unsuitable for parity. Python and Node agree on the supplied snapshot and numeric/Unicode vectors. Rust parity, full RFC vectors and strict lexical timing-token checks remain release gates. For a numeric parameter normalize integral values before pretty printing. Reject values outside the portable range before computing any digest.

Keep pathCount exact and paths bounded to the first 128 in sorted traversal order. Project diff returns further pages. Paths are RFC 6901 pointers. Whole arrays change together in the current oracle. Never apply paths as commands. If the actor cannot see the full diff, compute counts only for authorized results and report that the response is scoped. Include currentRevision on conflicts, operationIndex when known, and ranges with explicit units where applicable. Retry transport errors only with the same immutable request and within its grant.

| Recovery | Closed error codes |
|---|---|
| Correct the request | DUPLICATE_KEY, NUMBER_RANGE, SCHEMA_INVALID, INVALID_INPUT, NONCANONICAL_RATIONAL, INVALID_ORDER, INVALID_CURVE, INVALID_FADE, INVALID_MIX, INVALID_TRANSITION, EMPTY_CLIP, STATIC_TIME, DUPLICATE_STREAM |
| Refresh scope or credentials | SCOPE, PERMISSION_DENIED, APPROVAL_REQUIRED, CLAIM_CONFLICT |
| Re-read the affected range | NOT_FOUND, ID_REUSE, REVISION_CONFLICT, REVERT_CONFLICT, STALE_REVIEW, IN_USE, NO_UNDO |
| Correct the arrangement | CYCLE_OR_DEPTH, DETACH_TRANSITION, TIME_CROSSING, NO_HANDLES, TRACK_LOCKED, TRACK_KIND, STREAM_TYPE, NESTED_RATE, OVERLAP, TRANSITION_OVERLAP, SOURCE_OUT_OF_RANGE, EFFECT_TARGET, LINK_AMBIGUOUS |
| Resolve media or capability | HASH_MISMATCH, MISSING_DURATION, MISSING_INDEX, MEDIA_MISSING, EFFECT_UNAVAILABLE, UNSUPPORTED_FEATURE, PLACEHOLDER_UNRESOLVED |
| Inspect job or storage | IO_FAILURE, CANCELLED, WORKER_CRASH |

## 6. Agent protocol and storage

### 6.1 What an agent sees

Discover the compact catalog in `schemas/mcp-tools.json`. It contains **22 tool input definitions** in **11,666 compact UTF-8 bytes** (compared with 76,759 bytes for six expanded definitions in V2). This is a bounded **discovery cost**; byte savings do not imply a measured token saving. Both `schemas/mcp-tools.json` and `schemas/expanded-tools.json` are generated from a single source (`tools/catalog.py`) so discovery shapes and full Draft 2020-12 input/output validation contracts for all 22 tools are locked in 100% alignment (verified in `tests/review.py`). Retrieve any individual operation or sub-contract on demand with `schema_get`. Tool argument validation at discovery depth never authorizes mutation; validate the full DTO and semantic invariants inside the host.

Route ordinary agents through `project_inspect → timeline_query → edit_compile → proposal_stage → proposal_get` (or `branch_create → project_commit(branch) → branch_compare` for multi-step drafts). Expose reviewer decisions (`proposal_decide`) only to a distinct local user grant. Filter tools by grant before returning discovery. Use a native trusted client to approve the exact changed content, including resolved resources and boundaries.

Responses carrying temporal data (`timeline_query`, `audio_summary`) use an envelope with `data`, `revision` and `units`. Use frames for query ranges, sequence markers and picture. Return a `trackId → frame|sample` mapping for every referenced track, include `fps` and `audioRate`, label `sourceIn` as `rational_seconds` and `speed` as `ratio`. A mixed diff identifies old and new track units for moved objects. The compile response carries the unit on every change. Return only one representation to the model after deduplicating transport compatibility text. Omit credentials, unsolicited paths, raw audio and full projects.

| Tool | Required successful result and behavior |
|---|---|
| `project_inspect` | Main sequence, branch head, available sequence IDs, active branches, authorized profile and missing features. |
| `timeline_query` | Intersect clips against `[startFrame, endFrame)`, convert audio using `B`. Flat `startFrame`/`endFrame` plus optional `cursor`/`limit` across both discovery and expanded schemas. Returns `{ revision, units, data }`. |
| `history_list`, `project_diff` | Up to 100 ordered receipt summaries or 128 path changes per page. Include target revision, changed ranges, run and reviewer. Suppress inaccessible fields and invalidate stale cursors. |
| `edit_compile` | Compile any of 5 host intents (`trim.linked`, `move.linked`, `split.linked`, `remove.linked`, `roll.cut`) into exact typed operations, per-member units, and a dry-run preview receipt. Supports absolute `toFrame` and signed `deltaFrames` (enabling head-ripple at frame 0), right-to-left ripple removal, and transition/linked-audio roll cuts. Fails atomically on locks, empty clips, missing handles or overlaps. |
| `schema_get` | Return version, identifier, digest and the requested definition with only its dependency closure. Return `NOT_FOUND` for unknown names. |
| `project_validate`, `project_commit` | Full transaction input. Return a receipt. Dry runs return predicted content without advancing the head. Direct writes to `main` remain an explicit human capability; agents may write directly only to their own active private branches. |
| `proposal_stage`, `proposal_get`, `proposal_list` | Stage or retrieve a proposal scoped by `(projectId, branchId, proposalId)` per `schemas/proposal.schema.json`. List by target branch with pagination. Distinguish pending, accepted, rejected and conflicted pending proposals. |
| `proposal_review`, `proposal_decide` | Return `reviewDigest` and `expectedRevision` matching current head; detect both `REVISION_CONFLICT` and `ID_REUSE` early during review. Accept requires an up-to-date matching review and reviewer grant. Reject requires a reason and remains possible on conflicted proposals. |
| `run_revert` | Propose or apply selective reversal preserving independent edits, with smart `effectOrder`/`trackOrder` delta inversion, semantic read-set guards (blocking clip-timing reverts under later keyframes or transitions), and explicit idempotent `transactionId`. |
| `branch_create`, `branch_compare` | Create a private multi-edit branch rooted at an existing branch head, iterate with sequential transactions on monotonic global revisions, and diff against a target branch before review. |
| `claim_range` | Advisory only (TTL 1–300 s). Return claim ID, owner, revision, sequence, half-open frame range and expiry. Refuse intersecting claims by another actor; allow manual edits that invalidate the claim. No claim grants a write. |
| `note_put` | Write or replace a project note at `expectedRevision` in an authorized actor namespace (`actor.<id>`). System rejection notes live in protected namespace `system.review`. Notes are excluded from film digests. |
| `audio_summary` | Return measured interval in samples, integrated LUFS, dBTP, silence intervals, speech intervals with confidence and analysis version inside `{ revision, units, data }`. Use `null` plus `missingReason` for missing analysis. Never infer speech from a peak. |
| `preview_contact_sheet`, `preview_get_frame` | Up to 24 samples or one image. Return an approved opaque artifact handle, frame mapping, source revision, color and quality with offline/placeholder warnings. |
| `job_status` | Return state, progress when measured and authorized artifact IDs. Polling a terminal job must never start it again. |

The protocol registry defines all 22 operations with validated schemas. This kit exercises the reducer, 5-intent compiler, private branches, persistence, review and rejection, history, smart/semantic reversal and diff locally; it does not start an MCP network service. Implement discovery filtering and response-envelope tests before advertising any endpoint. Separate protocol validation errors from domain failures (`schemas/error.schema.json`).

### 6.2 Local durability and portability

A project document is portable. Put the SQLite database, writer lock, checkpoints and session preferences under OS app data, keyed by a local lineage identifier and verified project binding. Reopening a renamed or removable volume requires identity confirmation. Never infer a writer lease from a synced lock file. Detect divergence against the last materialized digest. Preserve unexpected externally modified bytes for review and create another lineage for an independent copy. Single-device writer ownership is the v0.1 contract.

`examples/journal.sql` stores the root snapshot, `branches`, branch-aware `commits` (`branch_id`, `parent_rev`, `ops`, `patches`, `receipt`), actor-scoped idempotent `requests`, `(project_id, branch_id, id)`-scoped `proposals`, namespaced `notes` and `claims`. Process writes inside `BEGIN IMMEDIATE`. The reference replays along `parent_rev` chains from root and verifies every `resultDigest`. Use local WAL with `synchronous=FULL` on supported disks.

Production defaults are **targets**. Coalesce portable saves after 750 ms idle or five seconds continuously active, flush at explicit save, export, close and handoff. Show local durability and portable save status independently. Capture checkpoints every 100 commits or 16 MiB of patches. Keep the last two verified checkpoints plus an earlier recovery chain. Start warning at 1 GiB per project of history and require an explicit archive or storage choice at 2 GiB. Preserve reachable undo paths, unresolved proposals, receipts and user media. Never prune accepted derivatives to meet a cache quota.

For audio analysis, derive the requested sample interval from `B`. Measure a pinned stereo post-mix or selected dry source, label which, and disclose algorithm versions. Initial silence policy is a 20 ms RMS window below −45 dBFS for 250 ms with 3 dB exit hysteresis. Compute true peak and integrated loudness with a validated BS.1770 implementation. Speech alignment is a separate model result.

### 6.3 External provider client

Discover tools via SDK, display origin and requested media classes, validate against a versioned provider adapter and connect only on explicit grant. Keep configuration in per-user settings and credentials in the OS keyring under the application's own identity. Connection import must never import a permanent authorization. Reject schema drift or unexpected data classes until remapped. Approve remote transfers at the narrowest sufficient scope. Log output hashes and sanitized metadata. A job's external provider can complete after local cancellation, and billing may still apply.

### 6.4 CLI

Proposed product commands (the kit's runnable verification scripts are listed in `README.md`):

```sh
ovp project init Film.ovp --fps 24000/1001 --size 3840x2160
ovp project inspect Film.ovp --branch main --json
ovp project validate Film.ovp --transaction trim.json --json
ovp project commit Film.ovp --transaction trim.json --json
ovp timeline query Film.ovp --sequence main --revision 1 --frames 0:96 --json
ovp preview frame Film.ovp --sequence main --revision 1 --frame 95 --out review.png
ovp render export Film.ovp --sequence main --revision 1 --preset master-sdr --out master.mov
ovp interchange export Film.ovp --format otio --out cut.otio
ovp mcp serve --project Film.ovp
```

Output machine JSON on stdout and diagnostics on stderr. Exit 0 success, 2 invalid input, 3 stale revision, 4 denied or approval pending, 5 unavailable media or feature, 6 I/O or worker failure.

### 6.5 Example stage request and response

Derived from `examples/mcp-stage.json` and the persisted V4 rehearsal proposal (`4.0.0-draft.1`). Authenticated outer authorization is deliberately excluded from tool arguments.

```json
{
  "jsonrpc": "2.0",
  "id": 7,
  "method": "tools/call",
  "params": {
    "_meta": {
      "io.modelcontextprotocol/protocolVersion": "2026-07-28",
      "io.modelcontextprotocol/clientCapabilities": {}
    },
    "name": "proposal_stage",
    "arguments": {
      "proposalId": "first",
      "runId": "assembly",
      "transaction": {
        "apiVersion": "4.0.0-draft.1",
        "projectId": "film",
        "branchId": "main",
        "baseRevision": 0,
        "transactionId": "opening96",
        "description": "Trim linked tail",
        "operations": [
          {
            "op": "clip.trim",
            "sequenceId": "main",
            "clipId": "opening",
            "edge": "tail",
            "to": 96,
            "mode": "place"
          }
        ]
      }
    }
  }
}
```

```json
{
  "jsonrpc": "2.0",
  "id": 7,
  "result": {
    "resultType": "complete",
    "isError": false,
    "content": [
      {
        "type": "text",
        "text": "{\"author\":\"assistant\",\"baseRevision\":0,\"branchId\":\"main\",\"projectId\":\"film\",\"proposalId\":\"first\",\"runId\":\"assembly\",\"status\":\"pending\",\"transactionDigest\":\"f0c6a4db8513c5ca6b39f65cbe0f038e3cb0a70805206888b9f6cdb0fe660c57\"}"
      }
    ],
    "structuredContent": {
      "projectId": "film",
      "branchId": "main",
      "proposalId": "first",
      "author": "assistant",
      "runId": "assembly",
      "baseRevision": 0,
      "transactionDigest": "f0c6a4db8513c5ca6b39f65cbe0f038e3cb0a70805206888b9f6cdb0fe660c57",
      "status": "pending"
    }
  }
}
```

### 6.6 Executable branch-ready storage subset

```sql
PRAGMA foreign_keys=ON;
PRAGMA journal_mode=WAL;
PRAGMA synchronous=FULL;
CREATE TABLE IF NOT EXISTS root(id INTEGER PRIMARY KEY CHECK(id=1), body TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS branches(branch_id TEXT PRIMARY KEY, head_rev INTEGER NOT NULL, base_rev INTEGER NOT NULL, parent_branch TEXT, author TEXT NOT NULL, run_id TEXT, status TEXT NOT NULL CHECK(status IN ('active','merged','abandoned')));
CREATE TABLE IF NOT EXISTS commits(rev INTEGER PRIMARY KEY, branch_id TEXT NOT NULL, parent_rev INTEGER, actor TEXT NOT NULL, run_id TEXT, tx_id TEXT NOT NULL, patches TEXT NOT NULL, ops TEXT NOT NULL, receipt TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS requests(actor TEXT NOT NULL, branch TEXT NOT NULL, tx TEXT NOT NULL, request TEXT NOT NULL, response TEXT NOT NULL, PRIMARY KEY(actor,branch,tx));
CREATE TABLE IF NOT EXISTS proposals(project_id TEXT NOT NULL, branch_id TEXT NOT NULL, id TEXT NOT NULL, author TEXT NOT NULL, run_id TEXT NOT NULL, request TEXT NOT NULL, state TEXT NOT NULL CHECK(state IN ('pending','accepted','rejected')), reviewer TEXT, reason TEXT, receipt TEXT, review_digest TEXT, PRIMARY KEY(project_id,branch_id,id));
CREATE TABLE IF NOT EXISTS notes(namespace TEXT NOT NULL, id TEXT NOT NULL, actor TEXT NOT NULL, rev INTEGER NOT NULL, body TEXT NOT NULL, PRIMARY KEY(namespace,id));
CREATE TABLE IF NOT EXISTS claims(id TEXT PRIMARY KEY, actor TEXT NOT NULL, rev INTEGER NOT NULL, seq TEXT NOT NULL, start_frame INTEGER NOT NULL, end_frame INTEGER NOT NULL, expires_utc INTEGER NOT NULL);
```

## 7. Runtime and build boundaries

```mermaid
flowchart TD
  UI[Timeline and inspector] --> Host[Project session]
  CLI[CLI] --> Host
  MCP[Agent bridge] --> Host
  Host --> Domain[Typed reducer and validation]
  Domain --> Store[Revision store and portable JSON]
  Domain --> Plan[Immutable render plan]
  Plan --> Video[Picture adapter]
  Plan --> Mix[One audio mixer]
  Video --> Viewer[Native viewer]
  Mix --> Device[Audio device clock]
  Video --> Export[Output muxer]
  Mix --> Export
  Host --> Jobs[Job supervisor]
  Jobs --> Candidate[Validated take]
  Candidate --> Host
```

| Workspace path | Implementation boundary |
|---|---|
| apps/desktop, apps/cli, apps/mcp | Thin shell, human/JSON CLI, stdio bridge. Each submits the same intents. |
| crates/ovp-format, ovp-time | Serde DTOs, checked fractions, sample/frame conversion, schema fixtures and migrations. |
| crates/ovp-domain | Pure validation, command reducer, changed paths, interval dependencies. Keep a native-library-free test target. |
| crates/ovp-session, ovp-store | Single writer, grants and authorization, journal, receipts, heads, events and recovery. |
| crates/ovp-media, ovp-plan | Probe, stream identities, proxy mapping, immutable picture/audio plans, content digests. |
| crates/ovp-metal, ovp-mlt, native/ | Primary native VideoToolbox/Metal/wgpu compositor adapter plus optional feature-gated MLT comparator behind versioned C shims. Build one production picture backend. |
| crates/ovp-audio, ovp-color, ovp-viewer | Mixer, source/display transforms, device callback and native surfaces. |
| crates/ovp-jobs, ovp-providers, ovp-plugin, ovp-interchange | Persistent work queues, external clients, restricted workers and adapters. |
| packages/contracts, packages/ui | Generated DTOs, tool schemas, inspector metadata, original editor UI. |
| schemas, fixture, tests, evidence, reviews | Preserve the pack's conformance cases, source trace and selected engine results. |

Use a Cargo workspace and a pinned frontend lockfile. Enable pure format and domain tests on all platforms without native libraries. Link native backends through isolated sys crates. Generate declarations from the pinned headers. A bridge owns one foreign session on one render thread until the upstream guarantees allow a wider lifetime. Use opaque tokens, one matching release function per allocation and status errors across C boundaries. Catch C++ exceptions inside the shim. Expose no raw handle to the agent or WebView. Compile a new immutable graph off the transport thread, then swap at a safe presentation boundary.

Proposed interfaces describe ownership. The method names belong to our adapter.

```rust
trait PictureSession {
    fn capabilities(&self) -> Capabilities;
    fn compile(&mut self, plan: &PicturePlan) -> Result<GraphId, MediaError>;
    fn request(&mut self, graph: GraphId, request: FrameRequest)
        -> Result<FrameTicket, MediaError>;
    fn discard_before(&mut self, generation: u64);
}
trait Session {
    fn validate(&self, actor: &Actor, request: &Transaction) -> Result<Diff, EditError>;
    fn commit(&mut self, actor: &Actor, request: Transaction) -> Result<Receipt, EditError>;
}
```

A frame ticket binds the sequence, revision, frame, generation, pixel format, plane layout, color state, residency and release fence. An export worker pins the entire media manifest and uses a separate graph. On scrub, supersede previous generation requests, keep a short neighborhood warm, cancel obsolete work and suppress late frames. During ordinary playback use the corrected device clock. Without audio use a monotonic clock. Drop late picture frames in preview only, count misses visibly and reduce quality when enabled. Export every required frame exactly once.

## 8. Rendering strategy and evidence

### 8.1 The decision to make first

The explicit FFmpeg float graph is the color reference oracle for the golden dissolve test (`golden/check_dissolve.py`), passing 0 / 18,432 failures on both Linux x86-64 and macOS arm64. MLT 7.30's default exposure + luma recipe failed all 18,432 interior samples (`evidence/linux-mlt-7.30-dissolve.json`), and `libopenshot` is **rejected** for ADR-002 because it requires Qt, converts frame rates to `double`, uses 1-based frame indexing, and risks `QImage` CPU materialization.

Make **FFmpeg (`libavformat`/`libavcodec` + VideoToolbox) decode → small native Metal linear RGBA16F compositor (+ `wgpu` portability check) → VideoToolbox/FFmpeg encode + single Rust audio mixer** the **primary P0 candidate** in `ENG-001`. Keep the initial compositor narrow: transfer decode (`srgb`, `bt1886`, `rec709`), `core.crop`, `core.transform`, `color.exposure`, `core.opacity`, premultiplied linear dissolve, fades, and explicit output transfer encoding. Pinned MLT 7.42 (`placebo`) remains an optional benchmark comparator only if warranted; do not block P0 on wrapping MLT or `libopenshot`. One renderer owns a given job. Mixing timeline engines frame by frame would impose multiple timing and color conventions.

On this Linux x86-64 host, melt 7.30.0 and FFmpeg 7.1.6 produced all required numbered frames for a 320 × 180 silent lossless PNG-in-MOV source. For this fixture only, the source index is floor(sourceIn × fps). MLT receives inclusive out = first + count − 1. The tool exercised both the isolated adapter and the transaction-driven path. All cuts passed exact RGB, count, timestamp, source ID and duration checks. A deliberately late first frame was detected. The local run used `mlt_image_format=rgb` and `pix_fmt=rgb24`. Setting both options to rgb24 preserved timing and frame IDs but changed the RGB bytes on this build. Retain both tests. An FFmpeg trial with passthrough cadence also produced an incorrect decoded count. Metadata alone cannot certify an export.

This does not establish equivalence for nonuniform PTS, differing source rates, compositing, long GOPs, audio, HDR or hardware decoding. Run those tests separately using the exact production build. For a mixed-rate clip the first integer source index is insufficient. Compile the whole source presentation map and compare expected source ID at each output timestamp. If an engine cannot reproduce it, preconform that stream with an explicit sample map and preserve the original reference.

### 8.2 Native display and Apple Silicon

1. Instrument first. Log decoder selection by codec/profile and dimensions, decoded pixel type, color attachments, every conversion and CPU/GPU transfer, command completion, presentation latency, resident memory and dropped frames. Test M3 Max on H.264, HEVC 10-bit and ProRes with hardware enabled and disabled. Report each fallback.
2. **Prototype and compare two Tauri 2 + `CAMetalLayer` hosting modes in `VIEW-001`:**
   - **Underlay mode (preferred if clean):** Place the native `CAMetalLayer` **behind** a transparent `WKWebView` with a transparent CSS cutout over the monitor rectangle. React dropdowns, context menus, popovers, and modals composite naturally over video with zero native z-order clipping while keeping zero-copy Metal presentation.
   - **Front child `NSView` + detached native monitor fallback:** Mount a child `NSView` updated on the main thread (routing overlays natively or avoiding the rect), falling back to a detached native monitor window if embedded synchronization or resize jank fails acceptance.
   Verify resize, scrolling, z-order, input routing, full screen, occlusion, and display changes on both paths.
3. When the chosen decoder exposes compatible CVPixelBuffers, retain the backing resources and CVMetalTexture views through command completion. Use CVMetalTextureCache to view the supported plane formats. Choose per-format range and matrix conversion for bi-planar YUV, keeping linear RGBA16F intermediates where supported. Tag the output surface and match the display transform exactly once. Hand off compatible buffers to VideoToolbox encoding only after synchronization. Where the backend returns CPU images, document the upload explicitly.
4. Start with three frames in flight. Pool surfaces, track GPU fences, limit cache by memory pressure and keep only necessary layers resident. One 3840 × 2160 RGBA16F surface costs about 63.3 MiB before overhead. Unified memory still requires correct lifetimes and bounded queues. Use Instruments and a GPU capture to verify reuse. A hardware decode checkbox cannot prove end-to-end residency.
5. Evaluate wgpu for portable effects on Metal, Vulkan or DX12. External texture import is a version-specific interoperability test. Direct native bridges may be needed. Test Windows D3D11/DXGI and Linux VAAPI/Vulkan sharing independently. Keep a CPU and proxy path for unsupported combinations. A stable render plan never assumes Metal, Vulkan or a specific pointer type.

### 8.3 Color, media and sound

Use one scene evaluation for viewer, review frame and export. Decode using explicit per-stream metadata (`duration`, `startOffset`, `color`) and verify shaders against `golden/check_dissolve.py --transfer-vectors` so `srgb/rgb/full` (`1-13-0`), `bt709/rgb/full` (`1-1-0`), and `bt709/yuv/limited` (`1-1-1`, BT.1886 display view) never silently substitute for one another on macOS QuickTime/ColorSync. Normalize orientation and aspect. Convert into linear-rec709 working space before grading and compositing. Separate color transforms from creative looks. Use a single view transform (`rec709-bt1886` or `srgb`) for the display, and a separate explicit encoding transform with matching NCLC container tags for output. Apply range conversion and dithering once. Gate effect availability by verified precision. A Rec.709 SDR profile can ship independently of wide-gamut grading. Qualify OCIO configs, high-bit-depth transforms and HDR metadata with test ramps before enabling delivery profiles. If libplacebo is used for resizing or tone mapping, explicitly disable any equivalent transform in other layers.

Keep cache identity separate from asset identity. A proxy manifest maps source presentation intervals to proxy presentation intervals, preserving stream, rotation, timing, audio alignment and interpretation. A seek can pick a nearby proxy frame while a verified final render must use the approved original. Indicate proxy-only preview and require a deliberate choice for a proxy export. Invalidate cached ranges by source digest, mapped time, effect implementation parameters, quality, color config, dependent children and engine version. A rename does not invalidate the pixel cache.

Route decoded audio into 48 kHz planar floating-point buffers. Evaluate clip automation, strip processing, gain and pan, then sum to one stereo bus. Define mono equal-power pan using angle (pan+1) × π/4. For the initial stereo balance leave the favored channel untouched and attenuate the opposite channel by cos(abs(pan) × π/2). Verify the Audacity adapter against that definition. Monitor peak and clipping. Apply limiting or loudness normalization only as explicit, visible processing. Use a producer queue for reads and state changes. The device callback cannot block, allocate or touch files. Keep latency and priming compensation in the source map. A resampler is not a pitch-preserving time stretcher. Gate retimed audio until a tested implementation exists.

### 8.4 Delivery

For the first deliverable profiles offer verified lossless test output, a widely playable SDR format where the encoder is available and cleared, a production mezzanine and PCM WAV. Validate profile, dimensions, fps, pixel format, stream layout, compression policy, target color and range. Never accept arbitrary command-line strings. Expand frame ranges to exact sample intervals. Stage temporary output beside the destination. Verify by decoding frame boundaries, counts, timestamps, sample counts after codec delay, color and channel metadata. Publish atomically after flush. A cancellation or failed verification leaves the previous destination intact. Keep a record of project, asset and dependency digests, encoder options and platform. Bit-for-bit identical container output across devices is outside the guarantee.

## 9. AI workflows and the plugin SDK

### 9.1 Script to a reviewable sequence

1. Assign stable scene and shot references. Link the original script and its content hash. Split source analysis by asset and stream. Run local speech recognition or an approved remote service. Preserve timing confidence and edits to text.
2. Build an index of shot intervals, transcript segments, embeddings and annotated frame samples. Search a specific character, object, dialogue line or composition. Each result must offer source frames and playable evidence. A semantic similarity score alone cannot identify an approved take.
3. Have the agent propose an assembly with exact clip references, time ranges, narrative purpose and any unresolved choices. Represent planned footage as a typed placeholder clip and keep true editorial gaps distinct. Ask for a new shot only as a distinct generation request. A request to close a gap never automatically authorizes spending.
4. Generate transactions against a review branch. Check duration, dialogue coverage, locked sections, title safe areas, source handles, peaks and offline media. Sample each cut on both sides. Render a review range when timing or movement matters. Highlight the uncertain scenes and timing choices.
5. The editor can replace one take, shorten another and approve the rest. Compare to main. If the branch head changed, account for those edits before applying. Retain all accepted source assets, captions, original takes and the revision that produced each export.

For a text cut, map word positions back to source time and then every occurrence on the timeline. Show the chosen occurrence. A dialogue-only trim uses exact sample positions. A linked picture trim quantizes to frames with a preview of affected sound. Re-run captions only for touched ranges. For vertical delivery, create a new sequence with the same asset IDs, update dimensions and local transform curves per shot, and reflow captions. Keep the horizontal master available.

### 9.2 Job lifecycle

`schemas/job-intent.schema.json` defines the data and budget boundary. The action-specific adapter additionally validates settings. An amount of zero permits no spend. A missing provider quote is unknown. Use integer millionths of the declared currency, with amount, currency, expiration and input digests bound to authorization. Never treat local transport alone as proof a service is free.

Persist queued → running → succeeded or failed. A cancellation goes through cancel_requested, then cancelled when confirmed. A lost connection or crashed worker can leave an interrupted job. Look up provider state by a durable request ID before retrying. Record external completion separately from local application. A successful job produces a staged artifact. Probe actual bytes, frame count, stream layout, PTS, crop, mask alignment and checksum before registration. Recheck destination revision and selected take. A stale result stays in the take tray. A reroll creates a new derivative, preserving its siblings. Remove temporary files under an explicit cache policy. Keep accepted and historically reachable takes.

Optional workers include whisper.cpp for transcript timing, a segmentation model such as SAM 2 for source-aligned masks, and approved ComfyUI workflows for generated plates. Verify each runtime, weight license, model revision and local device compatibility separately. Input prompts, nodes, model output and downloaded filenames cannot confer permissions. Mask generation stores points, source hash, time mapping, resolution, crop and confidence for later correction. A mask effect requires a corresponding installed package or an approved bake. Do not silently substitute an image filter. Audio cleanup and stems use the isolated workflow in §11.2. Imports of user-provided material retain provenance.

### 9.3 Plugin contract

The included `schemas/plugin.schema.json` is the installation manifest for a macro, effect or provider. Package identity, verified digest, platform, dependencies, declared license, API range and entry component are recorded by the installer. The checked example below declares a host-known preset that emits an ordinary exposure effect.put. No executable is embedded.

```json
{
  "apiVersion": "4.0.0-draft.1",
  "id": "org.ovp.exposure",
  "version": "1.0.0",
  "name": "Exposure preset",
  "license": "Apache-2.0",
  "kind": "macro",
  "permissions": [
    "proposal.write"
  ],
  "entry": {
    "runtime": "declarative",
    "component": "exposurePreset"
  },
  "controls": {
    "stops": {
      "label": "Exposure",
      "type": "slider",
      "unit": "EV",
      "min": -10,
      "max": 10,
      "step": 0.1
    }
  }
}
```

| Kind | Host calls | Output and limits |
|---|---|---|
| Macro | describe → validate settings → propose | A transaction. Host validates scope and head. It cannot write a project directly. |
| Provider | capabilities → quote → submit → poll → cancel or collect | A typed artifact or failure. Network, files and budget remain separate grants. |
| Effect | handshake → configure → process → drain → close | Versioned frame or sample buffers, latency and dependency ranges. Determinism declared and tested. |

For process mode resolve the verified component from the package manifest. Do not invoke a shell. Use a versioned control stream with bounded messages, deadlines, job IDs, cancellation and an explicit shutdown acknowledgment. A frame descriptor includes dimensions, format, plane offsets, strides, length, working space, alpha, frame number and a temporary shared-memory handle with read/write grants. Validate every extent before mapping. Keep raw pointers inside their originating process. Temporal effects declare lookbehind, lookahead, padding convention and seek reset. Recompute dependency ranges through nested sequences and transitions.

For unknown effect parameters require a separate signed or explicitly trusted implementation descriptor with typed value schema, bindings, package hash, supported bit depths, color handling, temporal dependencies, CPU fallback and resource limits. The manifest defines controls. A numerical range and a label alone cannot define the behavior of a visual effect. An unsupported version opens with its opaque data preserved. A crash leaves a diagnostic in preview and fails production preflight. Keep old versions or an explicit migration. Nondeterministic effects require an accepted derivative for reproducible export. OpenFX is a future host adapter with separate ABI, temporal access, vendor and license tests.

## 10. Licensing, release builds and safety

Proposed application license is **GPL-3.0-or-later** targeting **direct signed and notarized macOS distribution** (Mac App Store distribution is incompatible with GPLv3). Publish independently authored interchange specifications, wire contracts, client types and SDK examples under Apache-2.0 only when the project owner confirms the rights. This is a proposed distribution split, not a license grant. Keep extracted GPL application code in appropriately licensed components. Permissive clients should depend on the public protocol, without copying the GPL implementation. Check exact file headers, dependencies and build flags before binary redistribution.

| Dependency | Evidence and release requirement |
|---|---|
| NeuralChroma and Audacity Studio | Both inspected Rust manifests declare GPL-3.0-or-later. Audacity's top-level LICENSE.txt also identifies per-file exceptions. Preserve file provenance. Audit the imported sources and dependencies rather than relabeling entire directories. |
| MLT | Core is LGPL-family. Inspected 7.30 options include GPL modules. Start the minimal baseline with GPL options disabled, enumerate avformat and all dependencies, then add reviewed modules deliberately. Inspect actual loaded binaries. |
| libopenshot | v1.3.0 README declares LGPL-3.0-or-later. Check OpenShotAudio, Qt selection, OpenMP, Vulkan and other feature-specific libraries. |
| FFmpeg | Default LGPL-2.1-or-later with optional GPL or version-specific builds. Exclude nonfree configurations from redistribution, preserve configure output and review encoder dependencies separately. |
| OTIO and OpenColorIO | Apache-2.0 and BSD-3-Clause respectively. Retain notices and check adapter, LUT and config licenses. |
| libplacebo | Inspected Meson build declares LGPL 2.1 or later. Review the selected graphics and shader dependencies in the actual build. |
| Blender | Its COPYING file points to the GNU GPL. An external user installation is the first integration option. Review obligations before bundling binaries, scripts or templates. |
| Effect and model providers | Review plugin, SDK, runtime, node, weights and output terms individually. A plugin boundary alone does not decide license compatibility. |

Capture commit, archive digest, compiler, CMake/Meson flags, effective runtime module list and license for each architecture. Generate an SPDX or CycloneDX inventory. Reject unexpected nonfree flags or unreviewed binary dependencies. Provide required license text, notices, corresponding source and build or relinking materials. Codec patent questions and app store terms require distribution-specific review. Sign and notarize direct Mac builds, sign Windows installers and verify update packages. Maintain a clean-machine offline install and export smoke test. This is an engineering release checklist. Legal clearance remains open.

Untrusted media, plugin code and external processes get explicit resource bounds. Separate decoder and worker privileges where available. Verify package paths, archive bounds, destination identity and content after redirects. No automatic script execution in imported projects. Keep application permissions out of media and generated text. Use a credential store, scope tokens to the session and redact media paths, secrets and private prompts from diagnostics. Test crash paths, full disks and recovery before deleting cache entries. Pressure relief discards regenerable data first.

## 11. Source review of NeuralChroma and Audacity Studio

The audit used read-only GitHub access. I inspected selected files and functions at the two commits below. The accompanying file inventory records paths, Git blob IDs and immutable URLs. No source was copied into the editor, no changes were pushed, and the two applications were not built here. Each extraction below is a proposal.

| Application | Snapshot | What matters for this editor |
|---|---|---|
| NeuralChroma | [22bbb5a2](https://github.com/TheMarco/NeuralChroma/tree/22bbb5a20c04aa1759e91bf9fdb2b0eabe1eef29/modernization/desktop), desktop manifests 1.5.3 | Tauri 2, React 19, TypeScript, Rust 2021, Vitest, OS keyring backends. Both desktop manifests declare GPL-3.0-or-later. |
| Audacity Studio | [611369c5](https://github.com/TheMarco/Audacity-Studio/tree/611369c5a250a241319c8824aeb285368db9f59b), desktop 0.4.3 and separate native Mac code | The desktop route uses Rust, CPAL and Tauri. The Mac route has a C audio API, a C++ engine and SwiftUI/Metal. Treat them as separate integration targets. |

### 11.1 NeuralChroma

All paths below start at `modernization/desktop/`. Reuse through a small extracted module with tests or a versioned file/tool exchange. Do not link the entire desktop crate into the video host. That would bring along document state and image-specific behavior.

| Source evidence | Proposed use | Acceptance test |
|---|---|---|
| [mcp.rs §82](https://github.com/TheMarco/NeuralChroma/blob/22bbb5a20c04aa1759e91bf9fdb2b0eabe1eef29/modernization/desktop/src-tauri/src/mcp.rs#L82-L110), [§1654](https://github.com/TheMarco/NeuralChroma/blob/22bbb5a20c04aa1759e91bf9fdb2b0eabe1eef29/modernization/desktop/src-tauri/src/mcp.rs#L1654-L1675) | `McpServerConfig` and `connect_and_list_tools` cover HTTP/stdio configuration, sanitized discovery and caching. Map connection ID, labels, transport choice and timeout into an application profile. Keep the negotiated MCP wire path behind one SDK adapter. | Connect a mock server, change its tool schema and disconnect it. A previous grant must never authorize an unrelated new tool. |
| [mcp.rs §1063](https://github.com/TheMarco/NeuralChroma/blob/22bbb5a20c04aa1759e91bf9fdb2b0eabe1eef29/modernization/desktop/src-tauri/src/mcp.rs#L1063-L1084), [mcp_auth.rs](https://github.com/TheMarco/NeuralChroma/blob/22bbb5a20c04aa1759e91bf9fdb2b0eabe1eef29/modernization/desktop/src-tauri/src/mcp_auth.rs#L663-L756), [quick connect](https://github.com/TheMarco/NeuralChroma/blob/22bbb5a20c04aa1759e91bf9fdb2b0eabe1eef29/modernization/desktop/src-tauri/src/mcp_auth.rs#L882-L944) | Review and extract the keyring boundary, OAuth refresh, approved import and quick-connect parsing. Use different service/account namespaces per application. Permit a deliberate profile export containing no credentials. | With the keychain locked, the connector displays a retry action. Local editing and export keep working. Serialized project, logs and clipboard contain no secrets. |
| [agent_server.rs §605](https://github.com/TheMarco/NeuralChroma/blob/22bbb5a20c04aa1759e91bf9fdb2b0eabe1eef29/modernization/desktop/src-tauri/src/agent_server.rs#L605-L630), [§837](https://github.com/TheMarco/NeuralChroma/blob/22bbb5a20c04aa1759e91bf9fdb2b0eabe1eef29/modernization/desktop/src-tauri/src/agent_server.rs#L837-L855), [tool list](https://github.com/TheMarco/NeuralChroma/blob/22bbb5a20c04aa1759e91bf9fdb2b0eabe1eef29/modernization/desktop/src-tauri/src/agent_server.rs#L1779-L1884), [bridge](https://github.com/TheMarco/NeuralChroma/blob/22bbb5a20c04aa1759e91bf9fdb2b0eabe1eef29/modernization/desktop/src-tauri/src/agent_server.rs#L2372-L2390) | Adapt the compact scene graph and annotated marks into a view of time ranges, explicit IDs and frame samples. Extract `compute_visual_diff` only after decoupling the vision cancellation callback. Its RGBA comparison suits review thumbnails. Color acceptance needs independent native-precision comparisons. | A mark resolves only within the same revision and sample set. A human moves a clip during review, so the old annotation must identify its historical frame. |
| [worker.rs](https://github.com/TheMarco/NeuralChroma/blob/22bbb5a20c04aa1759e91bf9fdb2b0eabe1eef29/modernization/desktop/src-tauri/src/worker.rs#L155-L249) and [failure tests](https://github.com/TheMarco/NeuralChroma/blob/22bbb5a20c04aa1759e91bf9fdb2b0eabe1eef29/modernization/desktop/src-tauri/src/worker.rs#L1700-L1760) | Extract staging, cancellation and exclusive publication behavior. Substitute a project revision and export ID for the image document guard. | Cancel during output publication, race an existing destination and restart a worker. The previous good master survives. |
| [mcp.rs §237](https://github.com/TheMarco/NeuralChroma/blob/22bbb5a20c04aa1759e91bf9fdb2b0eabe1eef29/modernization/desktop/src-tauri/src/mcp.rs#L237-L263), [poll ownership](https://github.com/TheMarco/NeuralChroma/blob/22bbb5a20c04aa1759e91bf9fdb2b0eabe1eef29/modernization/desktop/src-tauri/src/mcp.rs#L2869-L2900) | Use captured context and output ownership to model long jobs. Replace the image selection with a sequence, clip, source hash, time range and revision. | A late response to take A while take B is selected becomes a candidate for A. No automatic replacement. |
| [mcpIntelligence.ts §325](https://github.com/TheMarco/NeuralChroma/blob/22bbb5a20c04aa1759e91bf9fdb2b0eabe1eef29/modernization/desktop/src/utils/mcpIntelligence.ts#L325-L356) and [§989](https://github.com/TheMarco/NeuralChroma/blob/22bbb5a20c04aa1759e91bf9fdb2b0eabe1eef29/modernization/desktop/src/utils/mcpIntelligence.ts#L989-L1013) | Reuse cost presentation and the chain editor concept. Image input names and layer output modes are specific to stills. Add typed video, audio, still, mask and transcript ports. Treat cost heuristics as hints. A local endpoint can relay to a paid service. | Missing price stays unknown. A quoted maximum applies only to its exact request. Changing duration invalidates the quote. |
| [protocol.ts §2507](https://github.com/TheMarco/NeuralChroma/blob/22bbb5a20c04aa1759e91bf9fdb2b0eabe1eef29/modernization/desktop/src/protocol.ts#L2507-L2539), [lib.rs §662](https://github.com/TheMarco/NeuralChroma/blob/22bbb5a20c04aa1759e91bf9fdb2b0eabe1eef29/modernization/desktop/src-tauri/src/lib.rs#L662-L697), [safeKernel.ts](https://github.com/TheMarco/NeuralChroma/blob/22bbb5a20c04aa1759e91bf9fdb2b0eabe1eef29/modernization/desktop/src/utils/safeKernel.ts#L464-L480) and [tests](https://github.com/TheMarco/NeuralChroma/blob/22bbb5a20c04aa1759e91bf9fdb2b0eabe1eef29/modernization/desktop/src/__tests__/v130.ecosystem_and_dx.test.ts#L13-L83) | Extract typed sliders, toggles, color and choice widgets with coercion tests. The current manifest distinguishes pixel kernels, action pipelines and presets. Translate compatible parameter metadata. Leave kernel execution and temporal effects to the video SDK. | Unsupported kernels are identified by type and implementation version. A translated control generates the same parameter value as its API call. |

**First connected workflow.** In OVP select one frame, save its revision, decoded frame index, working-to-display transform, resolution and input digest. Discover live tools and send a bounded approved image using `neuralchroma_add_image_layer` to a separate document. Verify the active document before each operation. Use `neuralchroma_export_preview` for review. The tool description promises a canvas preview. A production matte or final plate must come through a verified full-resolution, alpha-aware export with known color metadata. When that capability is unavailable, use an explicit file return. Insert the new asset on a separate video track with a finite duration. Store the still source frame and source hash. A one-frame retouch never silently changes the remaining frames.

### 11.2 Audacity Studio

| Source evidence | Proposed use | Required adaptation |
|---|---|---|
| [desktop manifest](https://github.com/TheMarco/Audacity-Studio/blob/611369c5a250a241319c8824aeb285368db9f59b/desktop/src-tauri/Cargo.toml#L1-L35), [audio/mod.rs](https://github.com/TheMarco/Audacity-Studio/blob/611369c5a250a241319c8824aeb285368db9f59b/desktop/src-tauri/src/audio/mod.rs#L28-L47), [feed and callback](https://github.com/TheMarco/Audacity-Studio/blob/611369c5a250a241319c8824aeb285368db9f59b/desktop/src-tauri/src/audio/mod.rs#L231-L319) | Start with the 48 kHz `Plan`, CPAL device path and `Ahead::prepare` queue feeding `Output::callback`. The code distinguishes memory and I/O feeds. | Drive the program clock from played samples corrected for device latency. Seek resets generation, ring and converter. A dry queue flags an underrun and emits monitor silence. Record it in diagnostics. Export cannot hide dropped audio. |
| [audio/mix.rs §17](https://github.com/TheMarco/Audacity-Studio/blob/611369c5a250a241319c8824aeb285368db9f59b/desktop/src-tauri/src/audio/mix.rs#L16-L62), [control](https://github.com/TheMarco/Audacity-Studio/blob/611369c5a250a241319c8824aeb285368db9f59b/desktop/src-tauri/src/audio/mix.rs#L93-L112), [mixer](https://github.com/TheMarco/Audacity-Studio/blob/611369c5a250a241319c8824aeb285368db9f59b/desktop/src-tauri/src/audio/mix.rs#L258-L366) | Extract `Mixer` plus source-reader interface, strip controls and deterministic tests into a GPL-compatible Rust crate shared by monitor and bounce if the comparison passes. | Each strip owns its channel source handles. A single OVP audio track can reference many assets. Compile source voices separately, then process the logical track bus once. The inspected control accepts −60 to +12 dB and curves have endpoint, count and level constraints. OVP can express a wider range. Extend the adapter or reject it explicitly. |
| [audio/resample.rs](https://github.com/TheMarco/Audacity-Studio/blob/611369c5a250a241319c8824aeb285368db9f59b/desktop/src-tauri/src/audio/resample.rs#L8-L124) and [bounce.rs](https://github.com/TheMarco/Audacity-Studio/blob/611369c5a250a241319c8824aeb285368db9f59b/desktop/src-tauri/src/audio/bounce.rs#L14-L41) | Port converter tests for pitch, phase and aliasing. Bounce supports 16/24/32-bit output and writes an IEEE float tag for 32-bit WAV. | Its rounding for whole-file conversion differs from absolute boundary subtraction. Cut at 48 kHz first. The RIFF writer rejects large files. Use a streaming muxer or RF64 with a verified reader for long masters. |
| [engine.rs](https://github.com/TheMarco/Audacity-Studio/blob/611369c5a250a241319c8824aeb285368db9f59b/desktop/src-tauri/src/engine.rs#L38-L123), [stems.rs](https://github.com/TheMarco/Audacity-Studio/blob/611369c5a250a241319c8824aeb285368db9f59b/desktop/src-tauri/src/stems.rs#L227-L296), [document.rs](https://github.com/TheMarco/Audacity-Studio/blob/611369c5a250a241319c8824aeb285368db9f59b/desktop/src-tauri/src/document.rs#L19-L47) | Reuse isolated job directory and partial I/O patterns. The engine job checks input sizes, including two parts for denoise. Stems expose begin/write/start/poll/read/end operations. | Implement streaming input and cancellation. Retain channel labels, sample counts and original start time for every returned stem. Verify final output before publishing. |
| [C ABI](https://github.com/TheMarco/Audacity-Studio/blob/611369c5a250a241319c8824aeb285368db9f59b/swiftui/engine/include/audacity_engine.h#L317-L353), [targeted effect](https://github.com/TheMarco/Audacity-Studio/blob/611369c5a250a241319c8824aeb285368db9f59b/swiftui/engine/src/engine_effects.cpp#L1254-L1325), [WAV export](https://github.com/TheMarco/Audacity-Studio/blob/611369c5a250a241319c8824aeb285368db9f59b/swiftui/engine/src/engine_core.cpp#L1875-L1894) | A dedicated helper can import approved samples into a fresh project, choose the target track, capture a noise profile, apply a supported effect, and call `au_export_audio_ex` with format WAV and float32 enabled. The header also declares clipping and loudness analysis. | The effect code accesses shared EngineState under its API mutex. Run one scratch session per helper process. Query installed effects/parameters. Treat targeted effects as destructive inside that disposable session. Test sample count, latency and channel order before accepting results. |
| [engine build](https://github.com/TheMarco/Audacity-Studio/blob/611369c5a250a241319c8824aeb285368db9f59b/swiftui/engine/CMakeLists.txt#L263-L291), [waveform.cpp](https://github.com/TheMarco/Audacity-Studio/blob/611369c5a250a241319c8824aeb285368db9f59b/swiftui/engine/src/engine_waveform.cpp#L160-L175), [Metal shaders](https://github.com/TheMarco/Audacity-Studio/blob/611369c5a250a241319c8824aeb285368db9f59b/swiftui/app/Sources/AudacityStudio/Shaders/AudioShaders.metal#L12-L58) | Reuse the peak/RMS representation and rendering tests. Study the peak and spectrogram fragment shaders for a native timeline overlay. | The C++ target pulls in engine dependencies. Compile it separately. Return multiresolution waveform tiles to the timeline. Keep the native picture surface independent. |
| [desktop/ui/mcp.js](https://github.com/TheMarco/Audacity-Studio/blob/611369c5a250a241319c8824aeb285368db9f59b/desktop/ui/mcp.js#L1-L34), [main.rs](https://github.com/TheMarco/Audacity-Studio/blob/611369c5a250a241319c8824aeb285368db9f59b/desktop/src-tauri/src/main.rs#L53-L84), [connection guide](https://github.com/TheMarco/Audacity-Studio/blob/611369c5a250a241319c8824aeb285368db9f59b/desktop/README.md#L103-L118) | Discover `studio_state`, `studio_mix_peak`, `studio_mix` and other tools at runtime. Desktop Preview starts its assistant connection with `--mcp`. | Track numbers are one-based and positions use seconds. Refresh identity after every reorder. The desktop guide reserves file selection, saving and export for the user. Automatic WAV returns require the separate helper or an explicitly implemented future tool. Check native Mac Agent Hub independently. |

**Recommended first extraction.** Compare two backend outputs with the same decoded source blocks, track gain, pan, fade and initial phase. One uses the selected engine's audio path, one uses the extracted Rust mixer. Pick one author for the delivered PCM. If the Rust mixer wins, mute all backend audio at graph construction, keep native preview and export reading the same mix function, and mux only once. Never run a second independent monitor clock.

**Exact round trip.** Freeze a dry source span and optional processing handles in 48 kHz samples. Record the requested input and payload hashes through `schemas/handoff.schema.json`. A 96-frame segment starting at zero at 24000/1001 spans 192,192 samples. Supply a clean scratch copy including handles. Measure algorithmic delay, compensate and discard handles exactly once. Require the returned dry extent, sample rate, channel layout and finite samples. On a mismatch, show the difference and retain the take for manual conform. Create a derived asset with parent hash and recipe. Commit `asset.add` and `clip.replace` with new sourceIn zero in one reviewed transaction. The old take remains reachable through history. No automatic ripple. If the source was retimed, print the agreed post-retime input first and use a new unit-speed clip or decline the replacement.

### 11.3 Extraction gates

First extract a device-independent read-ahead and mixing experiment plus the provider profile, inspector controls and staging tests. Keep UI dependencies out of the extracted Rust DSP crate. Pin the source commit and carry original headers and notices forward. Build and run tests independently of either application's full shell. Confirm stable outputs on a long timeline with discontiguous sources and nested edits. Maintain an adapter in each application before promoting the code to a common package. Pin each consumer separately so a release does not silently alter a film's rendering.

## 12. Source-level engine decisions and media probes

The evidence directory records immutable source URLs and blob IDs. The release used in a local test and a newer upstream reference are separate baselines. Confirm the packaged binaries expose each service before advertising it.

### 12.1 MLT (optional comparator)

The [framework guide](https://www.mltframework.org/docs/framework/) describes producers, consumers, services and their composition. Construct the sequence with producers cut to source ranges, playlists containing explicit blanks, a multitrack/tractor graph, compositing and one consumer for the requested job. Tag each node with the OVP ID in adapter-owned metadata. Populate the profile before creating producers. Inspect the service registry at startup and record missing services separately from asset errors.

| Source | Consequence |
|---|---|
| [MLT 7.30 producer](https://github.com/mltframework/mlt/blob/v7.30.0/src/framework/mlt_producer.c#L568-L578) and [newer implementation](https://github.com/mltframework/mlt/blob/e414c537e33b979a705c2df06e611e7b28dd9d10/src/framework/mlt_producer.c#L642-L645) | `mlt_producer_get_playtime` counts both endpoints. OVP [23,119) maps to in 23, out 118. Check both a one-frame asset and the last legal source frame. |
| [Build options](https://github.com/mltframework/mlt/blob/v7.30.0/CMakeLists.txt#L10-L45) | The 7.30 tree has GPL, GPL3 and individual module options. Audit the effective CMake cache, installed service directory and loaded service list. A Tauri app may still pull in Qt through a module. |
| [Newer placebo module](https://github.com/mltframework/mlt/blob/e414c537e33b979a705c2df06e611e7b28dd9d10/src/modules/placebo/CMakeLists.txt#L1-L55) | Requires a compatible libplacebo build. The inspected check asks for at least 5.229 and the target includes Vulkan publication and device code. The actual graphics features depend on that build. |
| [VideoToolbox import and return](https://github.com/mltframework/mlt/blob/e414c537e33b979a705c2df06e611e7b28dd9d10/src/modules/avformat/videotoolbox_vulkan.h#L37-L58) and [consumer setup](https://github.com/mltframework/mlt/blob/e414c537e33b979a705c2df06e611e7b28dd9d10/src/modules/avformat/consumer_avformat.c#L375-L404) | The Apple path can import a VideoToolbox picture and copy a Vulkan frame back to a pixel buffer. Vulkan input to this encoder path checks for the shared placebo device and VK_EXT_metal_objects. Probe both. Include the transfer in performance measures. |
| [Metal display contract](https://github.com/mltframework/mlt/blob/e414c537e33b979a705c2df06e611e7b28dd9d10/src/framework/mlt_vulkan_metal.h#L28-L55) | Look up `metal_display` on the `placebo.vulkan` property and `avformat.vulkan_metal` on global properties. Check sizes and function pointers at runtime. The display render returns reusable half-float scRGB with crop and rotation already applied. Serialize rendering and the following read on one owner. The pixel buffer returned by `image_to_pixbuf` is retained. The consumer releases it after GPU work completes. |
| [Hardware transfer](https://github.com/mltframework/mlt/blob/e414c537e33b979a705c2df06e611e7b28dd9d10/src/modules/avformat/producer_avformat.c#L3193-L3210) | A transfer into a software frame exists. Count this fallback per clip and per effect boundary. Never treat a hardware decoder as proof of an all-GPU timeline. |

**Mac experiment.** Create a single clip and request the Vulkan image path. Resolve the two runtime API tables and verify struct sizes against the pinned headers. On the render-owner thread call render, copy the display image into a retained pixel buffer before allowing reuse, then enqueue it for Metal. If either call fails, preserve the last good frame and log the exact fallback. Match the supplied scRGB surface to the monitor transform. Avoid applying crop, rotation or view transforms twice. Inject 100 rapid seeks and a monitor resize while Metal commands remain in flight. Check stale generations, memory growth and buffer lifetime. This source path is a reason to benchmark the newer build before authoring a custom Metal compositor. It is not established by the 7.30 Linux result.

### 12.2 libopenshot (rejected for ADR-002)

| Source at v1.3.0 | Consequence |
|---|---|
| [Timeline.cpp](https://github.com/OpenShot/libopenshot/blob/v1.3.0/src/Timeline.cpp#L626-L648) and [frame request](https://github.com/OpenShot/libopenshot/blob/v1.3.0/src/Timeline.cpp#L1077-L1092) | The first valid request is one. Map output index f to GetFrame(f+1). The time routine converts a fraction to a floating rate. Keep OVP rational arithmetic outside this boundary and test long-duration mapping. Reapplying the mapper clears cache. Do so on a replacement graph. |
| [Build graph](https://github.com/OpenShot/libopenshot/blob/v1.3.0/src/CMakeLists.txt#L385-L479) | Qt components are required for this library build. GPU mode adds avfilter, Vulkan implementation files and Objective-C++ Apple sources with Metal, CoreVideo, IOSurface and OpenGL dependencies. Check OpenShotAudio discovery at line 252 and OpenMP at 572. Capture the resolved package set in the build evidence. |
| [FFmpegReader.cpp](https://github.com/OpenShot/libopenshot/blob/v1.3.0/src/FFmpegReader.cpp#L2025-L2042) | A guarded path keeps supported Vulkan and Apple VideoToolbox decoded frames. Another path calls hardware-to-software transfer. Measure actual frame residency. |
| [MacVulkanInterop.mm](https://github.com/OpenShot/libopenshot/blob/v1.3.0/src/MacVulkanInterop.mm#L143-L188) | Import requires IOSurface backing and the Vulkan Metal-object bridge. The code creates Metal texture views with a texture cache and includes an RGBA view path. Check device compatibility, supported formats and synchronization on macOS. |
| [Frame.cpp](https://github.com/OpenShot/libopenshot/blob/v1.3.0/src/Frame.cpp#L908-L924) and [Mac presenter](https://github.com/OpenShot/libopenshot/blob/v1.3.0/src/Qt/VulkanOpenGLPresenterMac.mm#L69-L97) | Calling GetImage can materialize deferred GPU content into a mutable QImage. Keep it out of the playback hot path. The existing presenter is Qt-specific. Prove a supported route to the native monitor or report the CPU cost. |

Prototype a small C++ shim only if re-evaluating `libopenshot` post-v0.1; V4 rejects it for P0 because mandatory Qt, `double` frame-rate conversion, 1-based indexing and `QImage` materialization conflict with OVP's Tauri + exact-rational-time architecture. Source review established these constraints without requiring a local binary.

### 12.3 FFmpeg, OTIO, Blender, OCIO and libplacebo

| Component and primary evidence | Adopt | Integration limit |
|---|---|---|
| [FFmpeg VideoToolbox hardware context](https://github.com/FFmpeg/FFmpeg/blob/be264a6faeff209d9492a767c0969e88e78baa40/libavutil/hwcontext_videotoolbox.c#L680-L726) and [surface allocation](https://github.com/FFmpeg/FFmpeg/blob/be264a6faeff209d9492a767c0969e88e78baa40/libavutil/hwcontext_videotoolbox.c#L210-L225) | Use ffprobe to characterize input, libavformat/codec for controlled ingest, proxies and reference output. The inspected hardware implementation associates a pixel buffer with a hardware frame and provides a CPU map path. | Retain the AVFrame through the consumer lifetime, respect plane strides and attachments. Do not reach into an arbitrary frame as if it were a VideoToolbox pixel buffer. Avoid a second simultaneous decode in the host. |
| [OpenTimelineIO track ranges](https://github.com/AcademySoftwareFoundation/OpenTimelineIO/blob/8d601ce3c8591942306ffb65d46acddec9c6fb7b/src/opentimelineio/track.cpp#L65-L92) and [time representation](https://github.com/AcademySoftwareFoundation/OpenTimelineIO/blob/8d601ce3c8591942306ffb65d46acddec9c6fb7b/src/opentime/rationalTime.h#L400-L409) | OTIO tracks and transitions are useful editorial interchange. Overlapping children do not advance ordinary track placement, and transition placement involves in_offset. | Storage of value and rate uses doubles. Preserve exact numerator/denominator and OVP metadata where supported. Quantify import rounding and never equate an effect tag with a renderer. |
| [Blender command handling](https://github.com/blender/blender/blob/198e0f583f3b55feb315929cad67cc8ce539c6b3/source/creator/creator_args.cc#L867-L884) | Run an approved composition as a separate background process. Set startup/auto-execution policy first, load the file, set output format and destination, then request frames. | Argument order matters. A render may execute before later flags. Use a fresh output directory and inspect frame numbers, alpha, view transform and completeness before accepting a new derivative. |
| [OpenColorIO processor API](https://github.com/AcademySoftwareFoundation/OpenColorIO/blob/3bbdb9a5771cd6003a5fc0224a8c4564351b93db/include/OpenColorIO/OpenColorIO.h#L1622-L1655), [GPU processor](https://github.com/AcademySoftwareFoundation/OpenColorIO/blob/3bbdb9a5771cd6003a5fc0224a8c4564351b93db/include/OpenColorIO/OpenColorIO.h#L2949-L2961) and [shader extraction](https://github.com/AcademySoftwareFoundation/OpenColorIO/blob/3bbdb9a5771cd6003a5fc0224a8c4564351b93db/include/OpenColorIO/OpenColorIO.h#L3110-L3122) | Establish a CPU reference using the named source and destination processors. Cache processor and shader data by immutable configuration and display/view identity. | A GPU shader description also needs uniforms, textures and compatible execution. Validate against reference patches before enabling Metal or WGSL integration. |
| [libplacebo render parameters](https://github.com/haasn/libplacebo/blob/aaafef9d3f42daadb89511a04a83f6355443abae/src/include/libplacebo/renderer.h#L145-L216), [single frame](https://github.com/haasn/libplacebo/blob/aaafef9d3f42daadb89511a04a83f6355443abae/src/include/libplacebo/renderer.h#L780-L797) and [mixed frames](https://github.com/haasn/libplacebo/blob/aaafef9d3f42daadb89511a04a83f6355443abae/src/include/libplacebo/renderer.h#L897-L917) | Candidate for resampling, mapping and dithering through selected MLT services first. Use single-frame rendering when OVP has already selected the frame. | Temporal mixing can change sampling. Do not perform a second frame interpolation or independently tone-map OCIO-managed output. Verify bundled drivers and backends. |

### 12.4 Interchange that exposes losses

Map OVP sequences to OTIO timelines or nested stacks. Emit tracks in bottom-to-top order. Sort clips by nominal start and insert explicit gaps. Map transition before/after to in/out offsets around the shared edit, then verify using the adapter's reported range. Store source trim at the original rate and media references separately. Carry OVP IDs, exact rational fields and optional metadata in a namespace on round trip. Map a supported constant speed only when its semantic direction and timing are verified. Unsupported retimes, text styling, masks, color transforms and plugins each produce a loss item containing object ID, range, target adapter/version, disposition and reason. Support direct transfer, quantified approximation, approved bake, preservation-only metadata or omission. Show this report before export. Allow a reference render and sidecars alongside the cut.

Validate a second import back to OVP, compare all supported fields and verify that the target application actually displays correct timing. Test FCPXML, AAF and EDL as distinct adapters. An OTIO round trip alone cannot qualify those commercial workflows. Never overwrite the source document during interchange.

### 12.5 Benchmark decision

Build the same fixture on M3 Max and a constrained-memory Apple Silicon laptop. Repeat on Windows x64 and Linux before claiming parity. Include source hashes, machine and OS, commit and flags, driver, codec profiles, selected modules, cold/warm status and sample count. Test numbered fractional footage, a variable-rate phone capture, long GOP, alpha, three 4K layers, an effect and transition on a cut, two 48 kHz tracks, 60-minute drift, cancellation and a two-hour soak. For each workload collect 5 cold and 20 warm runs, 100 deterministic seeks, p50/p95 latency, throughput, deadline misses, CPU/GPU memory, surface copies, device underruns and artifact correctness.

Discard any candidate for a feature it cannot represent correctly. Score the remaining implementations against identical gates covering frame and audio accuracy, release licensing and recoverability. Prioritize p95 seek and playback misses on the target Mac, then memory, packaging and integration burden. Switch primary backend only when another candidate demonstrably improves a named user workload while satisfying all release requirements. Save the result in ADR-002 with a reproducible command. No aggregate “professional editor score” is implied.

### 12.6 Release and protocol checks · 24 December 2026

#### Media build evidence

The [MLT releases page](https://github.com/mltframework/mlt/releases) identifies 7.42.0 as the latest release observed during this review. The [7.36.0 announcement](https://www.mltframework.org/blog/v7.36.0_released/) adds Vulkan hardware acceleration for the avformat producer. The [7.42.0 announcement](https://www.mltframework.org/blog/v7.42.0_released/) adds the placebo module. Neither feature can be inferred from the installed 7.30.0 test. The [pinned Metal header](https://github.com/mltframework/mlt/blob/e414c537e33b979a705c2df06e611e7b28dd9d10/src/framework/mlt_vulkan_metal.h) is evidence for that exact implementation. Treat this as a private, version-sensitive integration. Do not assume public ABI stability or availability in a released binary. Test exported services, device sharing, lifetime and fallback independently on the shipped build.

#### Per-request identity and pairing

Target the [MCP 2026-07-28 base protocol](https://modelcontextprotocol.io/specification/2026-07-28/basic), [versioning](https://modelcontextprotocol.io/specification/2026-07-28/basic/versioning) and [tool contracts](https://modelcontextprotocol.io/specification/2026-07-28/server/tools). Include the protocol version and client capabilities on each request and resultType on completed results. A legacy 2025-11-25 adapter may implement its own handshake. Never mix the two envelope formats. Protocol metadata and client names convey no authority.

The owner initiates pairing in the desktop UI. Show local client identity, target project, requested capabilities and expiry. Require matching confirmation of a single-use challenge in the trusted client and desktop. Store an opaque revocable grant in OS credential storage. A local stdio bridge must resolve a verified per-request grant in a trusted adapter outside the model's arguments, then present a credential on each request to the host over authenticated local IPC. Neither process ID, reused pipe, socket, project contents nor previous successful request establishes the principal. Refuse unpaired requests. Scope author, project, branch, audience, action, time and budget. Invalidate on revoke, expiry and reimport. Do not send credentials in prompts, ordinary tool arguments, project JSON, receipts or logs. Test two interleaved actors, reconnect and revocation. If using HTTP adopt the negotiated [MCP authorization profile](https://modelcontextprotocol.io/specification/2026-07-28/basic/authorization) and validate audience per request. The desktop defaults to no HTTP listener.

#### Storage and digest sources

[SQLite WAL documentation](https://sqlite.org/wal.html) describes the shared-memory constraint for WAL. Local app data is a product decision that also isolates history from removable and synced folders. [RFC 8785](https://www.rfc-editor.org/rfc/rfc8785) defines JSON canonicalization. Require independent conformance checks before promoting the Python subset to a cross-platform compatibility guarantee.

### 12.7 Two-layer picture test and SDR transfer vectors

**Decision.** A naive switch to MLT 7.30.0's exposure filter and luma transition failed all 18,432 pixels on the recorded Linux build (preserved in `evidence/linux-mlt-7.30-dissolve.json`). The explicit FFmpeg float filter graph passes 0 / 18,432 failures on both Linux x86-64 and macOS arm64 and is the reference oracle for the `srgb/rgb/full` dissolve scene.

#### Reproduce

From the kit root, use Python 3.12, `ffmpeg`, and `ffprobe` (plus optional `melt` if re-probing MLT). No downloaded media or third-party Python packages are required.

```sh
python3 -B golden/check_dissolve.py
python3 -B golden/check_dissolve.py --transfer-vectors
python3 -B golden/check_dissolve.py --require both
```

The first command runs the FFmpeg reference probe (and MLT if installed). The second emits exact 8-bit SDR transfer vectors (`srgb`, `rec709-scene`, `bt1886`) showing up to 26 code values of divergence at `linear=0.01` (`11` vs `37`) and 21 code values at mid-gray `linear=0.18` (`104` vs `125`). The third gates both FFmpeg and MLT and exits 1 when MLT fails or is absent.

#### Scene and scoring

Generate two original 128 × 32 straight RGBA cards. Each has four 32-pixel stripes, held for eight frames at 24 fps. The input arrays in results.json are ordered left to right. The first pair is opaque. Both have partial alpha in the second. The third and fourth hide saturated RGB under zero alpha on opposite sides. Transparent colors must never contaminate the visible result. Use the fixture's declared full-range sRGB transfer with Rec.709 primaries for both input and output, regardless of container tag defaults. These are synthetic test assumptions.

Use a dissolve spanning all eight frames, with the boundary at 4 and four frames of handles on each side. For each channel of the two inputs, apply the sRGB inverse transfer in full precision. Apply +1 EV to A and zero EV to B. Use linear-light working values and associate each layer with its own alpha. No opaque background layer is present.

```text
w             = (i + 0.5) / 8      where i is 0 through 7
alpha         = (1-w) * alphaA + w * alphaB
color         = (1-w) * alphaA * 2 * linear(A) + w * alphaB * linear(B)
straightRGB   = sRGB(color / alpha) if alpha > 0, otherwise zero
output        = round_half_up(255 * clamp(straightRGB, alpha))
```

The scalar Python calculation produces a distinct RGBA answer per frame and stripe. Verify input bytes, dimensions, decoded count and exact PTS i/24. Inspect the central 24 × 24 pixels of every stripe to avoid edge effects. Any RGBA channel more than one 8-bit code from expected fails that pixel. One failed pixel rejects the candidate. The reported SHA-256 covers the entire decoded output, including excluded borders, for comparison between runs. It is descriptive. The oracle uses channel errors rather than a whole-image digest for acceptance.

| Installed path on Linux x86-64 | Frames | Pixels outside tolerance | Maximum absolute errors R, G, B, A |
|---|---:|---:|---|
| FFmpeg 7.1.6, gbrapf32le, explicit geq and blend expressions | 8 | 0 / 18,432 | 0, 0, 0, 1 |
| melt 7.30.0, avfilter.exposure on A and luma between tracks | 8 | 18,432 / 18,432 | 200, 133, 150, 191 |

The MLT result at (4, 4) on frame zero is [44, 153, 255, 255]. The reference expects [75, 116, 189, 255]. The combined probe cannot attribute the difference to one stage. The scripts decode both outputs using FFmpeg. The MLT recipe itself also uses libavfilter. Treat the paths as different adapter configurations with shared libraries. A custom MLT service, another build, Apple Silicon, Metal and libopenshot need independent measurements. The test does not establish throughput, source-over compositing, audio, HDR, scaling, VFR or general color-management support.

Four deliberately incorrect scalar variants confirm that the scene distinguishes start-of-frame weights, interpolation of straight alpha colors, encoded-space blending and a missing exposure adjustment. Their worst deviations are 173, 200, 39 and 57 codes respectively. These are sensitivity checks of the oracle.

#### Qualify another renderer

```sh
python3 -B golden/check_dissolve.py --emit generated-dissolve
python3 -B golden/check_dissolve.py --check generated-dissolve/ffmpeg.mov
```

The first command creates a new directory containing a.mov, b.mov and any probe movies with valid dimensions, count and timestamps, including visual mismatches. It refuses to replace an existing directory. Render those same inputs using the scene above. Export lossless straight RGBA, 128 × 32, eight frames, starting at zero. Pass that local test movie to --check to apply the same independent oracle. The checker reads the entire tiny movie into memory and is intended for controlled fixture outputs only.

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


## Contract appendices

Separate files under `schemas/` and `fixture/` are authoritative for code generation. `schemas/expanded-tools.json` holds the full 22-tool Draft 2020-12 input and output schemas.

### A. fixture/project.json

```json
{
  "format": "ovp",
  "schemaVersion": "4.0.0-draft.1",
  "projectId": "film",
  "revision": 0,
  "name": "First cut",
  "blendSpace": "linear",
  "audioRate": 48000,
  "color": {
    "kind": "sdr",
    "working": "linear-rec709",
    "view": "rec709-bt1886"
  },
  "mainSequenceId": "main",
  "assets": {
    "roll": {
      "name": "Numbered frames",
      "uri": "media/numbered.mov",
      "sha256": "1cf298cebc3f55de73df10af03c8dea1c16941c63aa375fb352670f8f53aa9f5",
      "streams": {
        "picture": {
          "kind": "video",
          "index": 0,
          "timeBase": {
            "n": 1,
            "d": 24000
          },
          "duration": {
            "n": 1001,
            "d": 100
          },
          "nominalFps": {
            "n": 24000,
            "d": 1001
          },
          "width": 320,
          "height": 180,
          "cadence": "cfr",
          "color": "bt709/rgb/full"
        }
      },
      "provenance": {
        "origin": "import",
        "parents": []
      }
    }
  },
  "sequences": {
    "main": {
      "name": "Main cut",
      "fps": {
        "n": 24000,
        "d": 1001
      },
      "width": 320,
      "height": 180,
      "trackOrder": [
        "v1"
      ],
      "tracks": {
        "v1": {
          "name": "Picture",
          "kind": "video",
          "locked": false,
          "enabled": true
        }
      },
      "clips": {
        "opening": {
          "name": "Opening",
          "trackId": "v1",
          "source": {
            "kind": "asset",
            "assetId": "roll",
            "streamId": "picture"
          },
          "start": 0,
          "length": 144,
          "sourceIn": {
            "n": 1,
            "d": 1
          },
          "speed": {
            "n": 1,
            "d": 1
          },
          "enabled": true,
          "effects": {},
          "effectOrder": []
        }
      },
      "markers": {},
      "transitions": {}
    }
  },
  "styles": {},
  "requiredFeatures": []
}
```

### B. schemas/project.schema.json

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "$id": "urn:ovp:project:4.0.0-draft.1",
  "type": "object",
  "properties": {
    "format": {
      "const": "ovp"
    },
    "schemaVersion": {
      "const": "4.0.0-draft.1"
    },
    "projectId": {
      "type": "string",
      "minLength": 1,
      "maxLength": 80,
      "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
    },
    "revision": {
      "type": "integer",
      "minimum": 0,
      "maximum": 9007199254740991
    },
    "name": {
      "type": "string",
      "minLength": 1,
      "maxLength": 4096
    },
    "blendSpace": {
      "type": "string",
      "enum": [
        "linear",
        "encoded709"
      ]
    },
    "audioRate": {
      "const": 48000
    },
    "color": {
      "oneOf": [
        {
          "type": "object",
          "properties": {
            "kind": {
              "const": "sdr"
            },
            "working": {
              "const": "linear-rec709"
            },
            "view": {
              "type": "string",
              "enum": [
                "rec709-bt1886",
                "srgb"
              ]
            }
          },
          "required": [
            "kind",
            "working",
            "view"
          ],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "kind": {
              "const": "ocio"
            },
            "configHash": {
              "type": "string",
              "minLength": 64,
              "maxLength": 64,
              "pattern": "^[a-f0-9]{64}$"
            },
            "working": {
              "type": "string",
              "minLength": 1,
              "maxLength": 4096
            },
            "display": {
              "type": "string",
              "minLength": 1,
              "maxLength": 4096
            },
            "view": {
              "type": "string",
              "minLength": 1,
              "maxLength": 4096
            }
          },
          "required": [
            "kind",
            "configHash",
            "working",
            "display",
            "view"
          ],
          "additionalProperties": false
        }
      ]
    },
    "mainSequenceId": {
      "type": "string",
      "minLength": 1,
      "maxLength": 80,
      "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
    },
    "assets": {
      "type": "object",
      "propertyNames": {
        "type": "string",
        "minLength": 1,
        "maxLength": 80,
        "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
      },
      "additionalProperties": {
        "$ref": "#/$defs/asset"
      },
      "maxProperties": 100000
    },
    "sequences": {
      "type": "object",
      "propertyNames": {
        "type": "string",
        "minLength": 1,
        "maxLength": 80,
        "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
      },
      "additionalProperties": {
        "$ref": "#/$defs/sequence"
      },
      "maxProperties": 100000
    },
    "styles": {
      "type": "object",
      "propertyNames": {
        "type": "string",
        "minLength": 1,
        "maxLength": 80,
        "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
      },
      "additionalProperties": {
        "$ref": "#/$defs/style"
      },
      "maxProperties": 100000
    },
    "requiredFeatures": {
      "type": "array",
      "items": {
        "type": "string",
        "minLength": 1,
        "maxLength": 120,
        "pattern": "^[a-z][a-z0-9-]*(\\.[a-z][a-z0-9_-]*)+$"
      },
      "minItems": 0,
      "maxItems": 100000,
      "uniqueItems": true
    },
    "extensions": {
      "type": "object",
      "propertyNames": {
        "type": "string",
        "minLength": 1,
        "maxLength": 120,
        "pattern": "^[a-z][a-z0-9-]*(\\.[a-z][a-z0-9_-]*)+$"
      },
      "additionalProperties": {
        "type": "object"
      }
    }
  },
  "required": [
    "format",
    "schemaVersion",
    "projectId",
    "revision",
    "name",
    "blendSpace",
    "audioRate",
    "color",
    "mainSequenceId",
    "assets",
    "sequences",
    "styles",
    "requiredFeatures"
  ],
  "additionalProperties": false,
  "$defs": {
    "effect": {
      "oneOf": [
        {
          "type": "object",
          "properties": {
            "type": {
              "const": "core.opacity"
            },
            "version": {
              "const": "1.0.0"
            },
            "enabled": {
              "type": "boolean"
            },
            "params": {
              "type": "object",
              "properties": {
                "amount": {
                  "oneOf": [
                    {
                      "type": "number",
                      "minimum": 0,
                      "maximum": 1,
                      "default": 1
                    },
                    {
                      "type": "object",
                      "properties": {
                        "keys": {
                          "type": "array",
                          "items": {
                            "type": "object",
                            "properties": {
                              "at": {
                                "type": "integer",
                                "minimum": -9007199254740991,
                                "maximum": 9007199254740991
                              },
                              "value": {
                                "type": "number",
                                "minimum": 0,
                                "maximum": 1
                              },
                              "toNext": {
                                "type": "string",
                                "enum": [
                                  "hold",
                                  "linear"
                                ]
                              }
                            },
                            "required": [
                              "at",
                              "value",
                              "toNext"
                            ],
                            "additionalProperties": false
                          },
                          "minItems": 1,
                          "maxItems": 100000
                        }
                      },
                      "required": [
                        "keys"
                      ],
                      "additionalProperties": false
                    }
                  ]
                }
              },
              "required": [
                "amount"
              ],
              "additionalProperties": false
            }
          },
          "required": [
            "type",
            "version",
            "enabled",
            "params"
          ],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "type": {
              "const": "color.exposure"
            },
            "version": {
              "const": "1.0.0"
            },
            "enabled": {
              "type": "boolean"
            },
            "params": {
              "type": "object",
              "properties": {
                "stops": {
                  "oneOf": [
                    {
                      "type": "number",
                      "minimum": -10,
                      "maximum": 10,
                      "default": 0
                    },
                    {
                      "type": "object",
                      "properties": {
                        "keys": {
                          "type": "array",
                          "items": {
                            "type": "object",
                            "properties": {
                              "at": {
                                "type": "integer",
                                "minimum": -9007199254740991,
                                "maximum": 9007199254740991
                              },
                              "value": {
                                "type": "number",
                                "minimum": -10,
                                "maximum": 10
                              },
                              "toNext": {
                                "type": "string",
                                "enum": [
                                  "hold",
                                  "linear"
                                ]
                              }
                            },
                            "required": [
                              "at",
                              "value",
                              "toNext"
                            ],
                            "additionalProperties": false
                          },
                          "minItems": 1,
                          "maxItems": 100000
                        }
                      },
                      "required": [
                        "keys"
                      ],
                      "additionalProperties": false
                    }
                  ]
                }
              },
              "required": [
                "stops"
              ],
              "additionalProperties": false
            }
          },
          "required": [
            "type",
            "version",
            "enabled",
            "params"
          ],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "type": {
              "const": "audio.gain"
            },
            "version": {
              "const": "1.0.0"
            },
            "enabled": {
              "type": "boolean"
            },
            "params": {
              "type": "object",
              "properties": {
                "db": {
                  "oneOf": [
                    {
                      "type": "number",
                      "minimum": -96,
                      "maximum": 24,
                      "default": 0
                    },
                    {
                      "type": "object",
                      "properties": {
                        "keys": {
                          "type": "array",
                          "items": {
                            "type": "object",
                            "properties": {
                              "at": {
                                "type": "integer",
                                "minimum": -9007199254740991,
                                "maximum": 9007199254740991
                              },
                              "value": {
                                "type": "number",
                                "minimum": -96,
                                "maximum": 24
                              },
                              "toNext": {
                                "type": "string",
                                "enum": [
                                  "hold",
                                  "linear"
                                ]
                              }
                            },
                            "required": [
                              "at",
                              "value",
                              "toNext"
                            ],
                            "additionalProperties": false
                          },
                          "minItems": 1,
                          "maxItems": 100000
                        }
                      },
                      "required": [
                        "keys"
                      ],
                      "additionalProperties": false
                    }
                  ]
                }
              },
              "required": [
                "db"
              ],
              "additionalProperties": false
            }
          },
          "required": [
            "type",
            "version",
            "enabled",
            "params"
          ],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "type": {
              "const": "core.transform"
            },
            "version": {
              "const": "1.0.0"
            },
            "enabled": {
              "type": "boolean"
            },
            "params": {
              "type": "object",
              "properties": {
                "x": {
                  "oneOf": [
                    {
                      "type": "number",
                      "minimum": -8,
                      "maximum": 8,
                      "default": 0
                    },
                    {
                      "type": "object",
                      "properties": {
                        "keys": {
                          "type": "array",
                          "items": {
                            "type": "object",
                            "properties": {
                              "at": {
                                "type": "integer",
                                "minimum": -9007199254740991,
                                "maximum": 9007199254740991
                              },
                              "value": {
                                "type": "number",
                                "minimum": -8,
                                "maximum": 8
                              },
                              "toNext": {
                                "type": "string",
                                "enum": [
                                  "hold",
                                  "linear"
                                ]
                              }
                            },
                            "required": [
                              "at",
                              "value",
                              "toNext"
                            ],
                            "additionalProperties": false
                          },
                          "minItems": 1,
                          "maxItems": 100000
                        }
                      },
                      "required": [
                        "keys"
                      ],
                      "additionalProperties": false
                    }
                  ]
                },
                "y": {
                  "oneOf": [
                    {
                      "type": "number",
                      "minimum": -8,
                      "maximum": 8,
                      "default": 0
                    },
                    {
                      "type": "object",
                      "properties": {
                        "keys": {
                          "type": "array",
                          "items": {
                            "type": "object",
                            "properties": {
                              "at": {
                                "type": "integer",
                                "minimum": -9007199254740991,
                                "maximum": 9007199254740991
                              },
                              "value": {
                                "type": "number",
                                "minimum": -8,
                                "maximum": 8
                              },
                              "toNext": {
                                "type": "string",
                                "enum": [
                                  "hold",
                                  "linear"
                                ]
                              }
                            },
                            "required": [
                              "at",
                              "value",
                              "toNext"
                            ],
                            "additionalProperties": false
                          },
                          "minItems": 1,
                          "maxItems": 100000
                        }
                      },
                      "required": [
                        "keys"
                      ],
                      "additionalProperties": false
                    }
                  ]
                },
                "scale": {
                  "oneOf": [
                    {
                      "type": "number",
                      "minimum": 0.001,
                      "maximum": 100,
                      "default": 1
                    },
                    {
                      "type": "object",
                      "properties": {
                        "keys": {
                          "type": "array",
                          "items": {
                            "type": "object",
                            "properties": {
                              "at": {
                                "type": "integer",
                                "minimum": -9007199254740991,
                                "maximum": 9007199254740991
                              },
                              "value": {
                                "type": "number",
                                "minimum": 0.001,
                                "maximum": 100
                              },
                              "toNext": {
                                "type": "string",
                                "enum": [
                                  "hold",
                                  "linear"
                                ]
                              }
                            },
                            "required": [
                              "at",
                              "value",
                              "toNext"
                            ],
                            "additionalProperties": false
                          },
                          "minItems": 1,
                          "maxItems": 100000
                        }
                      },
                      "required": [
                        "keys"
                      ],
                      "additionalProperties": false
                    }
                  ]
                },
                "rotation": {
                  "oneOf": [
                    {
                      "type": "number",
                      "minimum": -3600,
                      "maximum": 3600,
                      "default": 0
                    },
                    {
                      "type": "object",
                      "properties": {
                        "keys": {
                          "type": "array",
                          "items": {
                            "type": "object",
                            "properties": {
                              "at": {
                                "type": "integer",
                                "minimum": -9007199254740991,
                                "maximum": 9007199254740991
                              },
                              "value": {
                                "type": "number",
                                "minimum": -3600,
                                "maximum": 3600
                              },
                              "toNext": {
                                "type": "string",
                                "enum": [
                                  "hold",
                                  "linear"
                                ]
                              }
                            },
                            "required": [
                              "at",
                              "value",
                              "toNext"
                            ],
                            "additionalProperties": false
                          },
                          "minItems": 1,
                          "maxItems": 100000
                        }
                      },
                      "required": [
                        "keys"
                      ],
                      "additionalProperties": false
                    }
                  ]
                }
              },
              "required": [
                "x",
                "y",
                "scale",
                "rotation"
              ],
              "additionalProperties": false
            }
          },
          "required": [
            "type",
            "version",
            "enabled",
            "params"
          ],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "type": {
              "const": "core.crop"
            },
            "version": {
              "const": "1.0.0"
            },
            "enabled": {
              "type": "boolean"
            },
            "params": {
              "type": "object",
              "properties": {
                "left": {
                  "oneOf": [
                    {
                      "type": "number",
                      "minimum": 0,
                      "maximum": 1,
                      "default": 0
                    },
                    {
                      "type": "object",
                      "properties": {
                        "keys": {
                          "type": "array",
                          "items": {
                            "type": "object",
                            "properties": {
                              "at": {
                                "type": "integer",
                                "minimum": -9007199254740991,
                                "maximum": 9007199254740991
                              },
                              "value": {
                                "type": "number",
                                "minimum": 0,
                                "maximum": 1
                              },
                              "toNext": {
                                "type": "string",
                                "enum": [
                                  "hold",
                                  "linear"
                                ]
                              }
                            },
                            "required": [
                              "at",
                              "value",
                              "toNext"
                            ],
                            "additionalProperties": false
                          },
                          "minItems": 1,
                          "maxItems": 100000
                        }
                      },
                      "required": [
                        "keys"
                      ],
                      "additionalProperties": false
                    }
                  ]
                },
                "right": {
                  "oneOf": [
                    {
                      "type": "number",
                      "minimum": 0,
                      "maximum": 1,
                      "default": 0
                    },
                    {
                      "type": "object",
                      "properties": {
                        "keys": {
                          "type": "array",
                          "items": {
                            "type": "object",
                            "properties": {
                              "at": {
                                "type": "integer",
                                "minimum": -9007199254740991,
                                "maximum": 9007199254740991
                              },
                              "value": {
                                "type": "number",
                                "minimum": 0,
                                "maximum": 1
                              },
                              "toNext": {
                                "type": "string",
                                "enum": [
                                  "hold",
                                  "linear"
                                ]
                              }
                            },
                            "required": [
                              "at",
                              "value",
                              "toNext"
                            ],
                            "additionalProperties": false
                          },
                          "minItems": 1,
                          "maxItems": 100000
                        }
                      },
                      "required": [
                        "keys"
                      ],
                      "additionalProperties": false
                    }
                  ]
                },
                "top": {
                  "oneOf": [
                    {
                      "type": "number",
                      "minimum": 0,
                      "maximum": 1,
                      "default": 0
                    },
                    {
                      "type": "object",
                      "properties": {
                        "keys": {
                          "type": "array",
                          "items": {
                            "type": "object",
                            "properties": {
                              "at": {
                                "type": "integer",
                                "minimum": -9007199254740991,
                                "maximum": 9007199254740991
                              },
                              "value": {
                                "type": "number",
                                "minimum": 0,
                                "maximum": 1
                              },
                              "toNext": {
                                "type": "string",
                                "enum": [
                                  "hold",
                                  "linear"
                                ]
                              }
                            },
                            "required": [
                              "at",
                              "value",
                              "toNext"
                            ],
                            "additionalProperties": false
                          },
                          "minItems": 1,
                          "maxItems": 100000
                        }
                      },
                      "required": [
                        "keys"
                      ],
                      "additionalProperties": false
                    }
                  ]
                },
                "bottom": {
                  "oneOf": [
                    {
                      "type": "number",
                      "minimum": 0,
                      "maximum": 1,
                      "default": 0
                    },
                    {
                      "type": "object",
                      "properties": {
                        "keys": {
                          "type": "array",
                          "items": {
                            "type": "object",
                            "properties": {
                              "at": {
                                "type": "integer",
                                "minimum": -9007199254740991,
                                "maximum": 9007199254740991
                              },
                              "value": {
                                "type": "number",
                                "minimum": 0,
                                "maximum": 1
                              },
                              "toNext": {
                                "type": "string",
                                "enum": [
                                  "hold",
                                  "linear"
                                ]
                              }
                            },
                            "required": [
                              "at",
                              "value",
                              "toNext"
                            ],
                            "additionalProperties": false
                          },
                          "minItems": 1,
                          "maxItems": 100000
                        }
                      },
                      "required": [
                        "keys"
                      ],
                      "additionalProperties": false
                    }
                  ]
                }
              },
              "required": [
                "left",
                "right",
                "top",
                "bottom"
              ],
              "additionalProperties": false
            }
          },
          "required": [
            "type",
            "version",
            "enabled",
            "params"
          ],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "type": {
              "type": "string",
              "minLength": 1,
              "maxLength": 120,
              "pattern": "^[a-z][a-z0-9-]*(\\.[a-z][a-z0-9_-]*)+$",
              "not": {
                "enum": [
                  "core.opacity",
                  "color.exposure",
                  "audio.gain",
                  "core.transform",
                  "core.crop"
                ]
              }
            },
            "version": {
              "type": "string",
              "minLength": 1,
              "maxLength": 64
            },
            "enabled": {
              "type": "boolean"
            },
            "params": {
              "type": "object"
            },
            "packageHash": {
              "type": "string",
              "minLength": 64,
              "maxLength": 64,
              "pattern": "^[a-f0-9]{64}$"
            }
          },
          "required": [
            "type",
            "version",
            "enabled",
            "params",
            "packageHash"
          ],
          "additionalProperties": false
        }
      ]
    },
    "track": {
      "type": "object",
      "properties": {
        "name": {
          "type": "string",
          "minLength": 1,
          "maxLength": 4096
        },
        "kind": {
          "type": "string",
          "enum": [
            "video",
            "audio",
            "caption"
          ]
        },
        "locked": {
          "type": "boolean"
        },
        "enabled": {
          "type": "boolean"
        },
        "mix": {
          "type": "object",
          "properties": {
            "gainDb": {
              "type": "number",
              "minimum": -96,
              "maximum": 24
            },
            "pan": {
              "type": "number",
              "minimum": -1,
              "maximum": 1
            }
          },
          "required": [
            "gainDb",
            "pan"
          ],
          "additionalProperties": false
        },
        "extensions": {
          "type": "object",
          "propertyNames": {
            "type": "string",
            "minLength": 1,
            "maxLength": 120,
            "pattern": "^[a-z][a-z0-9-]*(\\.[a-z][a-z0-9_-]*)+$"
          },
          "additionalProperties": {
            "type": "object"
          }
        }
      },
      "required": [
        "name",
        "kind",
        "locked",
        "enabled"
      ],
      "additionalProperties": false
    },
    "clip": {
      "type": "object",
      "properties": {
        "name": {
          "type": "string",
          "minLength": 1,
          "maxLength": 4096
        },
        "trackId": {
          "type": "string",
          "minLength": 1,
          "maxLength": 80,
          "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
        },
        "source": {
          "oneOf": [
            {
              "type": "object",
              "properties": {
                "kind": {
                  "const": "placeholder"
                },
                "brief": {
                  "type": "string",
                  "minLength": 1,
                  "maxLength": 2048
                },
                "mediaKind": {
                  "type": "string",
                  "enum": [
                    "video",
                    "audio"
                  ]
                }
              },
              "required": [
                "kind",
                "brief",
                "mediaKind"
              ],
              "additionalProperties": false
            },
            {
              "type": "object",
              "properties": {
                "kind": {
                  "const": "asset"
                },
                "assetId": {
                  "type": "string",
                  "minLength": 1,
                  "maxLength": 80,
                  "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
                },
                "streamId": {
                  "type": "string",
                  "minLength": 1,
                  "maxLength": 80,
                  "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
                }
              },
              "required": [
                "kind",
                "assetId",
                "streamId"
              ],
              "additionalProperties": false
            },
            {
              "type": "object",
              "properties": {
                "kind": {
                  "const": "sequence"
                },
                "sequenceId": {
                  "type": "string",
                  "minLength": 1,
                  "maxLength": 80,
                  "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
                }
              },
              "required": [
                "kind",
                "sequenceId"
              ],
              "additionalProperties": false
            },
            {
              "type": "object",
              "properties": {
                "kind": {
                  "const": "text"
                },
                "text": {
                  "type": "string",
                  "minLength": 1,
                  "maxLength": 16384
                },
                "styleId": {
                  "type": "string",
                  "minLength": 1,
                  "maxLength": 80,
                  "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
                }
              },
              "required": [
                "kind",
                "text",
                "styleId"
              ],
              "additionalProperties": false
            }
          ]
        },
        "start": {
          "type": "integer",
          "minimum": 0,
          "maximum": 9007199254740991
        },
        "length": {
          "type": "integer",
          "minimum": 1,
          "maximum": 9007199254740991
        },
        "sourceIn": {
          "type": "object",
          "properties": {
            "n": {
              "type": "integer",
              "minimum": 0,
              "maximum": 9007199254740991
            },
            "d": {
              "type": "integer",
              "minimum": 1,
              "maximum": 9007199254740991
            }
          },
          "required": [
            "n",
            "d"
          ],
          "additionalProperties": false
        },
        "speed": {
          "type": "object",
          "properties": {
            "n": {
              "type": "integer",
              "minimum": 1,
              "maximum": 9007199254740991
            },
            "d": {
              "type": "integer",
              "minimum": 1,
              "maximum": 9007199254740991
            }
          },
          "required": [
            "n",
            "d"
          ],
          "additionalProperties": false
        },
        "enabled": {
          "type": "boolean"
        },
        "effects": {
          "type": "object",
          "propertyNames": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80,
            "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
          },
          "additionalProperties": {
            "$ref": "#/$defs/effect"
          },
          "maxProperties": 100000
        },
        "effectOrder": {
          "type": "array",
          "items": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80,
            "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
          },
          "minItems": 0,
          "maxItems": 100000,
          "uniqueItems": true
        },
        "linkGroup": {
          "type": "string",
          "minLength": 1,
          "maxLength": 80,
          "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
        },
        "extensions": {
          "type": "object",
          "propertyNames": {
            "type": "string",
            "minLength": 1,
            "maxLength": 120,
            "pattern": "^[a-z][a-z0-9-]*(\\.[a-z][a-z0-9_-]*)+$"
          },
          "additionalProperties": {
            "type": "object"
          }
        },
        "fades": {
          "type": "object",
          "properties": {
            "head": {
              "type": "integer",
              "minimum": 1,
              "maximum": 9007199254740991
            },
            "tail": {
              "type": "integer",
              "minimum": 1,
              "maximum": 9007199254740991
            }
          },
          "required": [],
          "additionalProperties": false,
          "minProperties": 1
        }
      },
      "required": [
        "name",
        "trackId",
        "source",
        "start",
        "length",
        "sourceIn",
        "speed",
        "enabled",
        "effects",
        "effectOrder"
      ],
      "additionalProperties": false
    },
    "asset": {
      "type": "object",
      "properties": {
        "name": {
          "type": "string",
          "minLength": 1,
          "maxLength": 4096
        },
        "uri": {
          "type": "string",
          "minLength": 1,
          "maxLength": 4096
        },
        "sha256": {
          "type": "string",
          "minLength": 64,
          "maxLength": 64,
          "pattern": "^[a-f0-9]{64}$"
        },
        "streams": {
          "type": "object",
          "propertyNames": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80,
            "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
          },
          "additionalProperties": {
            "oneOf": [
              {
                "type": "object",
                "properties": {
                  "kind": {
                    "const": "video"
                  },
                  "index": {
                    "type": "integer",
                    "minimum": 0,
                    "maximum": 9007199254740991
                  },
                  "timeBase": {
                    "type": "object",
                    "properties": {
                      "n": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 9007199254740991
                      },
                      "d": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 9007199254740991
                      }
                    },
                    "required": [
                      "n",
                      "d"
                    ],
                    "additionalProperties": false
                  },
                  "duration": {
                    "type": "object",
                    "properties": {
                      "n": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 9007199254740991
                      },
                      "d": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 9007199254740991
                      }
                    },
                    "required": [
                      "n",
                      "d"
                    ],
                    "additionalProperties": false
                  },
                  "width": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 9007199254740991
                  },
                  "height": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 9007199254740991
                  },
                  "nominalFps": {
                    "type": "object",
                    "properties": {
                      "n": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 9007199254740991
                      },
                      "d": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 9007199254740991
                      }
                    },
                    "required": [
                      "n",
                      "d"
                    ],
                    "additionalProperties": false
                  },
                  "cadence": {
                    "type": "string",
                    "enum": [
                      "cfr",
                      "vfr"
                    ]
                  },
                  "color": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": 160
                  },
                  "startOffset": {
                    "type": "object",
                    "properties": {
                      "n": {
                        "type": "integer",
                        "minimum": 0,
                        "maximum": 9007199254740991
                      },
                      "d": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 9007199254740991
                      }
                    },
                    "required": [
                      "n",
                      "d"
                    ],
                    "additionalProperties": false
                  },
                  "indexHash": {
                    "type": "string",
                    "minLength": 64,
                    "maxLength": 64,
                    "pattern": "^[a-f0-9]{64}$"
                  },
                  "conform": {
                    "type": "string",
                    "enum": [
                      "sample",
                      "prepared"
                    ]
                  }
                },
                "required": [
                  "kind",
                  "index",
                  "timeBase",
                  "duration",
                  "width",
                  "height",
                  "nominalFps",
                  "cadence",
                  "color"
                ],
                "additionalProperties": false
              },
              {
                "type": "object",
                "properties": {
                  "kind": {
                    "const": "audio"
                  },
                  "index": {
                    "type": "integer",
                    "minimum": 0,
                    "maximum": 9007199254740991
                  },
                  "timeBase": {
                    "type": "object",
                    "properties": {
                      "n": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 9007199254740991
                      },
                      "d": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 9007199254740991
                      }
                    },
                    "required": [
                      "n",
                      "d"
                    ],
                    "additionalProperties": false
                  },
                  "duration": {
                    "type": "object",
                    "properties": {
                      "n": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 9007199254740991
                      },
                      "d": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 9007199254740991
                      }
                    },
                    "required": [
                      "n",
                      "d"
                    ],
                    "additionalProperties": false
                  },
                  "sampleRate": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 9007199254740991
                  },
                  "channels": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 64
                  },
                  "layout": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": 64
                  },
                  "startOffset": {
                    "type": "object",
                    "properties": {
                      "n": {
                        "type": "integer",
                        "minimum": 0,
                        "maximum": 9007199254740991
                      },
                      "d": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 9007199254740991
                      }
                    },
                    "required": [
                      "n",
                      "d"
                    ],
                    "additionalProperties": false
                  },
                  "sampleCount": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 9007199254740991
                  }
                },
                "required": [
                  "kind",
                  "index",
                  "timeBase",
                  "duration",
                  "sampleRate",
                  "channels",
                  "layout"
                ],
                "additionalProperties": false
              },
              {
                "type": "object",
                "properties": {
                  "kind": {
                    "const": "still"
                  },
                  "width": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 9007199254740991
                  },
                  "height": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 9007199254740991
                  },
                  "color": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": 160
                  }
                },
                "required": [
                  "kind",
                  "width",
                  "height",
                  "color"
                ],
                "additionalProperties": false
              }
            ]
          },
          "maxProperties": 100000,
          "minProperties": 1
        },
        "provenance": {
          "type": "object",
          "properties": {
            "origin": {
              "type": "string",
              "enum": [
                "import",
                "generated",
                "derived"
              ]
            },
            "parents": {
              "type": "array",
              "items": {
                "type": "string",
                "minLength": 1,
                "maxLength": 80,
                "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
              },
              "minItems": 0,
              "maxItems": 100000,
              "uniqueItems": true
            },
            "recipeHash": {
              "type": "string",
              "minLength": 64,
              "maxLength": 64,
              "pattern": "^[a-f0-9]{64}$"
            },
            "provider": {
              "type": "string",
              "minLength": 1,
              "maxLength": 4096
            },
            "model": {
              "type": "string",
              "minLength": 1,
              "maxLength": 4096
            },
            "take": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            }
          },
          "required": [
            "origin",
            "parents"
          ],
          "additionalProperties": false
        },
        "extensions": {
          "type": "object",
          "propertyNames": {
            "type": "string",
            "minLength": 1,
            "maxLength": 120,
            "pattern": "^[a-z][a-z0-9-]*(\\.[a-z][a-z0-9_-]*)+$"
          },
          "additionalProperties": {
            "type": "object"
          }
        },
        "reel": {
          "type": "string",
          "minLength": 1,
          "maxLength": 256
        },
        "sourceTimecode": {
          "type": "object",
          "properties": {
            "startFrame": {
              "type": "integer",
              "minimum": -9007199254740991,
              "maximum": 9007199254740991
            },
            "rate": {
              "type": "object",
              "properties": {
                "n": {
                  "type": "integer",
                  "minimum": 1,
                  "maximum": 9007199254740991
                },
                "d": {
                  "type": "integer",
                  "minimum": 1,
                  "maximum": 9007199254740991
                }
              },
              "required": [
                "n",
                "d"
              ],
              "additionalProperties": false
            },
            "dropFrame": {
              "type": "boolean"
            }
          },
          "required": [
            "startFrame",
            "rate",
            "dropFrame"
          ],
          "additionalProperties": false
        },
        "fingerprint": {
          "type": "string",
          "minLength": 64,
          "maxLength": 64,
          "pattern": "^[a-f0-9]{64}$"
        },
        "essenceHash": {
          "type": "string",
          "minLength": 64,
          "maxLength": 64,
          "pattern": "^[a-f0-9]{64}$"
        }
      },
      "required": [
        "name",
        "uri",
        "sha256",
        "streams",
        "provenance"
      ],
      "additionalProperties": false
    },
    "sequence": {
      "type": "object",
      "properties": {
        "name": {
          "type": "string",
          "minLength": 1,
          "maxLength": 4096
        },
        "fps": {
          "type": "object",
          "properties": {
            "n": {
              "type": "integer",
              "minimum": 1,
              "maximum": 9007199254740991
            },
            "d": {
              "type": "integer",
              "minimum": 1,
              "maximum": 9007199254740991
            }
          },
          "required": [
            "n",
            "d"
          ],
          "additionalProperties": false
        },
        "width": {
          "type": "integer",
          "minimum": 16,
          "maximum": 16384
        },
        "height": {
          "type": "integer",
          "minimum": 16,
          "maximum": 16384
        },
        "trackOrder": {
          "type": "array",
          "items": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80,
            "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
          },
          "minItems": 0,
          "maxItems": 100000,
          "uniqueItems": true
        },
        "tracks": {
          "type": "object",
          "propertyNames": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80,
            "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
          },
          "additionalProperties": {
            "$ref": "#/$defs/track"
          },
          "maxProperties": 100000
        },
        "clips": {
          "type": "object",
          "propertyNames": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80,
            "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
          },
          "additionalProperties": {
            "$ref": "#/$defs/clip"
          },
          "maxProperties": 100000
        },
        "markers": {
          "type": "object",
          "propertyNames": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80,
            "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
          },
          "additionalProperties": {
            "$ref": "#/$defs/marker"
          },
          "maxProperties": 100000
        },
        "transitions": {
          "type": "object",
          "propertyNames": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80,
            "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
          },
          "additionalProperties": {
            "$ref": "#/$defs/transition"
          },
          "maxProperties": 100000
        },
        "extensions": {
          "type": "object",
          "propertyNames": {
            "type": "string",
            "minLength": 1,
            "maxLength": 120,
            "pattern": "^[a-z][a-z0-9-]*(\\.[a-z][a-z0-9_-]*)+$"
          },
          "additionalProperties": {
            "type": "object"
          }
        }
      },
      "required": [
        "name",
        "fps",
        "width",
        "height",
        "trackOrder",
        "tracks",
        "clips",
        "markers",
        "transitions"
      ],
      "additionalProperties": false
    },
    "transition": {
      "type": "object",
      "properties": {
        "kind": {
          "type": "string",
          "enum": [
            "dissolve",
            "equalPower"
          ]
        },
        "left": {
          "type": "string",
          "minLength": 1,
          "maxLength": 80,
          "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
        },
        "right": {
          "type": "string",
          "minLength": 1,
          "maxLength": 80,
          "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
        },
        "before": {
          "type": "integer",
          "minimum": 1,
          "maximum": 9007199254740991
        },
        "after": {
          "type": "integer",
          "minimum": 1,
          "maximum": 9007199254740991
        }
      },
      "required": [
        "kind",
        "left",
        "right",
        "before",
        "after"
      ],
      "additionalProperties": false
    },
    "marker": {
      "type": "object",
      "properties": {
        "label": {
          "type": "string",
          "minLength": 1,
          "maxLength": 4096
        },
        "kind": {
          "type": "string",
          "enum": [
            "note",
            "scene",
            "chapter"
          ]
        },
        "frame": {
          "type": "integer",
          "minimum": 0,
          "maximum": 9007199254740991
        },
        "length": {
          "type": "integer",
          "minimum": 0,
          "maximum": 9007199254740991
        }
      },
      "required": [
        "label",
        "kind",
        "frame",
        "length"
      ],
      "additionalProperties": false
    },
    "style": {
      "type": "object",
      "properties": {
        "family": {
          "type": "string",
          "minLength": 1,
          "maxLength": 4096
        },
        "fontHash": {
          "type": "string",
          "minLength": 64,
          "maxLength": 64,
          "pattern": "^[a-f0-9]{64}$"
        },
        "sizePx": {
          "type": "number",
          "minimum": 1,
          "maximum": 4096
        },
        "rgba": {
          "type": "string",
          "minLength": 1,
          "maxLength": 9,
          "pattern": "^#[0-9a-fA-F]{8}$"
        },
        "align": {
          "type": "string",
          "enum": [
            "left",
            "center",
            "right"
          ]
        }
      },
      "required": [
        "family",
        "fontHash",
        "sizePx",
        "rgba",
        "align"
      ],
      "additionalProperties": false
    }
  }
}
```

### C. schemas/transaction.schema.json

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "$id": "urn:ovp:transaction:4.0.0-draft.1",
  "type": "object",
  "properties": {
    "apiVersion": {
      "const": "4.0.0-draft.1"
    },
    "projectId": {
      "type": "string",
      "minLength": 1,
      "maxLength": 80,
      "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
    },
    "branchId": {
      "type": "string",
      "minLength": 1,
      "maxLength": 80,
      "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
    },
    "baseRevision": {
      "type": "integer",
      "minimum": 0,
      "maximum": 9007199254740991
    },
    "transactionId": {
      "type": "string",
      "minLength": 1,
      "maxLength": 80,
      "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
    },
    "description": {
      "type": "string",
      "minLength": 1,
      "maxLength": 500
    },
    "operations": {
      "type": "array",
      "items": {
        "$ref": "#/$defs/operation"
      },
      "minItems": 1,
      "maxItems": 1000
    }
  },
  "required": [
    "apiVersion",
    "projectId",
    "branchId",
    "baseRevision",
    "transactionId",
    "description",
    "operations"
  ],
  "additionalProperties": false,
  "$defs": {
    "effect": {
      "oneOf": [
        {
          "type": "object",
          "properties": {
            "type": {
              "const": "core.opacity"
            },
            "version": {
              "const": "1.0.0"
            },
            "enabled": {
              "type": "boolean"
            },
            "params": {
              "type": "object",
              "properties": {
                "amount": {
                  "oneOf": [
                    {
                      "type": "number",
                      "minimum": 0,
                      "maximum": 1,
                      "default": 1
                    },
                    {
                      "type": "object",
                      "properties": {
                        "keys": {
                          "type": "array",
                          "items": {
                            "type": "object",
                            "properties": {
                              "at": {
                                "type": "integer",
                                "minimum": -9007199254740991,
                                "maximum": 9007199254740991
                              },
                              "value": {
                                "type": "number",
                                "minimum": 0,
                                "maximum": 1
                              },
                              "toNext": {
                                "type": "string",
                                "enum": [
                                  "hold",
                                  "linear"
                                ]
                              }
                            },
                            "required": [
                              "at",
                              "value",
                              "toNext"
                            ],
                            "additionalProperties": false
                          },
                          "minItems": 1,
                          "maxItems": 100000
                        }
                      },
                      "required": [
                        "keys"
                      ],
                      "additionalProperties": false
                    }
                  ]
                }
              },
              "required": [
                "amount"
              ],
              "additionalProperties": false
            }
          },
          "required": [
            "type",
            "version",
            "enabled",
            "params"
          ],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "type": {
              "const": "color.exposure"
            },
            "version": {
              "const": "1.0.0"
            },
            "enabled": {
              "type": "boolean"
            },
            "params": {
              "type": "object",
              "properties": {
                "stops": {
                  "oneOf": [
                    {
                      "type": "number",
                      "minimum": -10,
                      "maximum": 10,
                      "default": 0
                    },
                    {
                      "type": "object",
                      "properties": {
                        "keys": {
                          "type": "array",
                          "items": {
                            "type": "object",
                            "properties": {
                              "at": {
                                "type": "integer",
                                "minimum": -9007199254740991,
                                "maximum": 9007199254740991
                              },
                              "value": {
                                "type": "number",
                                "minimum": -10,
                                "maximum": 10
                              },
                              "toNext": {
                                "type": "string",
                                "enum": [
                                  "hold",
                                  "linear"
                                ]
                              }
                            },
                            "required": [
                              "at",
                              "value",
                              "toNext"
                            ],
                            "additionalProperties": false
                          },
                          "minItems": 1,
                          "maxItems": 100000
                        }
                      },
                      "required": [
                        "keys"
                      ],
                      "additionalProperties": false
                    }
                  ]
                }
              },
              "required": [
                "stops"
              ],
              "additionalProperties": false
            }
          },
          "required": [
            "type",
            "version",
            "enabled",
            "params"
          ],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "type": {
              "const": "audio.gain"
            },
            "version": {
              "const": "1.0.0"
            },
            "enabled": {
              "type": "boolean"
            },
            "params": {
              "type": "object",
              "properties": {
                "db": {
                  "oneOf": [
                    {
                      "type": "number",
                      "minimum": -96,
                      "maximum": 24,
                      "default": 0
                    },
                    {
                      "type": "object",
                      "properties": {
                        "keys": {
                          "type": "array",
                          "items": {
                            "type": "object",
                            "properties": {
                              "at": {
                                "type": "integer",
                                "minimum": -9007199254740991,
                                "maximum": 9007199254740991
                              },
                              "value": {
                                "type": "number",
                                "minimum": -96,
                                "maximum": 24
                              },
                              "toNext": {
                                "type": "string",
                                "enum": [
                                  "hold",
                                  "linear"
                                ]
                              }
                            },
                            "required": [
                              "at",
                              "value",
                              "toNext"
                            ],
                            "additionalProperties": false
                          },
                          "minItems": 1,
                          "maxItems": 100000
                        }
                      },
                      "required": [
                        "keys"
                      ],
                      "additionalProperties": false
                    }
                  ]
                }
              },
              "required": [
                "db"
              ],
              "additionalProperties": false
            }
          },
          "required": [
            "type",
            "version",
            "enabled",
            "params"
          ],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "type": {
              "const": "core.transform"
            },
            "version": {
              "const": "1.0.0"
            },
            "enabled": {
              "type": "boolean"
            },
            "params": {
              "type": "object",
              "properties": {
                "x": {
                  "oneOf": [
                    {
                      "type": "number",
                      "minimum": -8,
                      "maximum": 8,
                      "default": 0
                    },
                    {
                      "type": "object",
                      "properties": {
                        "keys": {
                          "type": "array",
                          "items": {
                            "type": "object",
                            "properties": {
                              "at": {
                                "type": "integer",
                                "minimum": -9007199254740991,
                                "maximum": 9007199254740991
                              },
                              "value": {
                                "type": "number",
                                "minimum": -8,
                                "maximum": 8
                              },
                              "toNext": {
                                "type": "string",
                                "enum": [
                                  "hold",
                                  "linear"
                                ]
                              }
                            },
                            "required": [
                              "at",
                              "value",
                              "toNext"
                            ],
                            "additionalProperties": false
                          },
                          "minItems": 1,
                          "maxItems": 100000
                        }
                      },
                      "required": [
                        "keys"
                      ],
                      "additionalProperties": false
                    }
                  ]
                },
                "y": {
                  "oneOf": [
                    {
                      "type": "number",
                      "minimum": -8,
                      "maximum": 8,
                      "default": 0
                    },
                    {
                      "type": "object",
                      "properties": {
                        "keys": {
                          "type": "array",
                          "items": {
                            "type": "object",
                            "properties": {
                              "at": {
                                "type": "integer",
                                "minimum": -9007199254740991,
                                "maximum": 9007199254740991
                              },
                              "value": {
                                "type": "number",
                                "minimum": -8,
                                "maximum": 8
                              },
                              "toNext": {
                                "type": "string",
                                "enum": [
                                  "hold",
                                  "linear"
                                ]
                              }
                            },
                            "required": [
                              "at",
                              "value",
                              "toNext"
                            ],
                            "additionalProperties": false
                          },
                          "minItems": 1,
                          "maxItems": 100000
                        }
                      },
                      "required": [
                        "keys"
                      ],
                      "additionalProperties": false
                    }
                  ]
                },
                "scale": {
                  "oneOf": [
                    {
                      "type": "number",
                      "minimum": 0.001,
                      "maximum": 100,
                      "default": 1
                    },
                    {
                      "type": "object",
                      "properties": {
                        "keys": {
                          "type": "array",
                          "items": {
                            "type": "object",
                            "properties": {
                              "at": {
                                "type": "integer",
                                "minimum": -9007199254740991,
                                "maximum": 9007199254740991
                              },
                              "value": {
                                "type": "number",
                                "minimum": 0.001,
                                "maximum": 100
                              },
                              "toNext": {
                                "type": "string",
                                "enum": [
                                  "hold",
                                  "linear"
                                ]
                              }
                            },
                            "required": [
                              "at",
                              "value",
                              "toNext"
                            ],
                            "additionalProperties": false
                          },
                          "minItems": 1,
                          "maxItems": 100000
                        }
                      },
                      "required": [
                        "keys"
                      ],
                      "additionalProperties": false
                    }
                  ]
                },
                "rotation": {
                  "oneOf": [
                    {
                      "type": "number",
                      "minimum": -3600,
                      "maximum": 3600,
                      "default": 0
                    },
                    {
                      "type": "object",
                      "properties": {
                        "keys": {
                          "type": "array",
                          "items": {
                            "type": "object",
                            "properties": {
                              "at": {
                                "type": "integer",
                                "minimum": -9007199254740991,
                                "maximum": 9007199254740991
                              },
                              "value": {
                                "type": "number",
                                "minimum": -3600,
                                "maximum": 3600
                              },
                              "toNext": {
                                "type": "string",
                                "enum": [
                                  "hold",
                                  "linear"
                                ]
                              }
                            },
                            "required": [
                              "at",
                              "value",
                              "toNext"
                            ],
                            "additionalProperties": false
                          },
                          "minItems": 1,
                          "maxItems": 100000
                        }
                      },
                      "required": [
                        "keys"
                      ],
                      "additionalProperties": false
                    }
                  ]
                }
              },
              "required": [
                "x",
                "y",
                "scale",
                "rotation"
              ],
              "additionalProperties": false
            }
          },
          "required": [
            "type",
            "version",
            "enabled",
            "params"
          ],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "type": {
              "const": "core.crop"
            },
            "version": {
              "const": "1.0.0"
            },
            "enabled": {
              "type": "boolean"
            },
            "params": {
              "type": "object",
              "properties": {
                "left": {
                  "oneOf": [
                    {
                      "type": "number",
                      "minimum": 0,
                      "maximum": 1,
                      "default": 0
                    },
                    {
                      "type": "object",
                      "properties": {
                        "keys": {
                          "type": "array",
                          "items": {
                            "type": "object",
                            "properties": {
                              "at": {
                                "type": "integer",
                                "minimum": -9007199254740991,
                                "maximum": 9007199254740991
                              },
                              "value": {
                                "type": "number",
                                "minimum": 0,
                                "maximum": 1
                              },
                              "toNext": {
                                "type": "string",
                                "enum": [
                                  "hold",
                                  "linear"
                                ]
                              }
                            },
                            "required": [
                              "at",
                              "value",
                              "toNext"
                            ],
                            "additionalProperties": false
                          },
                          "minItems": 1,
                          "maxItems": 100000
                        }
                      },
                      "required": [
                        "keys"
                      ],
                      "additionalProperties": false
                    }
                  ]
                },
                "right": {
                  "oneOf": [
                    {
                      "type": "number",
                      "minimum": 0,
                      "maximum": 1,
                      "default": 0
                    },
                    {
                      "type": "object",
                      "properties": {
                        "keys": {
                          "type": "array",
                          "items": {
                            "type": "object",
                            "properties": {
                              "at": {
                                "type": "integer",
                                "minimum": -9007199254740991,
                                "maximum": 9007199254740991
                              },
                              "value": {
                                "type": "number",
                                "minimum": 0,
                                "maximum": 1
                              },
                              "toNext": {
                                "type": "string",
                                "enum": [
                                  "hold",
                                  "linear"
                                ]
                              }
                            },
                            "required": [
                              "at",
                              "value",
                              "toNext"
                            ],
                            "additionalProperties": false
                          },
                          "minItems": 1,
                          "maxItems": 100000
                        }
                      },
                      "required": [
                        "keys"
                      ],
                      "additionalProperties": false
                    }
                  ]
                },
                "top": {
                  "oneOf": [
                    {
                      "type": "number",
                      "minimum": 0,
                      "maximum": 1,
                      "default": 0
                    },
                    {
                      "type": "object",
                      "properties": {
                        "keys": {
                          "type": "array",
                          "items": {
                            "type": "object",
                            "properties": {
                              "at": {
                                "type": "integer",
                                "minimum": -9007199254740991,
                                "maximum": 9007199254740991
                              },
                              "value": {
                                "type": "number",
                                "minimum": 0,
                                "maximum": 1
                              },
                              "toNext": {
                                "type": "string",
                                "enum": [
                                  "hold",
                                  "linear"
                                ]
                              }
                            },
                            "required": [
                              "at",
                              "value",
                              "toNext"
                            ],
                            "additionalProperties": false
                          },
                          "minItems": 1,
                          "maxItems": 100000
                        }
                      },
                      "required": [
                        "keys"
                      ],
                      "additionalProperties": false
                    }
                  ]
                },
                "bottom": {
                  "oneOf": [
                    {
                      "type": "number",
                      "minimum": 0,
                      "maximum": 1,
                      "default": 0
                    },
                    {
                      "type": "object",
                      "properties": {
                        "keys": {
                          "type": "array",
                          "items": {
                            "type": "object",
                            "properties": {
                              "at": {
                                "type": "integer",
                                "minimum": -9007199254740991,
                                "maximum": 9007199254740991
                              },
                              "value": {
                                "type": "number",
                                "minimum": 0,
                                "maximum": 1
                              },
                              "toNext": {
                                "type": "string",
                                "enum": [
                                  "hold",
                                  "linear"
                                ]
                              }
                            },
                            "required": [
                              "at",
                              "value",
                              "toNext"
                            ],
                            "additionalProperties": false
                          },
                          "minItems": 1,
                          "maxItems": 100000
                        }
                      },
                      "required": [
                        "keys"
                      ],
                      "additionalProperties": false
                    }
                  ]
                }
              },
              "required": [
                "left",
                "right",
                "top",
                "bottom"
              ],
              "additionalProperties": false
            }
          },
          "required": [
            "type",
            "version",
            "enabled",
            "params"
          ],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "type": {
              "type": "string",
              "minLength": 1,
              "maxLength": 120,
              "pattern": "^[a-z][a-z0-9-]*(\\.[a-z][a-z0-9_-]*)+$",
              "not": {
                "enum": [
                  "core.opacity",
                  "color.exposure",
                  "audio.gain",
                  "core.transform",
                  "core.crop"
                ]
              }
            },
            "version": {
              "type": "string",
              "minLength": 1,
              "maxLength": 64
            },
            "enabled": {
              "type": "boolean"
            },
            "params": {
              "type": "object"
            },
            "packageHash": {
              "type": "string",
              "minLength": 64,
              "maxLength": 64,
              "pattern": "^[a-f0-9]{64}$"
            }
          },
          "required": [
            "type",
            "version",
            "enabled",
            "params",
            "packageHash"
          ],
          "additionalProperties": false
        }
      ]
    },
    "track": {
      "type": "object",
      "properties": {
        "name": {
          "type": "string",
          "minLength": 1,
          "maxLength": 4096
        },
        "kind": {
          "type": "string",
          "enum": [
            "video",
            "audio",
            "caption"
          ]
        },
        "locked": {
          "type": "boolean"
        },
        "enabled": {
          "type": "boolean"
        },
        "mix": {
          "type": "object",
          "properties": {
            "gainDb": {
              "type": "number",
              "minimum": -96,
              "maximum": 24
            },
            "pan": {
              "type": "number",
              "minimum": -1,
              "maximum": 1
            }
          },
          "required": [
            "gainDb",
            "pan"
          ],
          "additionalProperties": false
        },
        "extensions": {
          "type": "object",
          "propertyNames": {
            "type": "string",
            "minLength": 1,
            "maxLength": 120,
            "pattern": "^[a-z][a-z0-9-]*(\\.[a-z][a-z0-9_-]*)+$"
          },
          "additionalProperties": {
            "type": "object"
          }
        }
      },
      "required": [
        "name",
        "kind",
        "locked",
        "enabled"
      ],
      "additionalProperties": false
    },
    "clip": {
      "type": "object",
      "properties": {
        "name": {
          "type": "string",
          "minLength": 1,
          "maxLength": 4096
        },
        "trackId": {
          "type": "string",
          "minLength": 1,
          "maxLength": 80,
          "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
        },
        "source": {
          "oneOf": [
            {
              "type": "object",
              "properties": {
                "kind": {
                  "const": "placeholder"
                },
                "brief": {
                  "type": "string",
                  "minLength": 1,
                  "maxLength": 2048
                },
                "mediaKind": {
                  "type": "string",
                  "enum": [
                    "video",
                    "audio"
                  ]
                }
              },
              "required": [
                "kind",
                "brief",
                "mediaKind"
              ],
              "additionalProperties": false
            },
            {
              "type": "object",
              "properties": {
                "kind": {
                  "const": "asset"
                },
                "assetId": {
                  "type": "string",
                  "minLength": 1,
                  "maxLength": 80,
                  "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
                },
                "streamId": {
                  "type": "string",
                  "minLength": 1,
                  "maxLength": 80,
                  "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
                }
              },
              "required": [
                "kind",
                "assetId",
                "streamId"
              ],
              "additionalProperties": false
            },
            {
              "type": "object",
              "properties": {
                "kind": {
                  "const": "sequence"
                },
                "sequenceId": {
                  "type": "string",
                  "minLength": 1,
                  "maxLength": 80,
                  "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
                }
              },
              "required": [
                "kind",
                "sequenceId"
              ],
              "additionalProperties": false
            },
            {
              "type": "object",
              "properties": {
                "kind": {
                  "const": "text"
                },
                "text": {
                  "type": "string",
                  "minLength": 1,
                  "maxLength": 16384
                },
                "styleId": {
                  "type": "string",
                  "minLength": 1,
                  "maxLength": 80,
                  "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
                }
              },
              "required": [
                "kind",
                "text",
                "styleId"
              ],
              "additionalProperties": false
            }
          ]
        },
        "start": {
          "type": "integer",
          "minimum": 0,
          "maximum": 9007199254740991
        },
        "length": {
          "type": "integer",
          "minimum": 1,
          "maximum": 9007199254740991
        },
        "sourceIn": {
          "type": "object",
          "properties": {
            "n": {
              "type": "integer",
              "minimum": 0,
              "maximum": 9007199254740991
            },
            "d": {
              "type": "integer",
              "minimum": 1,
              "maximum": 9007199254740991
            }
          },
          "required": [
            "n",
            "d"
          ],
          "additionalProperties": false
        },
        "speed": {
          "type": "object",
          "properties": {
            "n": {
              "type": "integer",
              "minimum": 1,
              "maximum": 9007199254740991
            },
            "d": {
              "type": "integer",
              "minimum": 1,
              "maximum": 9007199254740991
            }
          },
          "required": [
            "n",
            "d"
          ],
          "additionalProperties": false
        },
        "enabled": {
          "type": "boolean"
        },
        "effects": {
          "type": "object",
          "propertyNames": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80,
            "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
          },
          "additionalProperties": {
            "$ref": "#/$defs/effect"
          },
          "maxProperties": 100000
        },
        "effectOrder": {
          "type": "array",
          "items": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80,
            "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
          },
          "minItems": 0,
          "maxItems": 100000,
          "uniqueItems": true
        },
        "linkGroup": {
          "type": "string",
          "minLength": 1,
          "maxLength": 80,
          "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
        },
        "extensions": {
          "type": "object",
          "propertyNames": {
            "type": "string",
            "minLength": 1,
            "maxLength": 120,
            "pattern": "^[a-z][a-z0-9-]*(\\.[a-z][a-z0-9_-]*)+$"
          },
          "additionalProperties": {
            "type": "object"
          }
        },
        "fades": {
          "type": "object",
          "properties": {
            "head": {
              "type": "integer",
              "minimum": 1,
              "maximum": 9007199254740991
            },
            "tail": {
              "type": "integer",
              "minimum": 1,
              "maximum": 9007199254740991
            }
          },
          "required": [],
          "additionalProperties": false,
          "minProperties": 1
        }
      },
      "required": [
        "name",
        "trackId",
        "source",
        "start",
        "length",
        "sourceIn",
        "speed",
        "enabled",
        "effects",
        "effectOrder"
      ],
      "additionalProperties": false
    },
    "asset": {
      "type": "object",
      "properties": {
        "name": {
          "type": "string",
          "minLength": 1,
          "maxLength": 4096
        },
        "uri": {
          "type": "string",
          "minLength": 1,
          "maxLength": 4096
        },
        "sha256": {
          "type": "string",
          "minLength": 64,
          "maxLength": 64,
          "pattern": "^[a-f0-9]{64}$"
        },
        "streams": {
          "type": "object",
          "propertyNames": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80,
            "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
          },
          "additionalProperties": {
            "oneOf": [
              {
                "type": "object",
                "properties": {
                  "kind": {
                    "const": "video"
                  },
                  "index": {
                    "type": "integer",
                    "minimum": 0,
                    "maximum": 9007199254740991
                  },
                  "timeBase": {
                    "type": "object",
                    "properties": {
                      "n": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 9007199254740991
                      },
                      "d": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 9007199254740991
                      }
                    },
                    "required": [
                      "n",
                      "d"
                    ],
                    "additionalProperties": false
                  },
                  "duration": {
                    "type": "object",
                    "properties": {
                      "n": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 9007199254740991
                      },
                      "d": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 9007199254740991
                      }
                    },
                    "required": [
                      "n",
                      "d"
                    ],
                    "additionalProperties": false
                  },
                  "width": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 9007199254740991
                  },
                  "height": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 9007199254740991
                  },
                  "nominalFps": {
                    "type": "object",
                    "properties": {
                      "n": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 9007199254740991
                      },
                      "d": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 9007199254740991
                      }
                    },
                    "required": [
                      "n",
                      "d"
                    ],
                    "additionalProperties": false
                  },
                  "cadence": {
                    "type": "string",
                    "enum": [
                      "cfr",
                      "vfr"
                    ]
                  },
                  "color": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": 160
                  },
                  "startOffset": {
                    "type": "object",
                    "properties": {
                      "n": {
                        "type": "integer",
                        "minimum": 0,
                        "maximum": 9007199254740991
                      },
                      "d": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 9007199254740991
                      }
                    },
                    "required": [
                      "n",
                      "d"
                    ],
                    "additionalProperties": false
                  },
                  "indexHash": {
                    "type": "string",
                    "minLength": 64,
                    "maxLength": 64,
                    "pattern": "^[a-f0-9]{64}$"
                  },
                  "conform": {
                    "type": "string",
                    "enum": [
                      "sample",
                      "prepared"
                    ]
                  }
                },
                "required": [
                  "kind",
                  "index",
                  "timeBase",
                  "duration",
                  "width",
                  "height",
                  "nominalFps",
                  "cadence",
                  "color"
                ],
                "additionalProperties": false
              },
              {
                "type": "object",
                "properties": {
                  "kind": {
                    "const": "audio"
                  },
                  "index": {
                    "type": "integer",
                    "minimum": 0,
                    "maximum": 9007199254740991
                  },
                  "timeBase": {
                    "type": "object",
                    "properties": {
                      "n": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 9007199254740991
                      },
                      "d": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 9007199254740991
                      }
                    },
                    "required": [
                      "n",
                      "d"
                    ],
                    "additionalProperties": false
                  },
                  "duration": {
                    "type": "object",
                    "properties": {
                      "n": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 9007199254740991
                      },
                      "d": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 9007199254740991
                      }
                    },
                    "required": [
                      "n",
                      "d"
                    ],
                    "additionalProperties": false
                  },
                  "sampleRate": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 9007199254740991
                  },
                  "channels": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 64
                  },
                  "layout": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": 64
                  },
                  "startOffset": {
                    "type": "object",
                    "properties": {
                      "n": {
                        "type": "integer",
                        "minimum": 0,
                        "maximum": 9007199254740991
                      },
                      "d": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 9007199254740991
                      }
                    },
                    "required": [
                      "n",
                      "d"
                    ],
                    "additionalProperties": false
                  },
                  "sampleCount": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 9007199254740991
                  }
                },
                "required": [
                  "kind",
                  "index",
                  "timeBase",
                  "duration",
                  "sampleRate",
                  "channels",
                  "layout"
                ],
                "additionalProperties": false
              },
              {
                "type": "object",
                "properties": {
                  "kind": {
                    "const": "still"
                  },
                  "width": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 9007199254740991
                  },
                  "height": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 9007199254740991
                  },
                  "color": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": 160
                  }
                },
                "required": [
                  "kind",
                  "width",
                  "height",
                  "color"
                ],
                "additionalProperties": false
              }
            ]
          },
          "maxProperties": 100000,
          "minProperties": 1
        },
        "provenance": {
          "type": "object",
          "properties": {
            "origin": {
              "type": "string",
              "enum": [
                "import",
                "generated",
                "derived"
              ]
            },
            "parents": {
              "type": "array",
              "items": {
                "type": "string",
                "minLength": 1,
                "maxLength": 80,
                "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
              },
              "minItems": 0,
              "maxItems": 100000,
              "uniqueItems": true
            },
            "recipeHash": {
              "type": "string",
              "minLength": 64,
              "maxLength": 64,
              "pattern": "^[a-f0-9]{64}$"
            },
            "provider": {
              "type": "string",
              "minLength": 1,
              "maxLength": 4096
            },
            "model": {
              "type": "string",
              "minLength": 1,
              "maxLength": 4096
            },
            "take": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            }
          },
          "required": [
            "origin",
            "parents"
          ],
          "additionalProperties": false
        },
        "extensions": {
          "type": "object",
          "propertyNames": {
            "type": "string",
            "minLength": 1,
            "maxLength": 120,
            "pattern": "^[a-z][a-z0-9-]*(\\.[a-z][a-z0-9_-]*)+$"
          },
          "additionalProperties": {
            "type": "object"
          }
        },
        "reel": {
          "type": "string",
          "minLength": 1,
          "maxLength": 256
        },
        "sourceTimecode": {
          "type": "object",
          "properties": {
            "startFrame": {
              "type": "integer",
              "minimum": -9007199254740991,
              "maximum": 9007199254740991
            },
            "rate": {
              "type": "object",
              "properties": {
                "n": {
                  "type": "integer",
                  "minimum": 1,
                  "maximum": 9007199254740991
                },
                "d": {
                  "type": "integer",
                  "minimum": 1,
                  "maximum": 9007199254740991
                }
              },
              "required": [
                "n",
                "d"
              ],
              "additionalProperties": false
            },
            "dropFrame": {
              "type": "boolean"
            }
          },
          "required": [
            "startFrame",
            "rate",
            "dropFrame"
          ],
          "additionalProperties": false
        },
        "fingerprint": {
          "type": "string",
          "minLength": 64,
          "maxLength": 64,
          "pattern": "^[a-f0-9]{64}$"
        },
        "essenceHash": {
          "type": "string",
          "minLength": 64,
          "maxLength": 64,
          "pattern": "^[a-f0-9]{64}$"
        }
      },
      "required": [
        "name",
        "uri",
        "sha256",
        "streams",
        "provenance"
      ],
      "additionalProperties": false
    },
    "sequence": {
      "type": "object",
      "properties": {
        "name": {
          "type": "string",
          "minLength": 1,
          "maxLength": 4096
        },
        "fps": {
          "type": "object",
          "properties": {
            "n": {
              "type": "integer",
              "minimum": 1,
              "maximum": 9007199254740991
            },
            "d": {
              "type": "integer",
              "minimum": 1,
              "maximum": 9007199254740991
            }
          },
          "required": [
            "n",
            "d"
          ],
          "additionalProperties": false
        },
        "width": {
          "type": "integer",
          "minimum": 16,
          "maximum": 16384
        },
        "height": {
          "type": "integer",
          "minimum": 16,
          "maximum": 16384
        },
        "trackOrder": {
          "type": "array",
          "items": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80,
            "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
          },
          "minItems": 0,
          "maxItems": 100000,
          "uniqueItems": true
        },
        "tracks": {
          "type": "object",
          "propertyNames": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80,
            "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
          },
          "additionalProperties": {
            "$ref": "#/$defs/track"
          },
          "maxProperties": 100000
        },
        "clips": {
          "type": "object",
          "propertyNames": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80,
            "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
          },
          "additionalProperties": {
            "$ref": "#/$defs/clip"
          },
          "maxProperties": 100000
        },
        "markers": {
          "type": "object",
          "propertyNames": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80,
            "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
          },
          "additionalProperties": {
            "$ref": "#/$defs/marker"
          },
          "maxProperties": 100000
        },
        "transitions": {
          "type": "object",
          "propertyNames": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80,
            "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
          },
          "additionalProperties": {
            "$ref": "#/$defs/transition"
          },
          "maxProperties": 100000
        },
        "extensions": {
          "type": "object",
          "propertyNames": {
            "type": "string",
            "minLength": 1,
            "maxLength": 120,
            "pattern": "^[a-z][a-z0-9-]*(\\.[a-z][a-z0-9_-]*)+$"
          },
          "additionalProperties": {
            "type": "object"
          }
        }
      },
      "required": [
        "name",
        "fps",
        "width",
        "height",
        "trackOrder",
        "tracks",
        "clips",
        "markers",
        "transitions"
      ],
      "additionalProperties": false
    },
    "transition": {
      "type": "object",
      "properties": {
        "kind": {
          "type": "string",
          "enum": [
            "dissolve",
            "equalPower"
          ]
        },
        "left": {
          "type": "string",
          "minLength": 1,
          "maxLength": 80,
          "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
        },
        "right": {
          "type": "string",
          "minLength": 1,
          "maxLength": 80,
          "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
        },
        "before": {
          "type": "integer",
          "minimum": 1,
          "maximum": 9007199254740991
        },
        "after": {
          "type": "integer",
          "minimum": 1,
          "maximum": 9007199254740991
        }
      },
      "required": [
        "kind",
        "left",
        "right",
        "before",
        "after"
      ],
      "additionalProperties": false
    },
    "marker": {
      "type": "object",
      "properties": {
        "label": {
          "type": "string",
          "minLength": 1,
          "maxLength": 4096
        },
        "kind": {
          "type": "string",
          "enum": [
            "note",
            "scene",
            "chapter"
          ]
        },
        "frame": {
          "type": "integer",
          "minimum": 0,
          "maximum": 9007199254740991
        },
        "length": {
          "type": "integer",
          "minimum": 0,
          "maximum": 9007199254740991
        }
      },
      "required": [
        "label",
        "kind",
        "frame",
        "length"
      ],
      "additionalProperties": false
    },
    "style": {
      "type": "object",
      "properties": {
        "family": {
          "type": "string",
          "minLength": 1,
          "maxLength": 4096
        },
        "fontHash": {
          "type": "string",
          "minLength": 64,
          "maxLength": 64,
          "pattern": "^[a-f0-9]{64}$"
        },
        "sizePx": {
          "type": "number",
          "minimum": 1,
          "maximum": 4096
        },
        "rgba": {
          "type": "string",
          "minLength": 1,
          "maxLength": 9,
          "pattern": "^#[0-9a-fA-F]{8}$"
        },
        "align": {
          "type": "string",
          "enum": [
            "left",
            "center",
            "right"
          ]
        }
      },
      "required": [
        "family",
        "fontHash",
        "sizePx",
        "rgba",
        "align"
      ],
      "additionalProperties": false
    },
    "operation": {
      "oneOf": [
        {
          "type": "object",
          "properties": {
            "op": {
              "const": "project.rename"
            },
            "name": {
              "type": "string",
              "minLength": 1,
              "maxLength": 4096
            }
          },
          "required": [
            "op",
            "name"
          ],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "op": {
              "const": "asset.add"
            },
            "assetId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "asset": {
              "$ref": "#/$defs/asset"
            }
          },
          "required": [
            "op",
            "assetId",
            "asset"
          ],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "op": {
              "const": "asset.relink"
            },
            "assetId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "expectedHash": {
              "type": "string",
              "minLength": 64,
              "maxLength": 64,
              "pattern": "^[a-f0-9]{64}$"
            },
            "uri": {
              "type": "string",
              "minLength": 1,
              "maxLength": 4096
            }
          },
          "required": [
            "op",
            "assetId",
            "expectedHash",
            "uri"
          ],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "op": {
              "const": "sequence.add"
            },
            "sequenceId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "sequence": {
              "$ref": "#/$defs/sequence"
            }
          },
          "required": [
            "op",
            "sequenceId",
            "sequence"
          ],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "op": {
              "const": "track.add"
            },
            "sequenceId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "trackId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "track": {
              "$ref": "#/$defs/track"
            },
            "index": {
              "type": "integer",
              "minimum": 0,
              "maximum": 9007199254740991
            }
          },
          "required": [
            "op",
            "sequenceId",
            "trackId",
            "track",
            "index"
          ],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "op": {
              "const": "track.lock"
            },
            "sequenceId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "trackId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "locked": {
              "type": "boolean"
            }
          },
          "required": [
            "op",
            "sequenceId",
            "trackId",
            "locked"
          ],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "op": {
              "const": "track.order"
            },
            "sequenceId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "order": {
              "type": "array",
              "items": {
                "type": "string",
                "minLength": 1,
                "maxLength": 80,
                "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
              },
              "minItems": 0,
              "maxItems": 100000,
              "uniqueItems": true
            }
          },
          "required": [
            "op",
            "sequenceId",
            "order"
          ],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "op": {
              "const": "track.mix"
            },
            "sequenceId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "trackId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "gainDb": {
              "type": "number",
              "minimum": -96,
              "maximum": 24
            },
            "pan": {
              "type": "number",
              "minimum": -1,
              "maximum": 1
            }
          },
          "required": [
            "op",
            "sequenceId",
            "trackId",
            "gainDb",
            "pan"
          ],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "op": {
              "const": "track.enable"
            },
            "sequenceId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "trackId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "enabled": {
              "type": "boolean"
            }
          },
          "required": [
            "op",
            "sequenceId",
            "trackId",
            "enabled"
          ],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "op": {
              "const": "clip.insert"
            },
            "sequenceId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "clipId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "clip": {
              "$ref": "#/$defs/clip"
            },
            "mode": {
              "type": "string",
              "enum": [
                "place",
                "ripple"
              ]
            }
          },
          "required": [
            "op",
            "sequenceId",
            "clipId",
            "clip",
            "mode"
          ],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "op": {
              "const": "clip.move"
            },
            "sequenceId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "clipId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "trackId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "start": {
              "type": "integer",
              "minimum": 0,
              "maximum": 9007199254740991
            }
          },
          "required": [
            "op",
            "sequenceId",
            "clipId",
            "trackId",
            "start"
          ],
          "additionalProperties": false
        },
        {
          "oneOf": [
            {
              "type": "object",
              "properties": {
                "op": {
                  "const": "clip.trim"
                },
                "sequenceId": {
                  "type": "string",
                  "minLength": 1,
                  "maxLength": 80,
                  "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
                },
                "clipId": {
                  "type": "string",
                  "minLength": 1,
                  "maxLength": 80,
                  "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
                },
                "edge": {
                  "type": "string",
                  "enum": [
                    "head",
                    "tail"
                  ]
                },
                "to": {
                  "type": "integer",
                  "minimum": 0,
                  "maximum": 9007199254740991
                },
                "mode": {
                  "type": "string",
                  "enum": [
                    "place",
                    "ripple"
                  ]
                }
              },
              "required": [
                "op",
                "sequenceId",
                "clipId",
                "edge",
                "to",
                "mode"
              ],
              "additionalProperties": false
            },
            {
              "type": "object",
              "properties": {
                "op": {
                  "const": "clip.trim"
                },
                "sequenceId": {
                  "type": "string",
                  "minLength": 1,
                  "maxLength": 80,
                  "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
                },
                "clipId": {
                  "type": "string",
                  "minLength": 1,
                  "maxLength": 80,
                  "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
                },
                "edge": {
                  "type": "string",
                  "enum": [
                    "head",
                    "tail"
                  ]
                },
                "delta": {
                  "type": "integer",
                  "minimum": -9007199254740991,
                  "maximum": 9007199254740991
                },
                "mode": {
                  "type": "string",
                  "enum": [
                    "place",
                    "ripple"
                  ]
                }
              },
              "required": [
                "op",
                "sequenceId",
                "clipId",
                "edge",
                "delta",
                "mode"
              ],
              "additionalProperties": false
            }
          ]
        },
        {
          "type": "object",
          "properties": {
            "op": {
              "const": "clip.split"
            },
            "sequenceId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "clipId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "at": {
              "type": "integer",
              "minimum": 1,
              "maximum": 9007199254740991
            },
            "rightId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            }
          },
          "required": [
            "op",
            "sequenceId",
            "clipId",
            "at",
            "rightId"
          ],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "op": {
              "const": "clip.slip"
            },
            "sequenceId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "clipId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "sourceIn": {
              "type": "object",
              "properties": {
                "n": {
                  "type": "integer",
                  "minimum": 0,
                  "maximum": 9007199254740991
                },
                "d": {
                  "type": "integer",
                  "minimum": 1,
                  "maximum": 9007199254740991
                }
              },
              "required": [
                "n",
                "d"
              ],
              "additionalProperties": false
            }
          },
          "required": [
            "op",
            "sequenceId",
            "clipId",
            "sourceIn"
          ],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "op": {
              "const": "clip.replace"
            },
            "sequenceId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "clipId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "source": {
              "oneOf": [
                {
                  "type": "object",
                  "properties": {
                    "kind": {
                      "const": "placeholder"
                    },
                    "brief": {
                      "type": "string",
                      "minLength": 1,
                      "maxLength": 2048
                    },
                    "mediaKind": {
                      "type": "string",
                      "enum": [
                        "video",
                        "audio"
                      ]
                    }
                  },
                  "required": [
                    "kind",
                    "brief",
                    "mediaKind"
                  ],
                  "additionalProperties": false
                },
                {
                  "type": "object",
                  "properties": {
                    "kind": {
                      "const": "asset"
                    },
                    "assetId": {
                      "type": "string",
                      "minLength": 1,
                      "maxLength": 80,
                      "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
                    },
                    "streamId": {
                      "type": "string",
                      "minLength": 1,
                      "maxLength": 80,
                      "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
                    }
                  },
                  "required": [
                    "kind",
                    "assetId",
                    "streamId"
                  ],
                  "additionalProperties": false
                },
                {
                  "type": "object",
                  "properties": {
                    "kind": {
                      "const": "sequence"
                    },
                    "sequenceId": {
                      "type": "string",
                      "minLength": 1,
                      "maxLength": 80,
                      "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
                    }
                  },
                  "required": [
                    "kind",
                    "sequenceId"
                  ],
                  "additionalProperties": false
                },
                {
                  "type": "object",
                  "properties": {
                    "kind": {
                      "const": "text"
                    },
                    "text": {
                      "type": "string",
                      "minLength": 1,
                      "maxLength": 16384
                    },
                    "styleId": {
                      "type": "string",
                      "minLength": 1,
                      "maxLength": 80,
                      "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
                    }
                  },
                  "required": [
                    "kind",
                    "text",
                    "styleId"
                  ],
                  "additionalProperties": false
                }
              ]
            },
            "sourceIn": {
              "type": "object",
              "properties": {
                "n": {
                  "type": "integer",
                  "minimum": 0,
                  "maximum": 9007199254740991
                },
                "d": {
                  "type": "integer",
                  "minimum": 1,
                  "maximum": 9007199254740991
                }
              },
              "required": [
                "n",
                "d"
              ],
              "additionalProperties": false
            }
          },
          "required": [
            "op",
            "sequenceId",
            "clipId",
            "source",
            "sourceIn"
          ],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "op": {
              "const": "clip.remove"
            },
            "sequenceId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "clipId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "mode": {
              "type": "string",
              "enum": [
                "lift",
                "ripple"
              ]
            }
          },
          "required": [
            "op",
            "sequenceId",
            "clipId",
            "mode"
          ],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "op": {
              "const": "clip.enable"
            },
            "sequenceId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "clipId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "enabled": {
              "type": "boolean"
            }
          },
          "required": [
            "op",
            "sequenceId",
            "clipId",
            "enabled"
          ],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "op": {
              "const": "effect.put"
            },
            "sequenceId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "clipId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "effectId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "effect": {
              "$ref": "#/$defs/effect"
            },
            "index": {
              "type": "integer",
              "minimum": 0,
              "maximum": 9007199254740991
            }
          },
          "required": [
            "op",
            "sequenceId",
            "clipId",
            "effectId",
            "effect",
            "index"
          ],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "op": {
              "const": "effect.remove"
            },
            "sequenceId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "clipId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "effectId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            }
          },
          "required": [
            "op",
            "sequenceId",
            "clipId",
            "effectId"
          ],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "op": {
              "const": "marker.put"
            },
            "sequenceId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "markerId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "marker": {
              "$ref": "#/$defs/marker"
            }
          },
          "required": [
            "op",
            "sequenceId",
            "markerId",
            "marker"
          ],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "op": {
              "const": "marker.remove"
            },
            "sequenceId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "markerId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            }
          },
          "required": [
            "op",
            "sequenceId",
            "markerId"
          ],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "op": {
              "const": "transition.put"
            },
            "sequenceId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "transitionId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "transition": {
              "$ref": "#/$defs/transition"
            }
          },
          "required": [
            "op",
            "sequenceId",
            "transitionId",
            "transition"
          ],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "op": {
              "const": "transition.remove"
            },
            "sequenceId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "transitionId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            }
          },
          "required": [
            "op",
            "sequenceId",
            "transitionId"
          ],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "op": {
              "const": "style.put"
            },
            "styleId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "style": {
              "$ref": "#/$defs/style"
            }
          },
          "required": [
            "op",
            "styleId",
            "style"
          ],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "op": {
              "const": "clip.rename"
            },
            "sequenceId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "clipId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "name": {
              "type": "string",
              "minLength": 1,
              "maxLength": 4096
            }
          },
          "required": [
            "op",
            "sequenceId",
            "clipId",
            "name"
          ],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "op": {
              "const": "clip.speed"
            },
            "sequenceId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "clipId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "speed": {
              "type": "object",
              "properties": {
                "n": {
                  "type": "integer",
                  "minimum": 1,
                  "maximum": 9007199254740991
                },
                "d": {
                  "type": "integer",
                  "minimum": 1,
                  "maximum": 9007199254740991
                }
              },
              "required": [
                "n",
                "d"
              ],
              "additionalProperties": false
            }
          },
          "required": [
            "op",
            "sequenceId",
            "clipId",
            "speed"
          ],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "op": {
              "const": "clip.link"
            },
            "sequenceId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "clipId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "linkGroup": {
              "oneOf": [
                {
                  "type": "string",
                  "minLength": 1,
                  "maxLength": 80,
                  "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
                },
                {
                  "type": "null"
                }
              ]
            }
          },
          "required": [
            "op",
            "sequenceId",
            "clipId",
            "linkGroup"
          ],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "op": {
              "const": "clip.fade"
            },
            "sequenceId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "clipId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "edge": {
              "type": "string",
              "enum": [
                "head",
                "tail"
              ]
            },
            "length": {
              "type": "integer",
              "minimum": 0,
              "maximum": 9007199254740991
            }
          },
          "required": [
            "op",
            "sequenceId",
            "clipId",
            "edge",
            "length"
          ],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "op": {
              "const": "effect.param"
            },
            "sequenceId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "clipId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "effectId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "param": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "value": {
              "oneOf": [
                {
                  "type": "number",
                  "minimum": -3600,
                  "maximum": 3600
                },
                {
                  "type": "object",
                  "properties": {
                    "keys": {
                      "type": "array",
                      "items": {
                        "type": "object",
                        "properties": {
                          "at": {
                            "type": "integer",
                            "minimum": -9007199254740991,
                            "maximum": 9007199254740991
                          },
                          "value": {
                            "type": "number",
                            "minimum": -3600,
                            "maximum": 3600
                          },
                          "toNext": {
                            "type": "string",
                            "enum": [
                              "hold",
                              "linear"
                            ]
                          }
                        },
                        "required": [
                          "at",
                          "value",
                          "toNext"
                        ],
                        "additionalProperties": false
                      },
                      "minItems": 1,
                      "maxItems": 100000
                    }
                  },
                  "required": [
                    "keys"
                  ],
                  "additionalProperties": false
                }
              ]
            }
          },
          "required": [
            "op",
            "sequenceId",
            "clipId",
            "effectId",
            "param",
            "value"
          ],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "op": {
              "const": "asset.remove"
            },
            "assetId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            }
          },
          "required": [
            "op",
            "assetId"
          ],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "op": {
              "const": "sequence.remove"
            },
            "sequenceId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            }
          },
          "required": [
            "op",
            "sequenceId"
          ],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "op": {
              "const": "style.remove"
            },
            "styleId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            }
          },
          "required": [
            "op",
            "styleId"
          ],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "op": {
              "const": "track.remove"
            },
            "sequenceId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "trackId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            }
          },
          "required": [
            "op",
            "sequenceId",
            "trackId"
          ],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "op": {
              "const": "sequence.time"
            },
            "sequenceId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80,
              "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
            },
            "mode": {
              "type": "string",
              "enum": [
                "insert",
                "remove"
              ]
            },
            "atFrame": {
              "type": "integer",
              "minimum": 0,
              "maximum": 9007199254740991
            },
            "frameCount": {
              "type": "integer",
              "minimum": 1,
              "maximum": 9007199254740991
            }
          },
          "required": [
            "op",
            "sequenceId",
            "mode",
            "atFrame",
            "frameCount"
          ],
          "additionalProperties": false
        }
      ]
    }
  }
}
```

### D. schemas/receipt.schema.json

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "$id": "urn:ovp:receipt:4.0.0-draft.1",
  "type": "object",
  "properties": {
    "actor": {
      "type": "string",
      "minLength": 1,
      "maxLength": 128
    },
    "timestamp": {
      "type": "string",
      "minLength": 1,
      "maxLength": 40
    },
    "resultDigest": {
      "type": "string",
      "minLength": 64,
      "maxLength": 64,
      "pattern": "^[a-f0-9]{64}$"
    },
    "status": {
      "type": "string",
      "enum": [
        "committed",
        "valid",
        "unchanged"
      ]
    },
    "transactionId": {
      "type": "string",
      "minLength": 1,
      "maxLength": 80,
      "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
    },
    "previousRevision": {
      "type": "integer",
      "minimum": 0,
      "maximum": 9007199254740991
    },
    "revision": {
      "type": "integer",
      "minimum": 0,
      "maximum": 9007199254740991
    },
    "paths": {
      "type": "array",
      "items": {
        "type": "string",
        "minLength": 1,
        "maxLength": 500
      },
      "minItems": 0,
      "maxItems": 100000
    },
    "rebasedFrom": {
      "type": "integer",
      "minimum": 0,
      "maximum": 9007199254740991
    },
    "runId": {
      "type": "string",
      "minLength": 1,
      "maxLength": 80,
      "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
    },
    "approvedBy": {
      "type": "string",
      "minLength": 1,
      "maxLength": 128
    },
    "pathCount": {
      "type": "integer",
      "minimum": 0,
      "maximum": 9007199254740991
    },
    "branchId": {
      "type": "string",
      "minLength": 1,
      "maxLength": 80,
      "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
    }
  },
  "required": [
    "actor",
    "timestamp",
    "resultDigest",
    "status",
    "transactionId",
    "previousRevision",
    "revision",
    "paths"
  ],
  "additionalProperties": false
}
```

### E. schemas/error.schema.json

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "$id": "urn:ovp:error:4.0.0-draft.1",
  "type": "object",
  "properties": {
    "code": {
      "type": "string",
      "enum": [
        "APPROVAL_REQUIRED",
        "CANCELLED",
        "CLAIM_CONFLICT",
        "CYCLE_OR_DEPTH",
        "DETACH_TRANSITION",
        "DUPLICATE_KEY",
        "DUPLICATE_STREAM",
        "EFFECT_TARGET",
        "EFFECT_UNAVAILABLE",
        "EMPTY_CLIP",
        "HASH_MISMATCH",
        "ID_REUSE",
        "INVALID_CURVE",
        "INVALID_FADE",
        "INVALID_INPUT",
        "INVALID_MIX",
        "INVALID_ORDER",
        "INVALID_TRANSITION",
        "IN_USE",
        "IO_FAILURE",
        "LINK_AMBIGUOUS",
        "MEDIA_MISSING",
        "MISSING_DURATION",
        "MISSING_INDEX",
        "NESTED_RATE",
        "NONCANONICAL_RATIONAL",
        "NOT_FOUND",
        "NO_HANDLES",
        "NO_UNDO",
        "NUMBER_RANGE",
        "OVERLAP",
        "PERMISSION_DENIED",
        "PLACEHOLDER_UNRESOLVED",
        "REVERT_CONFLICT",
        "REVISION_CONFLICT",
        "SCHEMA_INVALID",
        "SCOPE",
        "SOURCE_OUT_OF_RANGE",
        "STALE_REVIEW",
        "STATIC_TIME",
        "STREAM_TYPE",
        "TIME_CROSSING",
        "TRACK_KIND",
        "TRACK_LOCKED",
        "TRANSITION_OVERLAP",
        "UNSUPPORTED_FEATURE",
        "WORKER_CRASH"
      ]
    },
    "message": {
      "type": "string",
      "minLength": 1,
      "maxLength": 1000
    },
    "retryable": {
      "type": "boolean"
    },
    "currentRevision": {
      "type": "integer",
      "minimum": 0,
      "maximum": 9007199254740991
    },
    "path": {
      "type": "string",
      "minLength": 1,
      "maxLength": 500
    },
    "operationIndex": {
      "type": "integer",
      "minimum": 0,
      "maximum": 9007199254740991
    },
    "paths": {
      "type": "array",
      "items": {
        "type": "string",
        "minLength": 1,
        "maxLength": 500
      },
      "minItems": 0,
      "maxItems": 100000
    },
    "ranges": {
      "type": "array",
      "items": {
        "type": "object",
        "properties": {
          "sequenceId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80,
            "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
          },
          "unit": {
            "type": "string",
            "enum": [
              "frame",
              "sample"
            ]
          },
          "start": {
            "type": "integer",
            "minimum": 0,
            "maximum": 9007199254740991
          },
          "end": {
            "type": "integer",
            "minimum": 1,
            "maximum": 9007199254740991
          },
          "trackId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80,
            "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
          }
        },
        "required": [
          "sequenceId",
          "unit",
          "start",
          "end"
        ],
        "additionalProperties": false
      },
      "minItems": 0,
      "maxItems": 100000
    },
    "moreChanges": {
      "type": "boolean"
    }
  },
  "required": [
    "code",
    "message",
    "retryable"
  ],
  "additionalProperties": false
}
```

### F. schemas/plugin.schema.json

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "$id": "urn:ovp:plugin:4.0.0-draft.1",
  "type": "object",
  "properties": {
    "apiVersion": {
      "const": "4.0.0-draft.1"
    },
    "id": {
      "type": "string",
      "minLength": 1,
      "maxLength": 120,
      "pattern": "^[a-z][a-z0-9-]*(\\.[a-z][a-z0-9_-]*)+$"
    },
    "version": {
      "type": "string",
      "minLength": 1,
      "maxLength": 64
    },
    "name": {
      "type": "string",
      "minLength": 1,
      "maxLength": 128
    },
    "license": {
      "type": "string",
      "minLength": 1,
      "maxLength": 120
    },
    "kind": {
      "type": "string",
      "enum": [
        "effect",
        "provider",
        "macro"
      ]
    },
    "permissions": {
      "type": "array",
      "items": {
        "type": "string",
        "enum": [
          "frame.read",
          "frame.write",
          "asset.read",
          "proposal.write",
          "provider.call"
        ]
      },
      "minItems": 0,
      "maxItems": 100000,
      "uniqueItems": true
    },
    "entry": {
      "type": "object",
      "properties": {
        "runtime": {
          "type": "string",
          "enum": [
            "process",
            "declarative"
          ]
        },
        "component": {
          "type": "string",
          "minLength": 1,
          "maxLength": 80,
          "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
        }
      },
      "required": [
        "runtime",
        "component"
      ],
      "additionalProperties": false
    },
    "controls": {
      "type": "object",
      "propertyNames": {
        "type": "string",
        "minLength": 1,
        "maxLength": 80,
        "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
      },
      "additionalProperties": {
        "type": "object",
        "properties": {
          "label": {
            "type": "string",
            "minLength": 1,
            "maxLength": 100
          },
          "type": {
            "type": "string",
            "enum": [
              "slider",
              "toggle",
              "select",
              "color",
              "number"
            ]
          },
          "unit": {
            "type": "string",
            "minLength": 1,
            "maxLength": 40
          },
          "min": {
            "type": "number"
          },
          "max": {
            "type": "number"
          },
          "step": {
            "type": "number",
            "exclusiveMinimum": 0
          },
          "choices": {
            "type": "array",
            "items": {
              "type": "string",
              "minLength": 1,
              "maxLength": 80
            },
            "minItems": 0,
            "maxItems": 100000
          }
        },
        "required": [
          "label",
          "type",
          "unit"
        ],
        "additionalProperties": false
      },
      "maxProperties": 100000
    }
  },
  "required": [
    "apiVersion",
    "id",
    "version",
    "name",
    "license",
    "kind",
    "permissions",
    "entry",
    "controls"
  ],
  "additionalProperties": false
}
```

### G. schemas/job-intent.schema.json

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "$id": "urn:ovp:job-intent:4.0.0-draft.1",
  "type": "object",
  "properties": {
    "providerId": {
      "type": "string",
      "minLength": 1,
      "maxLength": 80,
      "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
    },
    "action": {
      "type": "string",
      "minLength": 1,
      "maxLength": 120,
      "pattern": "^[a-z][a-z0-9-]*(\\.[a-z][a-z0-9_-]*)+$"
    },
    "inputs": {
      "type": "array",
      "items": {
        "type": "object",
        "properties": {
          "assetId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80,
            "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
          },
          "hash": {
            "type": "string",
            "minLength": 64,
            "maxLength": 64,
            "pattern": "^[a-f0-9]{64}$"
          },
          "streamId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80,
            "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
          }
        },
        "required": [
          "assetId",
          "hash",
          "streamId"
        ],
        "additionalProperties": false
      },
      "minItems": 0,
      "maxItems": 100000
    },
    "settings": {
      "type": "object"
    },
    "revision": {
      "type": "integer",
      "minimum": 0,
      "maximum": 9007199254740991
    },
    "maxCostMicros": {
      "type": "integer",
      "minimum": 0,
      "maximum": 9007199254740991
    },
    "currency": {
      "type": "string",
      "enum": [
        "USD",
        "EUR"
      ]
    },
    "egress": {
      "type": "string",
      "enum": [
        "local",
        "remote"
      ]
    }
  },
  "required": [
    "providerId",
    "action",
    "inputs",
    "settings",
    "revision",
    "maxCostMicros",
    "currency",
    "egress"
  ],
  "additionalProperties": false
}
```

### H. schemas/handoff.schema.json

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "$id": "urn:ovp:handoff:4.0.0-draft.1",
  "type": "object",
  "properties": {
    "projectId": {
      "type": "string",
      "minLength": 1,
      "maxLength": 80,
      "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
    },
    "branchId": {
      "type": "string",
      "minLength": 1,
      "maxLength": 80,
      "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
    },
    "requestId": {
      "type": "string",
      "minLength": 1,
      "maxLength": 80,
      "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
    },
    "baseRevision": {
      "type": "integer",
      "minimum": 0,
      "maximum": 9007199254740991
    },
    "sequenceId": {
      "type": "string",
      "minLength": 1,
      "maxLength": 80,
      "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
    },
    "clipId": {
      "type": "string",
      "minLength": 1,
      "maxLength": 80,
      "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
    },
    "inputHash": {
      "type": "string",
      "minLength": 64,
      "maxLength": 64,
      "pattern": "^[a-f0-9]{64}$"
    },
    "sourceIn": {
      "type": "object",
      "properties": {
        "n": {
          "type": "integer",
          "minimum": 0,
          "maximum": 9007199254740991
        },
        "d": {
          "type": "integer",
          "minimum": 1,
          "maximum": 9007199254740991
        }
      },
      "required": [
        "n",
        "d"
      ],
      "additionalProperties": false
    },
    "payloadHash": {
      "type": "string",
      "minLength": 64,
      "maxLength": 64,
      "pattern": "^[a-f0-9]{64}$"
    },
    "payload": {
      "oneOf": [
        {
          "type": "object",
          "properties": {
            "kind": {
              "const": "picture"
            },
            "frame": {
              "type": "integer",
              "minimum": 0,
              "maximum": 9007199254740991
            },
            "width": {
              "type": "integer",
              "minimum": 1,
              "maximum": 9007199254740991
            },
            "height": {
              "type": "integer",
              "minimum": 1,
              "maximum": 9007199254740991
            },
            "space": {
              "type": "string",
              "minLength": 1,
              "maxLength": 4096
            }
          },
          "required": [
            "kind",
            "frame",
            "width",
            "height",
            "space"
          ],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "kind": {
              "const": "audio"
            },
            "firstSample": {
              "type": "integer",
              "minimum": 0,
              "maximum": 9007199254740991
            },
            "lengthSamples": {
              "type": "integer",
              "minimum": 1,
              "maximum": 9007199254740991
            },
            "sampleRate": {
              "const": 48000
            },
            "layout": {
              "type": "string",
              "minLength": 1,
              "maxLength": 4096
            },
            "preRollSamples": {
              "type": "integer",
              "minimum": 0,
              "maximum": 9007199254740991
            },
            "postRollSamples": {
              "type": "integer",
              "minimum": 0,
              "maximum": 9007199254740991
            }
          },
          "required": [
            "kind",
            "firstSample",
            "lengthSamples",
            "sampleRate",
            "layout",
            "preRollSamples",
            "postRollSamples"
          ],
          "additionalProperties": false
        }
      ]
    }
  },
  "required": [
    "projectId",
    "branchId",
    "requestId",
    "baseRevision",
    "sequenceId",
    "clipId",
    "inputHash",
    "sourceIn",
    "payloadHash",
    "payload"
  ],
  "additionalProperties": false
}
```

### I. schemas/proposal.schema.json

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "$id": "urn:ovp:proposal:4.0.0-draft.1",
  "type": "object",
  "properties": {
    "projectId": {
      "type": "string",
      "minLength": 1,
      "maxLength": 80,
      "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
    },
    "branchId": {
      "type": "string",
      "minLength": 1,
      "maxLength": 80,
      "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
    },
    "proposalId": {
      "type": "string",
      "minLength": 1,
      "maxLength": 80,
      "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
    },
    "runId": {
      "type": "string",
      "minLength": 1,
      "maxLength": 80,
      "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
    },
    "author": {
      "type": "string",
      "minLength": 1,
      "maxLength": 128
    },
    "baseRevision": {
      "type": "integer",
      "minimum": 0,
      "maximum": 9007199254740991
    },
    "status": {
      "type": "string",
      "enum": [
        "pending",
        "accepted",
        "rejected"
      ]
    },
    "transactionDigest": {
      "type": "string",
      "minLength": 64,
      "maxLength": 64,
      "pattern": "^[a-f0-9]{64}$"
    },
    "reviewer": {
      "type": "string",
      "minLength": 1,
      "maxLength": 128
    },
    "reason": {
      "type": "string",
      "minLength": 1,
      "maxLength": 1000
    },
    "receipt": {
      "type": "object",
      "properties": {
        "actor": {
          "type": "string",
          "minLength": 1,
          "maxLength": 128
        },
        "timestamp": {
          "type": "string",
          "minLength": 1,
          "maxLength": 40
        },
        "resultDigest": {
          "type": "string",
          "minLength": 64,
          "maxLength": 64,
          "pattern": "^[a-f0-9]{64}$"
        },
        "status": {
          "type": "string",
          "enum": [
            "committed",
            "valid",
            "unchanged"
          ]
        },
        "transactionId": {
          "type": "string",
          "minLength": 1,
          "maxLength": 80,
          "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
        },
        "previousRevision": {
          "type": "integer",
          "minimum": 0,
          "maximum": 9007199254740991
        },
        "revision": {
          "type": "integer",
          "minimum": 0,
          "maximum": 9007199254740991
        },
        "paths": {
          "type": "array",
          "items": {
            "type": "string",
            "minLength": 1,
            "maxLength": 500
          },
          "minItems": 0,
          "maxItems": 100000
        },
        "rebasedFrom": {
          "type": "integer",
          "minimum": 0,
          "maximum": 9007199254740991
        },
        "runId": {
          "type": "string",
          "minLength": 1,
          "maxLength": 80,
          "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
        },
        "approvedBy": {
          "type": "string",
          "minLength": 1,
          "maxLength": 128
        },
        "pathCount": {
          "type": "integer",
          "minimum": 0,
          "maximum": 9007199254740991
        },
        "branchId": {
          "type": "string",
          "minLength": 1,
          "maxLength": 80,
          "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
        }
      },
      "required": [
        "actor",
        "timestamp",
        "resultDigest",
        "status",
        "transactionId",
        "previousRevision",
        "revision",
        "paths"
      ],
      "additionalProperties": false
    }
  },
  "required": [
    "projectId",
    "branchId",
    "proposalId",
    "runId",
    "author",
    "baseRevision",
    "status",
    "transactionDigest"
  ],
  "additionalProperties": false
}
```

### J. schemas/intent.schema.json

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "$id": "urn:ovp:intent:4.0.0-draft.1",
  "oneOf": [
    {
      "type": "object",
      "properties": {
        "kind": {
          "const": "trim.linked"
        },
        "sequenceId": {
          "type": "string",
          "minLength": 1,
          "maxLength": 80,
          "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
        },
        "clipId": {
          "type": "string",
          "minLength": 1,
          "maxLength": 80,
          "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
        },
        "edge": {
          "type": "string",
          "enum": [
            "head",
            "tail"
          ]
        },
        "toFrame": {
          "type": "integer",
          "minimum": 0,
          "maximum": 9007199254740991
        },
        "mode": {
          "type": "string",
          "enum": [
            "place",
            "ripple"
          ]
        }
      },
      "required": [
        "kind",
        "sequenceId",
        "clipId",
        "edge",
        "toFrame"
      ],
      "additionalProperties": false
    },
    {
      "type": "object",
      "properties": {
        "kind": {
          "const": "trim.linked"
        },
        "sequenceId": {
          "type": "string",
          "minLength": 1,
          "maxLength": 80,
          "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
        },
        "clipId": {
          "type": "string",
          "minLength": 1,
          "maxLength": 80,
          "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
        },
        "edge": {
          "type": "string",
          "enum": [
            "head",
            "tail"
          ]
        },
        "deltaFrames": {
          "type": "integer",
          "minimum": -9007199254740991,
          "maximum": 9007199254740991
        },
        "mode": {
          "type": "string",
          "enum": [
            "place",
            "ripple"
          ]
        }
      },
      "required": [
        "kind",
        "sequenceId",
        "clipId",
        "edge",
        "deltaFrames"
      ],
      "additionalProperties": false
    },
    {
      "type": "object",
      "properties": {
        "kind": {
          "const": "move.linked"
        },
        "sequenceId": {
          "type": "string",
          "minLength": 1,
          "maxLength": 80,
          "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
        },
        "clipId": {
          "type": "string",
          "minLength": 1,
          "maxLength": 80,
          "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
        },
        "toStartFrame": {
          "type": "integer",
          "minimum": 0,
          "maximum": 9007199254740991
        },
        "targetTrackId": {
          "type": "string",
          "minLength": 1,
          "maxLength": 80,
          "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
        }
      },
      "required": [
        "kind",
        "sequenceId",
        "clipId",
        "toStartFrame"
      ],
      "additionalProperties": false
    },
    {
      "type": "object",
      "properties": {
        "kind": {
          "const": "split.linked"
        },
        "sequenceId": {
          "type": "string",
          "minLength": 1,
          "maxLength": 80,
          "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
        },
        "clipId": {
          "type": "string",
          "minLength": 1,
          "maxLength": 80,
          "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
        },
        "atFrame": {
          "type": "integer",
          "minimum": 1,
          "maximum": 9007199254740991
        },
        "rightIds": {
          "type": "object",
          "propertyNames": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80,
            "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
          },
          "additionalProperties": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80,
            "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
          },
          "minProperties": 1,
          "maxProperties": 1000
        }
      },
      "required": [
        "kind",
        "sequenceId",
        "clipId",
        "atFrame",
        "rightIds"
      ],
      "additionalProperties": false
    },
    {
      "type": "object",
      "properties": {
        "kind": {
          "const": "remove.linked"
        },
        "sequenceId": {
          "type": "string",
          "minLength": 1,
          "maxLength": 80,
          "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
        },
        "clipId": {
          "type": "string",
          "minLength": 1,
          "maxLength": 80,
          "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
        },
        "mode": {
          "type": "string",
          "enum": [
            "lift",
            "ripple"
          ]
        }
      },
      "required": [
        "kind",
        "sequenceId",
        "clipId",
        "mode"
      ],
      "additionalProperties": false
    },
    {
      "type": "object",
      "properties": {
        "kind": {
          "const": "roll.cut"
        },
        "sequenceId": {
          "type": "string",
          "minLength": 1,
          "maxLength": 80,
          "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
        },
        "leftClipId": {
          "type": "string",
          "minLength": 1,
          "maxLength": 80,
          "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
        },
        "rightClipId": {
          "type": "string",
          "minLength": 1,
          "maxLength": 80,
          "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
        },
        "toFrame": {
          "type": "integer",
          "minimum": 0,
          "maximum": 9007199254740991
        },
        "includeLinked": {
          "type": "boolean"
        }
      },
      "required": [
        "kind",
        "sequenceId",
        "leftClipId",
        "rightClipId",
        "toFrame"
      ],
      "additionalProperties": false
    }
  ]
}
```

### K. schemas/index.schema.json

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "$id": "urn:ovp:index:4.0.0-draft.1",
  "type": "object",
  "properties": {
    "version": {
      "const": 1
    },
    "assetHash": {
      "type": "string",
      "minLength": 64,
      "maxLength": 64,
      "pattern": "^[a-f0-9]{64}$"
    },
    "streamId": {
      "type": "string",
      "minLength": 1,
      "maxLength": 80,
      "pattern": "^[a-zA-Z][a-zA-Z0-9_-]*$"
    },
    "timeBase": {
      "type": "object",
      "properties": {
        "n": {
          "type": "integer",
          "minimum": 1,
          "maximum": 9007199254740991
        },
        "d": {
          "type": "integer",
          "minimum": 1,
          "maximum": 9007199254740991
        }
      },
      "required": [
        "n",
        "d"
      ],
      "additionalProperties": false
    },
    "origin": {
      "type": "integer",
      "minimum": -9007199254740991,
      "maximum": 9007199254740991
    },
    "endExclusive": {
      "type": "integer",
      "minimum": -9007199254740991,
      "maximum": 9007199254740991
    },
    "pts": {
      "type": "array",
      "items": {
        "type": "integer",
        "minimum": -9007199254740991,
        "maximum": 9007199254740991
      },
      "minItems": 1,
      "maxItems": 10000000
    }
  },
  "required": [
    "version",
    "assetHash",
    "streamId",
    "timeBase",
    "origin",
    "endExclusive",
    "pts"
  ],
  "additionalProperties": false
}
```

### L. schemas/mcp-tools.json

```json
{
  "tools": [
    {
      "name": "project_inspect",
      "description": "Read head, branches and capabilities.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "projectId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          },
          "branchId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          }
        },
        "required": [
          "projectId",
          "branchId"
        ],
        "additionalProperties": false
      }
    },
    {
      "name": "timeline_query",
      "description": "Read clips with explicit frame or sample units.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "projectId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          },
          "branchId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          },
          "revision": {
            "type": "integer",
            "minimum": 0,
            "maximum": 9007199254740991
          },
          "sequenceId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          },
          "startFrame": {
            "type": "integer",
            "minimum": 0,
            "maximum": 9007199254740991
          },
          "endFrame": {
            "type": "integer",
            "minimum": 1,
            "maximum": 9007199254740991
          },
          "cursor": {
            "type": "string",
            "minLength": 1,
            "maxLength": 256
          },
          "limit": {
            "type": "integer",
            "minimum": 1,
            "maximum": 100
          }
        },
        "required": [
          "projectId",
          "branchId",
          "revision",
          "sequenceId",
          "startFrame",
          "endFrame"
        ],
        "additionalProperties": false
      }
    },
    {
      "name": "history_list",
      "description": "Recent commits, actors and run IDs.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "projectId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          },
          "branchId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          },
          "beforeRevision": {
            "type": "integer",
            "minimum": 0,
            "maximum": 9007199254740991
          }
        },
        "required": [
          "projectId",
          "branchId"
        ],
        "additionalProperties": false
      }
    },
    {
      "name": "project_diff",
      "description": "Read changes between two revisions.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "projectId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          },
          "branchId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          },
          "fromRevision": {
            "type": "integer",
            "minimum": 0,
            "maximum": 9007199254740991
          },
          "toRevision": {
            "type": "integer",
            "minimum": 0,
            "maximum": 9007199254740991
          },
          "cursor": {
            "type": "string",
            "minLength": 1,
            "maxLength": 256
          }
        },
        "required": [
          "projectId",
          "branchId",
          "fromRevision",
          "toRevision"
        ],
        "additionalProperties": false
      }
    },
    {
      "name": "edit_compile",
      "description": "Expand an editorial intent into typed operations for review.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "projectId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          },
          "branchId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          },
          "baseRevision": {
            "type": "integer",
            "minimum": 0,
            "maximum": 9007199254740991
          },
          "transactionId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          },
          "intent": {
            "type": "object",
            "properties": {
              "kind": {
                "type": "string",
                "enum": [
                  "trim.linked",
                  "move.linked",
                  "split.linked",
                  "remove.linked",
                  "roll.cut"
                ]
              },
              "sequenceId": {
                "type": "string",
                "minLength": 1,
                "maxLength": 80
              },
              "clipId": {
                "type": "string",
                "minLength": 1,
                "maxLength": 80
              },
              "leftClipId": {
                "type": "string",
                "minLength": 1,
                "maxLength": 80
              },
              "rightClipId": {
                "type": "string",
                "minLength": 1,
                "maxLength": 80
              },
              "edge": {
                "type": "string",
                "enum": [
                  "head",
                  "tail"
                ]
              },
              "toFrame": {
                "type": "integer",
                "minimum": 0,
                "maximum": 9007199254740991
              },
              "deltaFrames": {
                "type": "integer",
                "minimum": -9007199254740991,
                "maximum": 9007199254740991
              },
              "toStartFrame": {
                "type": "integer",
                "minimum": 0,
                "maximum": 9007199254740991
              },
              "targetTrackId": {
                "type": "string",
                "minLength": 1,
                "maxLength": 80
              },
              "atFrame": {
                "type": "integer",
                "minimum": 1,
                "maximum": 9007199254740991
              },
              "rightIds": {
                "type": "object",
                "additionalProperties": {
                  "type": "string",
                  "minLength": 1,
                  "maxLength": 80
                }
              },
              "mode": {
                "type": "string",
                "enum": [
                  "place",
                  "ripple",
                  "lift"
                ]
              },
              "includeLinked": {
                "type": "boolean"
              }
            },
            "required": [
              "kind",
              "sequenceId"
            ],
            "additionalProperties": false
          }
        },
        "required": [
          "projectId",
          "branchId",
          "baseRevision",
          "transactionId",
          "intent"
        ],
        "additionalProperties": false
      }
    },
    {
      "name": "schema_get",
      "description": "Fetch one operation or contract by name.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "name": {
            "type": "string",
            "minLength": 1,
            "maxLength": 128
          }
        },
        "required": [
          "name"
        ],
        "additionalProperties": false
      }
    },
    {
      "name": "project_validate",
      "description": "Dry-run one full transaction without writing.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "transaction": {
            "type": "object",
            "required": [
              "apiVersion",
              "projectId",
              "branchId",
              "transactionId",
              "baseRevision",
              "operations",
              "description"
            ]
          }
        },
        "required": [
          "transaction"
        ],
        "additionalProperties": false
      }
    },
    {
      "name": "project_commit",
      "description": "Direct authorized branch write only.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "transaction": {
            "type": "object",
            "required": [
              "apiVersion",
              "projectId",
              "branchId",
              "transactionId",
              "baseRevision",
              "operations",
              "description"
            ]
          }
        },
        "required": [
          "transaction"
        ],
        "additionalProperties": false
      }
    },
    {
      "name": "proposal_stage",
      "description": "Save an immutable proposal from an agent run.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "transaction": {
            "type": "object",
            "required": [
              "apiVersion",
              "projectId",
              "branchId",
              "transactionId",
              "baseRevision",
              "operations",
              "description"
            ]
          },
          "runId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          },
          "proposalId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          }
        },
        "required": [
          "transaction",
          "runId",
          "proposalId"
        ],
        "additionalProperties": false
      }
    },
    {
      "name": "proposal_get",
      "description": "Poll proposal status and reviewer feedback.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "projectId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          },
          "branchId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          },
          "proposalId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          }
        },
        "required": [
          "projectId",
          "branchId",
          "proposalId"
        ],
        "additionalProperties": false
      }
    },
    {
      "name": "proposal_list",
      "description": "List proposals by target branch.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "projectId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          },
          "branchId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          },
          "cursor": {
            "type": "string",
            "minLength": 1,
            "maxLength": 256
          }
        },
        "required": [
          "projectId",
          "branchId"
        ],
        "additionalProperties": false
      }
    },
    {
      "name": "proposal_review",
      "description": "Revalidate and return a fresh review digest.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "projectId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          },
          "branchId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          },
          "proposalId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          }
        },
        "required": [
          "projectId",
          "branchId",
          "proposalId"
        ],
        "additionalProperties": false
      }
    },
    {
      "name": "proposal_decide",
      "description": "Reviewer only. Bind approval or rejection to current review.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "projectId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          },
          "branchId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          },
          "proposalId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          },
          "reviewDigest": {
            "type": "string",
            "minLength": 64,
            "maxLength": 64,
            "pattern": "^[a-f0-9]{64}$"
          },
          "expectedRevision": {
            "type": "integer",
            "minimum": 0,
            "maximum": 9007199254740991
          },
          "decision": {
            "type": "string",
            "enum": [
              "accept",
              "reject"
            ]
          },
          "reason": {
            "type": "string",
            "minLength": 1,
            "maxLength": 1000
          }
        },
        "required": [
          "projectId",
          "branchId",
          "proposalId",
          "reviewDigest",
          "expectedRevision",
          "decision",
          "reason"
        ],
        "additionalProperties": false
      }
    },
    {
      "name": "run_revert",
      "description": "Propose selective reversal preserving independent edits.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "projectId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          },
          "branchId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          },
          "runId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          },
          "expectedRevision": {
            "type": "integer",
            "minimum": 0,
            "maximum": 9007199254740991
          },
          "transactionId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          }
        },
        "required": [
          "projectId",
          "branchId",
          "runId",
          "expectedRevision"
        ],
        "additionalProperties": false
      }
    },
    {
      "name": "branch_create",
      "description": "Create a private multi-edit branch from an existing branch.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "projectId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          },
          "branchId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          },
          "fromBranchId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          },
          "runId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          }
        },
        "required": [
          "projectId",
          "branchId",
          "fromBranchId"
        ],
        "additionalProperties": false
      }
    },
    {
      "name": "branch_compare",
      "description": "Compare a private branch against a target branch.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "projectId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          },
          "branchId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          },
          "targetBranchId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          },
          "cursor": {
            "type": "string",
            "minLength": 1,
            "maxLength": 256
          }
        },
        "required": [
          "projectId",
          "branchId",
          "targetBranchId"
        ],
        "additionalProperties": false
      }
    },
    {
      "name": "claim_range",
      "description": "Reserve an advisory range for at most five minutes.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "projectId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          },
          "branchId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          },
          "revision": {
            "type": "integer",
            "minimum": 0,
            "maximum": 9007199254740991
          },
          "sequenceId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          },
          "startFrame": {
            "type": "integer",
            "minimum": 0,
            "maximum": 9007199254740991
          },
          "endFrame": {
            "type": "integer",
            "minimum": 1,
            "maximum": 9007199254740991
          },
          "ttlSeconds": {
            "type": "integer",
            "minimum": 1,
            "maximum": 300
          }
        },
        "required": [
          "projectId",
          "branchId",
          "revision",
          "sequenceId",
          "startFrame",
          "endFrame",
          "ttlSeconds"
        ],
        "additionalProperties": false
      }
    },
    {
      "name": "note_put",
      "description": "Save a scoped editorial note.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "projectId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          },
          "branchId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          },
          "noteId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          },
          "text": {
            "type": "string",
            "minLength": 1,
            "maxLength": 2048
          },
          "expectedRevision": {
            "type": "integer",
            "minimum": 0,
            "maximum": 9007199254740991
          }
        },
        "required": [
          "projectId",
          "branchId",
          "noteId",
          "text",
          "expectedRevision"
        ],
        "additionalProperties": false
      }
    },
    {
      "name": "audio_summary",
      "description": "Return measured loudness, silence and speech ranges.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "projectId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          },
          "branchId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          },
          "revision": {
            "type": "integer",
            "minimum": 0,
            "maximum": 9007199254740991
          },
          "sequenceId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          },
          "startFrame": {
            "type": "integer",
            "minimum": 0,
            "maximum": 9007199254740991
          },
          "endFrame": {
            "type": "integer",
            "minimum": 1,
            "maximum": 9007199254740991
          }
        },
        "required": [
          "projectId",
          "branchId",
          "revision",
          "sequenceId",
          "startFrame",
          "endFrame"
        ],
        "additionalProperties": false
      }
    },
    {
      "name": "preview_contact_sheet",
      "description": "Sample up to 24 immutable frames.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "projectId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          },
          "branchId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          },
          "revision": {
            "type": "integer",
            "minimum": 0,
            "maximum": 9007199254740991
          },
          "sequenceId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          },
          "frames": {
            "type": "array",
            "items": {
              "type": "integer",
              "minimum": 0,
              "maximum": 9007199254740991
            },
            "minItems": 1,
            "maxItems": 24
          }
        },
        "required": [
          "projectId",
          "branchId",
          "revision",
          "sequenceId",
          "frames"
        ],
        "additionalProperties": false
      }
    },
    {
      "name": "preview_get_frame",
      "description": "Get one immutable frame artifact.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "projectId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          },
          "branchId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          },
          "revision": {
            "type": "integer",
            "minimum": 0,
            "maximum": 9007199254740991
          },
          "sequenceId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          },
          "frame": {
            "type": "integer",
            "minimum": 0,
            "maximum": 9007199254740991
          },
          "maxWidth": {
            "type": "integer",
            "minimum": 32,
            "maximum": 1920
          }
        },
        "required": [
          "projectId",
          "branchId",
          "revision",
          "sequenceId",
          "frame",
          "maxWidth"
        ],
        "additionalProperties": false
      }
    },
    {
      "name": "job_status",
      "description": "Get project-scoped job state and artifact IDs.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "projectId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          },
          "branchId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          },
          "jobId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 80
          }
        },
        "required": [
          "projectId",
          "branchId",
          "jobId"
        ],
        "additionalProperties": false
      }
    }
  ]
}
```

### M. schemas/inspector.json

```json
{
  "core.opacity": {
    "version": "1.0.0",
    "target": "video",
    "controls": {
      "amount": {
        "min": 0,
        "max": 1,
        "default": 1,
        "step": 0.01,
        "unit": "ratio"
      }
    }
  },
  "color.exposure": {
    "version": "1.0.0",
    "target": "video",
    "controls": {
      "stops": {
        "min": -10,
        "max": 10,
        "default": 0,
        "step": 0.1,
        "unit": "EV"
      }
    }
  },
  "audio.gain": {
    "version": "1.0.0",
    "target": "audio",
    "controls": {
      "db": {
        "min": -96,
        "max": 24,
        "default": 0,
        "step": 0.1,
        "unit": "dB"
      }
    }
  },
  "core.transform": {
    "version": "1.0.0",
    "target": "video",
    "controls": {
      "x": {
        "min": -8,
        "max": 8,
        "default": 0,
        "step": 0.001,
        "unit": "canvas width"
      },
      "y": {
        "min": -8,
        "max": 8,
        "default": 0,
        "step": 0.001,
        "unit": "canvas height"
      },
      "scale": {
        "min": 0.001,
        "max": 100,
        "default": 1,
        "step": 0.01,
        "unit": "ratio"
      },
      "rotation": {
        "min": -3600,
        "max": 3600,
        "default": 0,
        "step": 0.1,
        "unit": "degrees"
      }
    }
  },
  "core.crop": {
    "version": "1.0.0",
    "target": "video",
    "controls": {
      "left": {
        "min": 0,
        "max": 1,
        "default": 0,
        "step": 0.001,
        "unit": "source width"
      },
      "right": {
        "min": 0,
        "max": 1,
        "default": 0,
        "step": 0.001,
        "unit": "source width"
      },
      "top": {
        "min": 0,
        "max": 1,
        "default": 0,
        "step": 0.001,
        "unit": "source height"
      },
      "bottom": {
        "min": 0,
        "max": 1,
        "default": 0,
        "step": 0.001,
        "unit": "source height"
      }
    }
  }
}
```
