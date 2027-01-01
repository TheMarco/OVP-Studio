# Open Video Project · V5

**Document version** `5.0.0-draft.1` · **Status** pre-release draft

## 1. Scope and precedence

An OVP document describes an edit independently of a particular application, rendering backend or agent. The [project schema](schemas/project.schema.json) and [transaction schema](schemas/transaction.schema.json) define the wire structure. This specification supplies the semantic rules that JSON Schema cannot express. The [V4 normative chapters](../OVP-Developer-Kit-v4/docs/normative.md) continue to apply to unchanged records and operations. The rules below supersede the V4 version constant, positive-only picture speeds, same-rate nesting, fixed video transition choice and project layout restrictions. Examples are informative.

A reader must validate the entire transaction before committing a change. A project can be valid with offline material. A fidelity render additionally requires verified media, timing, fonts, transforms and effect implementations. The SDK validates the document without launching workers or contacting services.

## 2. Document, package and session

A portable document is strict UTF-8 JSON with `format` equal to `ovp` and `schemaVersion` equal to `5.0.0-draft.1`. Maps use stable IDs. Object key order is immaterial. Track and effect order arrays must be exact permutations of their maps. Clip order follows placement. Reject duplicate keys, non-finite numbers and unsafe integers. Time fractions must be reduced with positive denominators. IDs belong to their containing project, sequence or clip. Retain unknown optional extension objects when rewriting a document.

Studio creates a directory with the suffix `.ovp` for each new project. macOS treats this directory as one Finder package. Other systems can open the directory directly. No archive extraction is required. New projects and interchange imports use the current schema automatically. Save and autosave update the same document. The schema version is an internal field and the user does not choose it.

Collection creates a separate copy for sharing or backup and leaves the working document open. Only collected copies require `collection.json`. The optional `history.json` belongs to the collected copy. A working document may reference approved media outside the package.

```text
Film.ovp/
  project.json              Current portable snapshot
  media/                    Verified content-addressed originals and accepted media
  timing/                   VFR presentation indexes by digest
  color/                    OCIO config bundles and standalone cube LUTs
  collection.json           Collection provenance and runtime dependencies
  segments/index.json       Derived manifest for selective loading
  segments/<digest>.json    Immutable JSON records
  history.json              Optional editorial graph at collection time
```

Collection reads the current main head. Resolve asset locations through the approved source project, copy each unique SHA-256 once, verify the copied bytes and rewrite locators to relative paths. Include the timing files of every referenced VFR stream. Verify index identity, stream key, time base, digest and ordering. Preserve accepted media provenance and parent IDs. Copy referenced cube LUTs under `color/luts/<sha256>.cube`. Collect installed OCIO profiles with relative dependencies and verify the relocated processor. Configurations with dependencies outside the portable tree must be made relocatable first. Register an imported profile explicitly on the receiving device.

The [collection record](schemas/collection.schema.json) describes the copy when exported. Its six fields are `version` (1), `schemaVersion` (the project version), `exportedRevision` (main head), `mediaFiles` (count of distinct collected source media files across the selected revisions), `includesHistory` (whether `history.json` is present) and `runtimeDependencies` (unique strings such as `font:<hash>` and `effect:<type>@<packageHash>`). Later edits need not change these historical values.

The collector must stage the complete package beside its destination, reject existing destinations and publish only after validation. Installed code, executable workers, font binaries, permission grants and credentials are excluded. A recipient must install matching fonts and effects independently. Unreferenced caches and unaccepted takes are excluded. Review optional metadata before sharing.

Studio records durable commits in a device-local SQLite journal. The portable JSON is a snapshot, so an interrupted write may leave a newer journal head. External edits require explicit reconciliation. Working copies and imported packages never confer access to the source machine.

When upgrading a Windows project with an older path-based journal, Studio requires the published document to match before reconnecting its history. On a mismatch, keep a copy of the entire folder. Open the copy for separate history, or restore the matching `project.json` from backup in the original folder to recover the old history.

## 3. Incremental storage and validation

Revision patches and checkpoints support incremental journal replay. A V5 portable save also writes canonical UTF-8 JSON chunks under `segments`. Store the project header with an empty sequence map. Store one header per sequence with an empty clip map. Bucket clip records by the first SHA-256 byte of their UTF-8 ID modulo 16. A non-empty bucket contains a map of complete clips. Store an empty bucket as null in the manifest. Name chunks with the lowercase SHA-256 of their canonical bytes and the suffix `.json`.

The [segment index](schemas/segment-index.schema.json) has `format: "ovp-segments"`, `version: 1`, `snapshot` (SHA-256 of the exact portable JSON bytes), `meta` (project header digest) and `sequences` (sequence IDs mapped to objects with `meta` for the sequence header digest and `clips` for the 16 ordered digest or null slots). Publish a manifest atomically after its chunks. A changed clip rewrites its bucket. A revision change also changes the project header. Unchanged chunk files are reused. The full portable JSON remains the interchange source of truth.

Readers must keep a consistent index and chunk set during a read. Studio uses a shared lock on `segments/.segments.lock` throughout reads and an exclusive lock through staging, snapshot replacement, index publication and cleanup. This coordination file is local bookkeeping. A read-only copy can omit it. A writer may reclaim unreferenced immutable chunks only after publishing a complete new manifest and excluding readers of the old generation. Never remove referenced chunks on a failed save. Retry interrupted cleanup after the next successful publication. Journal history and portable history do not depend on old chunks.

Selective readers check the snapshot binding, load only the specified sequence’s chunks and verify all addressed bytes before decoding. Missing, altered or stale indexes require rebuilding from the checked portable document. These indexes accelerate access and are never authorization to commit. A full open, imported change or proposed merge requires full domain validation. A reducer starting from a validated head may check only the final values of renamed clips and reuse untouched leaf sequences with unchanged dependencies. Always recheck affected parents against the new child duration.

## 4. Time, reverse and freeze

### Set up an empty sequence

The V5 transaction operation `sequence.settings` sets the exact frame rate in place. Supply `sequenceId` and a positive, reduced `fps` fraction. Supply both `width` and `height` as integers from 16 through 16384 to set the canvas, or omit both to keep its size. The main sequence ID, tracks, routing and media pool stay intact.

```json
{"op":"sequence.settings","sequenceId":"main","fps":{"n":24,"d":1},"width":1920,"height":1080}
```

The sequence must have no clips, markers, transitions, locked tracks or references from other sequences. This condition applies at the base revision if the sequence already exists and again at the operation. Place this operation before the first `clip.insert` to configure and assemble a timeline in one reviewable transaction. Removing the main sequence remains prohibited.

MCP validates input types and bounds, then simplifies typed time fractions for `project_validate`, `proposal_stage` and `project_commit` before calculating any transaction digest. For example, `0/24000` becomes `0/1`. A denominator must be positive. Extension fields are opaque. Portable documents, the SDK and direct transactions still require reduced fractions.

### Change the format of an existing edit

`sequence.conform` is an explicit V5 change to one sequence in the target cut. Supply the existing `sequenceId`, a positive reduced `fps` fraction, and both `width` and `height` in the range 16…16384. For a canvas-only change, pass the existing rate. No source media is rewritten. The operation leaves the sequence ID, track layout, source start times, playback speeds and other cuts intact.

```json
{"op":"sequence.conform","sequenceId":"main","fps":{"n":30000,"d":1001},"width":1080,"height":1920}
```

For a rate change, map a boundary `f` to the nearest integer to `f × newFps / oldFps`. Compute the ratio exactly and choose the later frame on a tie. Compute each new length as the mapped end minus the mapped start. This keeps adjacent edits on a shared edge. For local cues, map the absolute boundary and subtract the mapped clip start. A 144-frame shot starting at zero at 24000/1001 becomes 180 frames at 30000/1001.

Apply this mapping to picture and caption clips, markers, visual transition sides, fades, keyframes and timed motion cues. Scale frame durations in built-in trail and transition controls by the rate ratio with a one-frame minimum. Audio stays on its 48 kHz sample clock. Source timing is unchanged, so quantization can require additional media at an out point. Check synchronization at cuts after conversion.

Locked tracks or references from another sequence block the operation, both at the reviewed base and when the operation runs. Reject the entire transaction if a timed span collapses, curve points collide, source handles run out or final validation fails. No automatic trimming or media replacement is permitted. Validate before staging. The existing `sequence.settings` contract stays empty-only.

### Linked edits and sample boundaries

The 48 kHz boundary at frame f is B(f) = floor(f × 48000 × fps.d / fps.n), including for negative offsets. For [a,b), use [B(a),B(b)). A trim by k frames at f changes the edge by B(f+k) − B(f) samples. The full sequence duration includes any partial final picture frame of audio.

A low-level `clip.split` copies the clip's link membership. The `split.linked` intent uses a picture clip and an absolute interior frame. Split each linked member whose interior contains the cut and give every right-hand piece a fresh common group distinct from all existing groups in the sequence. Members beginning at or after the cut join that group without a split. Members ending at or before the cut stay on the left. Unlinked inputs stay unlinked. The splits and `clip.link` operations form one atomic, undoable transaction. Existing project groups are unchanged until an edit is applied.

For a scene pass, assign each unsplit linked member to the piece containing its start. Use the exact 48 kHz sample boundary for audio. A member starting on a cut belongs to the incoming shot. When working backwards, link the original member once at the latest split at or before its start. Assign later fragments their own groups. Insert and overwrite edits likewise carry delayed sound with the surviving picture tail. For example, splitting a picture at frame 30 with a microphone starting at frame 50 keeps the microphone linked to the picture from frame 30 onward.

When inserting linked picture and sound, reserve the whole selected range on both destination tracks. A late audio start or short audio tail leaves silence inside the range. Closing a gap with linking enabled also moves the linked partners of downstream clips. Grouped picture keeps its audio partners in the parent timeline. A compound spanning several links uses the optional clip extension `ovp.compound-links` to associate remaining partner IDs with their original link IDs for unpacking.

### Long timeline edits

In V5, `sequence.time` with mode `extract` applies the clip rules of `remove` and also closes the interval [`atFrame`, `atFrame` + `frameCount`) on the marker clock. Remove point markers and ranges wholly inside the interval. Collapse a range endpoint inside the interval to the start. Shift endpoints at or after the end earlier by `frameCount`. The existing `remove` mode leaves markers alone. Passage removal splits boundary clips first and submits the entire edit as one transaction.

`sequence.editMany` applies 1–500 ordered `entries` to one `sequenceId`. Use this when a long duplicate, overwrite or reviewed merge would otherwise exceed the 1,000-operation limit. Each entry has an `op` and only the fields in the table. The parent supplies the sequence ID. Nested batches, track locks, ripple modes and cross-sequence entries are invalid.

| Entry `op` | Fields | Effect |
| --- | --- | --- |
| `clip.lift` | `clipId` | Remove the existing clip and attached transitions without shifting neighbours. |
| `clip.place` | `clipId`, `clip` | Place a full clip on an unlocked track. Its ID must be free at this step. |
| `transition.put` | `transitionId`, `transition` | Add or update a transition after both endpoint clips exist. |
| `transition.remove` | `transitionId` | Remove an existing transition. |
| `marker.put` | `markerId`, `marker` | Add or update a marker on the sequence clock. |
| `marker.remove` | `markerId` | Remove an existing marker. |

`clip.lift` and `clip.place` use the rules of `clip.remove` with mode `lift` and `clip.insert` with mode `place`. Other entries follow their corresponding individual operations. A lift frees an ID for later placement. Restore any required transitions after both endpoint clips are in place. See [the two-shot swap](examples/clip-batches.json). Keep all batches in one transaction. An invalid entry or an invalid final timeline rejects the whole transaction.

`clip.shift` moves 1–500 distinct `clipIds` on one unlocked `trackId` in a `sequenceId`. Add the nonzero signed integer `delta` to each start, in samples for audio and frames for picture and captions. Reject missing clips, wrong tracks, duplicates and starts outside the safe nonnegative integer range. Keep source offsets, links and durations. A large ripple groups the affected clips and their linked partners by track and delta, with all groups in one transaction. Validate the resulting timeline before publishing the edit.

`clip.splitMany` applies 1–500 ordered `splits` in one `sequenceId`. Each item has `clipId`, absolute `at` in the track clock and a fresh `rightId`. The right side inherits the link group unless the item specifies `rightLinkGroup`. Each split uses the same lock, handle, fade, curve and transition rules as `clip.split`. Split one original clip from last to first. Give linked right sides at each cut the same new group ID, converting picture frames to audio samples at the sequence rate.

`effect.putMany` applies 1–500 ordered `entries` in one `sequenceId`. Each entry supplies the `clipId`, `effectId`, `index` and full `effect` of an `effect.put`. Each clip retains its own parameters and keyframes. [The batch example](examples/scene-batches.json) splits a shot twice and sets different framing on the resulting clips.

Batch entries run in order within the transaction. An invalid entry rejects the edit. Keep all batches together so that a single Undo restores the original timeline. Studio prepares portrait framing before creating the alternate and publishes the new branch and its first edit in one database transaction against the source revision.

### Caption batches and editable easing

A long subtitle import stays in one transaction. When individual insertions and setup would exceed 1,000 operations, emit one or more `caption.insert` operations. Each targets a `sequenceId`, unlocked caption `trackId` and `styleId` and carries 1–500 `cues`. Each cue has a unique `clipId`, nonnegative `start`, positive `length` in sequence frames and nonblank `text`. It creates a normal enabled text clip at unit speed and zero source time. The usual overlap, style and identifier checks apply to the entire transaction.

`caption.style` sets a look across one unlocked caption track in a single operation. It requires `sequenceId`, `trackId`, `mode` and an `accent` in `#RRGGBBAA` form. The `classic` mode removes the motion type effect. The `lower` and `center` modes set plain text at 80% and 50% of the picture height respectively, with a maximum width of 80%. The `highlight` mode uses the lower position and the accent for karaoke. Split cue text on whitespace. For N words and L frames, boundary i is floor(i × L / N). Cues with zero words, more words than frames or over 4,096 words use the plain lower style. Clip IDs, text, source styles, timing and unrelated effects survive the change.

In SRT each timing line starts a cue, even without a blank separator. Discard an all-digit index immediately above that line. Keep other text with the preceding cue across internal blank lines, preserving a line break between nonempty lines. In WebVTT whitespace-only lines separate blocks. Reject text before the first cue and malformed timing headers. Count empty cues and check text length after joining continuations. Import recognized inline formatting as readable plain text, keep line breaks and decode named and numeric character references once. Literal escaped tags remain visible. The subtitle importer checks source overlaps before converting times to sequence frames. It reports discarded blank cues in `skippedEmptyCues` and cues that cannot occupy a free frame in `skippedQuantizedCues`. SRT and WebVTT exports omit blank lines inside each cue so a reader can distinguish the cue boundary.

An animation key may include `generated: true` to identify an interior sample created by easing. It plays like any other key. Reapplying easing recalculates these samples from the endpoints and authored keys. Editing a sample removes this flag on that key. Absent or false means authored.

### Playback timing

Video and caption timeline coordinates are integral sequence frames. Audio timeline coordinates are integral sample frames at 48,000 Hz. Intervals are half-open. For rate N/D, picture boundary f corresponds to floor(f × 48000 × D / N) audio samples. Convert both endpoints separately. Preserve intentional offsets.

`sourceIn` is a nonnegative rational time in seconds at the first displayed sample. For a clip-local index k, source time equals `sourceIn + (k / trackRate) × speed`. V5 allows negative picture speed for reverse and exactly `0/1` for freeze. A reverse clip starts on the last desired picture, not one past it. For example, to reverse the first 48 frames of 24 fps footage, use `sourceIn = 47/24`, `speed = -1/1` and `length = 48`. Freeze reads the same timestamp for every frame. Text, stills and placeholders retain their static timing constraints.

**Variable speed.** A video clip can carry a `core.timewarp` entry in its `effects` map. Include its ID in `effectOrder`. Version `1.0.0` requires the lowercase SHA-256 of the exact UTF-8 bytes of the [published descriptor](studio-effects.json), including its final newline. The following object is the `effect` field of the [complete transaction](examples/timewarp.json).

```json
{
  "type": "core.timewarp",
  "version": "1.0.0",
  "enabled": true,
  "packageHash": "7d390c6934ec4635cac38227891123c3cccebbe712309575c489a22d41b4f75b",
  "params": {
    "rate": {
      "keys": [
        {
          "at": 0,
          "value": 1,
          "toNext": "linear"
        },
        {
          "at": 48,
          "value": 0.5,
          "toNext": "hold"
        }
      ]
    }
  }
}
```

The sole parameter `rate` accepts a number or an object with a nonempty `keys` array. Scalar and key values are finite numbers in [0.05, 16]. Key positions `at` are strictly increasing signed safe integers in clip-local frames. Each key specifies `toNext` as `hold` or `linear`, including the last. Hold repeats a value until the next key. Linear interpolates between the two values. Keep `core.timewarp` in `requiredFeatures` even when the effect is disabled. A disabled effect contributes no timing change. The reducer removes the feature when the last instance is removed.

The multiplier scales the signed base speed. Per-frame rate samples use the left edge of the output interval, with hold or linear interpolation and held exterior values. Sum the samples over the interval from zero to k, negate for negative handles and round the integrated total to billionths before multiplying by the signed speed and dividing by the track rate. Multiple active time maps on one clip are invalid. A trim or split advances the origin through the same map and rebases every key without discarding exterior keys.

Forward coverage must include the mapped end boundary. Reverse and freeze validate the first and last displayed samples against the half-open stream span. Validate transition handles in the actual playback direction. The format accepts any strictly positive rational audio speed within the integer limits. Studio’s pitch-preserving mixer renders constant audio speeds from 0.25× through 4×. Other positive speeds can validate even when Studio cannot render them. A picture direction change never reverses linked audio implicitly.

Use `clip.playback` to change `sourceIn` and `speed` together. Its other arguments are `sequenceId` and `clipId`. Existing `clip.speed` retains the current origin. Track locks and revision checks still apply.

On a `clip.playback` change between opposite nonzero signs, reflect the active rate curve along with playback. For length L, the new interval multiplier at k is the old multiplier at L − 2 − k. There are L − 1 intervals between L pictures. Preserve hold discontinuities at the correct integer sample, including exterior keys. To mirror the displayed frames, set `sourceIn` to the previous mapped time of frame L − 1 and negate the base speed. Setting zero, changing magnitude alone or using `clip.speed` does not mirror keys.

When a split produces a timewarp source position outside the wire integer bounds, Studio rounds to the nearest nanosecond if representable. Exact values within the wire bounds take precedence.

Offline placeholders keep static playback timing. When `studio.relink.sourceIn` is present, splitting or trimming the head advances that saved origin by the elapsed track time multiplied by `studio.relink.speed` (default 1). Relinking to a still image always uses source time zero and speed 1.

Studio’s OTIO interchange preserves `studio.relink.sha256` and `studio.relink.streamIndex` when available. The index identifies a stream in the original container. If that stream is missing or has the wrong media type, the clip stays offline.

## 5. Mixed-rate nesting and transitions

Nested sequences form an acyclic graph of at most 16 levels. The parent’s source mapping yields seconds. Select the child picture at floor(mapped seconds × child FPS). Resolve each nesting level independently. A child may have a different rational frame rate from its parent. Audio stays sample based. Revalidate parent ranges when child content changes. This profile uses frame selection without synthetic interpolation.

Existing `dissolve` and `equalPower` transitions retain their mix functions. V5 also permits a zero incoming handle on picture dissolves and accepts a portable video mix envelope in the transition’s `kind` field.

```json
{"envelope":{"id":"late","version":1,"weights":[0,1000,10000]}}
```

The identifier names a curve. Version 1 stores 2–256 unsigned weights in basis points. Start at 0, end at 10000 and keep each value in that range. Interior weights can rise or fall. A non-monotonic envelope is valid. Let t be the normalized frame-center position over the transition. Evaluate weights at t × (count − 1) with linear interpolation and divide by 10000. This is the incoming picture weight. Use the complement for the outgoing picture in the project blend space. Both sides require the same coverage and adjacency checks as a dissolve. Presets can travel without executable code. Unknown envelope versions must fail explicitly.

Effects retain the namespaced type, semantic version, parameter object and package identity contract. Register new implementations through verified manifests. Preserve unavailable effects during unrelated edits, warn during diagnostic preview and refuse a fidelity export that would silently drop one.

### 5.1. Source selections, timing and two-shot transitions

- `asset.organize` takes an asset ID and a replacement `library` object. Store it under `asset.extensions["ovp.library"]`. Preserve unrelated extension keys. Empty metadata clears that namespace. The optional `bin` and `tags` strings each allow 1024 bytes. Up to 256 favorites carry a nonempty `label` of at most 256 bytes and reduced, nonnegative source times `start` and `end` with start strictly before end. Favorite times are offsets from the source viewer's origin in seconds. The asset ID survives a verified relink.
- `clip.interpolation` takes `sequenceId`, `clipId` and `mode`. On an unlocked video track, `blend` or `flow` records the chosen mode under `clip.extensions["ovp.interpolation"]`. Blend mixes bracketing RGBA8 frames. Flow uses the same presentation timestamps, estimates a global translation at several scales, refines a local motion field on up to 768 grid points, and warps both neighbors toward the sample time before mixing. Detected hard cuts hold the nearer frame. Unavailable partners fall back to the floor frame. The CPU implementation is shared by the preview and exporter. The default `sample` clears that override. Only the picture sampling changes. Keep the source clock, speed, cut duration and audio samples. Include the override in render dependencies.
- A V5 picture transition may also carry `kind` equal to `{"spatial":"wipe"}`, `{"spatial":"push"}`, `{"spatial":"dip"}` or `{"spatial":"zoom"}`. Both handles must be positive and meet the ordinary overlap and coverage checks. Evaluate both graded inputs on the same linear RGBA16 canvas. Use the existing dissolve sample time. Wipe reveals the incoming shot from the left. Push moves the pair left. Dip passes through opaque black. Zoom magnifies the center up to 1.45× at the midpoint, switching inputs there. OTIO retains the kind under OVP metadata and warns about foreign hosts.
- A V5 media transition stores `kind` as `{"mask":{"assetId":"map","streamId":"picture","softness":10,"direction":"normal","invert":false,"reverse":false}}`. Use a still or video stream from the library. Sample a video of duration D at D × (i + 0.5) / N relative to its start, with i from 0 to N − 1 over the N transition frames. Reverse maps i to N − 1 − i for movies only. Scale the decoded mask uniformly to cover the output and crop symmetrically around its center. Orient the map with normal, mirrorX, mirrorY or rotate180, then optionally invert its Rec. 709 luma L. With normalized softness S and transition progress t, use delta = t × (1 + S) − S/2 − L for stills and L − 0.5 for movies. The incoming weight is clamp(0.5 + delta/S, 0, 1) or the step delta ≥ 0 at zero softness. For mask alpha A, use A × weight + (1 − A) × t so uncovered areas dissolve normally. Composite the picture pair with alpha in linear light. Resolve and verify mask assets like clip sources.
- The Bézier timing editor solves x(u) for elapsed time, then samples y(u) between each pair of authored keys. It preserves hold spans. Store the result as ordinary editable keys with generated interior samples. The keyframe clipboard carries a value snapshot with relative offsets and the source track rate. Round relative offsets to the nearest destination tick, with half ticks rounding up. Within each destination tick retain the authored key, or the closest generated sample if there is no authored key. Break ties in favor of the earlier sample. Reject two authored keys on the same tick. Pasting writes a single effect replacement.
- Background preview ranges are disposable, cut-scoped monitor images. A worker renders the selected half-open frame interval from an immutable project snapshot. Playback rechecks visible media, sampled child scenes, transitions, effects, shader inputs, captions and color before reuse. Trail history uses the same audio-linked step and count as the renderer. Paused frames, live edits, comparisons and exports use the renderer directly. Only the local editor can clear previews across cuts. Cache data never enters a document, a transaction or a collected project.
- Dynamic leveling measures the trimmed 48 kHz take before clip and bus processing. It combines overlapping 400 ms K-weighted stereo measurements over up to three seconds. Every 100 ms it checks for speech above −50 LUFS and holds the previous gain through pauses. The envelope anticipates true peaks and limits gain changes to 6 dB/s down and 3 dB/s up. Peak protection can reduce gain beyond the requested range. Store the curve as a separate `audio.gain` effect named `ovp_level`. Its keys use clip-local sample positions. Updating or removing this effect leaves other gain effects intact.
- Source marks, audition, transient clipboard references and edit previews have no project history of their own. The desktop clipboard resolves its source revision on the same cut. A committed edit goes through the same reducer as the agent transaction. Passage removal maps the two absolute boundaries independently to 48 kHz, including gaps. It rejects a locked affected track or a transition inside the removed passage.

An `angleTake` request contains 1–500 ordered switch decisions. The first frame equals `at`. Each decision has a timeline frame, asset ID and source frame at the sequence rate. For each half-open shot, replace picture only where that camera has footage. Preserve the existing picture or gap for any missing tail and keep later decisions at their original times. Report each missing interval in `uncovered` with `assetId`, `start` and exclusive `end`, plus a warning. Reject a pass with no usable footage. Apply the covered spans in one transaction with audio untouched. Camera preview frames can be skipped independently of the recorded playhead.

Visual similarity compares the selected source frame against local low-resolution samples. The score combines spatial color difference with luminance correlation. Limit each scan to 256 thumbnails, including the reference. Return at most one source position per take. Scores and preview data are transient.

Delivery queues are local application state, keyed by project identity and folder. Jobs pin branch, revision, output, format and optionally a half-open movie range or a full-length WAV target. Reopening never starts an export. Reset interrupted jobs to a retryable state and require destination confirmation on resume. Do not substitute a newer revision if the pinned snapshot is unavailable.

## 6. Audio graph

The reserved sequence extension `ovp.routing` defines a per-sequence mixer. All sections and node fields are optional. Without a graph each enabled audio track feeds the stereo master directly.

```json
{
  "buses":{"dialogue":{"output":"master","gainDb":-3,"layout":"mono"}},
  "tracks":{"a1":{"output":"dialogue","matrix":[[0,1],[1,0]]}},
  "master":{"layout":"stereo","gainDb":0}
}
```

Each track key must identify an audio track. A route has one output, either a named bus or the reserved `master`. The master has no output. Up to 64 named buses may be chained. Reject missing destinations, unknown sections, cycles including disconnected ones, nonfinite composed gains and malformed matrices. The optional gain range is −96 to +24 dB. Each 2×2 matrix coefficient is in [−4,4]. Defaults are identity, stereo, 0 dB and output to master.

Apply the matrix after track pan and volume. Mono averages the two resulting channels and sends that average to both sides. Stereo keeps the two results distinct. Apply the node gain and sum into the next node. Nested audio goes through its child graph first. Studio delivers stereo and supports mono folding, stereo balance, swapping and crossfeed. This draft does not define discrete surround masters.

`sequence.routing` replaces a whole graph in one verified edit with fields `sequenceId` and `routing`. An empty object clears the override. A locked audio track prevents replacing the shared graph. Removing an unlocked, empty track via `track.remove` also removes that track’s routing entry. Keep all other routes and buses.

A bus stem includes the enabled inputs reaching the selected bus and their processing up through that bus. Bypass parent buses and master for that stem. A music-and-effects mix includes each enabled track whose path visits `music` or `effects` exactly once in the sum, preserving upstream and master processing. All outputs retain the original sequence boundary at 48 kHz. The mixer’s one-second left and right peak readings are sample peaks. Clean audition measures and processes at most five seconds of an isolated clip, so its gain may differ from the full cleaned WAV.

Studio measures true peak at 48 kHz with the four-phase filter in ITU-R BS.1770-5 Annex 2. Analysis preserves filter history across blocks and drains the tail at the end. Device playback adapts the output sample rate and channel layout. The project clock always counts 48 kHz samples. The editor measures the full sequence. MCP `audio_summary` takes a nonempty half-open frame range within the sequence and limits each call to five minutes, rounded up to a frame.

Indexed AAC in MP4 and MOV uses fixed 30-second decode intervals with two seconds of preroll for offline reads. Full bounces and random windows start the decoder at the same anchors, including noise synthesis state. Playback can seek directly with preroll. Unindexed streams or imprecise clocks may require sequential decoding. When a target precedes the first video sample, display that first picture. Otherwise use the last presentation timestamp at or before the target.

In FCPXML, each primary storyline clip or gap owns its start and excludes its end. At a cut, connected video, audio and markers use the incoming element’s local clock. The last element hosts any trailing children. FCPXML exports dip, wipe, push and zoom on the primary storyline as generic timed transitions. Report each lost type under `transition.spatial` and exclude it from the preserved count. Report omitted transitions outside the primary storyline as dropped.

## 7. Portable history and merge

Studio reads and publishes project documents up to 64 MiB and optional history files up to 256 MiB. Large projects can use compact JSON. Collection fails before publishing if either limit would be exceeded. The local SQLite journal has a separate storage prompt at 2 GiB. Archiving preserves the newest checkpoint on each branch and all authoritative history.

Suite handoffs originate on main and record a local context digest covering the manifest, target clip, track and sequence format. Unrelated edits may advance the revision. A changed target requires a fresh handoff. Studio accepts the selected working file edited in place or a separate return with the original working file intact. Older handoffs without the digest still require the original revision and original payload.

- Audio targets one unit-speed asset clip. A video selection must have exactly one linked audio clip. Export only that source, before effects, fades and mixing, as 48 kHz stereo. Source handles can extend before timeline zero. Require a 48 kHz stereo return with finite samples. Discard the recorded preroll, take the original sample count and pad a short nonempty tail with silence. The proposal replaces only the audio source and sets its in-point to zero. Clip processing and routing still apply once.
- Picture handoffs capture the composited frame as a full-size sRGB PNG without editable captions. Decode the return and verify its dimensions. Place the still or the first video sample on a new top video track at the requested frame, for exactly one timeline frame. A shorter movie sample fits that frame at its exact source-to-timeline duration ratio. Keep the moving clip, its links and its effects intact.
- Identical retries reuse the same staged file and transaction ID. A revised stem or plate from the same request creates a separate take for review. Preserve previously staged media. After replacing an audio source, start a new handoff for further edits.

### Concurrent edits on one cut

Studio can apply a V5 agent transaction to a newer revision of the same cut when the changes are independent. For example, an editor can move the opening shot while an agent grades a separate ending on the same track. Authorization and cut ownership still apply. This is a journal operation. The standalone reducer, direct human commits and creation of a cut with its first edit still require the exact base revision.

- Validate the original request at its declared ancestor. Follow parent revisions to the current head, including intervening edits later undone. Ignore commits on sibling cuts. Use the complete stored changes, including paths beyond the receipt display limit.
- Check explicit targets and implicit changes. Clip edits, effects, transitions, markers, caption insertion and supported batches depend on the affected entities, sequence format and relevant tracks. Include linked partners, transition endpoints, shader inputs, nested sequence content, source assets and text styles. For edits based on measurements, include a V5 `clip.require` operation with `sequenceId` and `clipId` for each reference. It checks that the clip exists without writing to it, including on a locked track. Studio includes the voice for ducking and the reference for sync. Without an explicit reference, audio moves and managed ducking conservatively depend on every existing audio clip in the sequence. The check uses declared and stored dependencies. The engine cannot infer which other footage or analysis informed an agent’s plan.
- Replay on the current head and require identical complete changes, including before and after values. A collision, changed dependency or additional ripple target rejects the entire request with `REVISION_CONFLICT`. Operations without a dependency rule, including whole-sequence time changes and conform, require a fresh plan after other edits. The existing review exceptions for a project rename and a single exposure placement after a pure tail extension still apply.
- Repeat the check under the writer lock at commit. Preserve the submitted request and transaction ID for idempotent retries. On success `rebasedFrom` records the original base and `previousRevision` the actual parent. Undo removes the agent edit while preserving earlier manual changes. Validation does not reserve the cut.
- A proposal can be refreshed against compatible edits. An earlier approval cannot authorize a changed preview.

A proposal review binds to its main head, transaction, author, run and affected paths. Compute the preview result digest with revision `expectedRevision + 1`. Unrelated commits on private branches may consume global revision numbers while a review is open. The final receipt records the allocated global revision and the digest of the actual committed snapshot. Undo and redo target the selected cut. They do not advance another cut. New edits invalidate redo on that cut. Merge comparison uses the effective content after undo or redo. History restore and selective run revert remain on main.

By default a package carries only the main cut. Explicit inclusion exports **all branches, including private drafts**, along with any media reachable in their revisions. Treat the history file as a snapshot of the export, never a live replica. Recollect after further edits to ship updated history.

The [history schema](schemas/history.schema.json) defines `version` (1), `root` (a complete validated project), `branches` and `changes`. Reject unknown record fields. Each branch carries `projectId`, `branchId`, `baseRevision`, `headRevision`, `author` and `status`, optionally `parentBranch` and `runId`. Status must be `active`, `merged` or `abandoned`. Exactly one main branch starts at the root revision, remains active and has no parent. Create each child at its stated parent’s head at the base revision.

Read changes in ascending global revision order. Each record has `rev`, `parent` (the previous head of `branch`), `branch`, `patches`, `digest` and `timestamp`. The optional `step` is null or absent for a normal edit, false for undo and true for redo. The timestamp uses RFC 3339. Compute `digest` as the lowercase SHA-256 of the entire resulting project serialized with RFC 8785 canonical JSON, including its new revision.

Each patch is a three-item array with an RFC 6901 pointer and two arrays for before and after. An empty array means absence. A single item carries the value, including JSON null. For example, a rename is `["/name",["Opening"],["Opening cut"]]`. Walk the union of object keys in ascending UTF-8 byte order. Recurse into shared objects, encode added or removed subtrees whole and treat arrays as single values. Omit `/revision`. Apply patches to the parent, set `revision` to `rev` and recompute the complete patch list and digest. Reject mismatches.

Import only into a fresh local lineage. Verify branch ancestry, every reconstructed snapshot, before/after patches, media, revision digests and final main head before publishing. Issue local import receipts. Do not replay previous access grants, proposals, remote operations or prior approvals. An ordinary snapshot open starts a new history root. A history restore records the verified main head as the last published snapshot, so the next save recognizes the collected file. A different on-disk edit still requires external review.

A squash proposal includes the source ancestry since the common ancestor, including changes from a private parent. A cherry-pick includes only the selected revisions. For diverged cuts, compare the proposed result with the semantic merge before staging. When a restored or externally imported branch has no original commands, derive ordinary local edit operations from its verified snapshots. Run the same reducer and require the full result to match, ignoring only the allocated revision. Reject conflicting or unrepresentable changes as a whole. Never apply a partial transaction. Review on main and require a fresh decision. A squash can close only the source head that was staged.

For semantic merge, compare two descendants with a common base of the same project ID and schema. Ignore revision alone. Coalesce rational pairs and ordered arrays, including key lists, as indivisible values. Merge identical or disjoint edits. Reject competing values, conflicting orders and deletion against a descendant edit. When one branch locks a previously unlocked track, report a conflict for competing edits to that track, its clips, its transitions or shared audio routing. Check both ends of clip moves. Edits to unrelated tracks remain eligible. Validate the complete result, including new overlaps, dependency cycles and source bounds. A successful offline merge gets the local revision plus one. A conflict returns paths, reasons and values, leaving the output path untouched. The caller supplies the common ancestor and reviews the result before replacing any working edit.

## 8. Compatibility and release policy

1. Studio has a single native project format. Earlier drafts are development references. Compatibility tooling may read and round-trip V4 fixtures or convert them to the current schema in a separate output. Preserve IDs, revision, timing, provenance and optional fields. Refuse automatic reinterpretation of V4 metadata already named `ovp.routing`.
2. V5 writers must declare this exact draft version. Reject unknown schema versions before editing. Older tools must not silently down-convert signed timing, mixed-rate nesting, envelopes or bus graphs. No automatic downgrade is defined.
3. Tolerate unknown optional namespaced data by preserving it. A required unknown feature prevents mutation and rendering. Studio can offer inspection of otherwise understood data. Data affecting rendering must never be smuggled in as ignorable metadata.
4. The transaction `apiVersion` selects its operation schema independently of the project’s `schemaVersion`. They need not match. Operations shared by both versions are accepted in either direction when they satisfy both the transaction schema and the target project’s rules. V4 transactions retain the original operation set. V5-only operations require a V5 project. Plugin, handoff, history and segment protocols have independent version numbers. Tool discovery must apply the active grant. Human decisions stay local.
5. AI model selection, provider credentials and paid generation remain external to Studio. The Neural Hub companion in integrated builds in development builds can present a short-lived media offer for human review. Import binds to the active project, cut and revision, uses the V5 media importer and does not append a clip. The companion adds no project commands, credentials or agent grants. Studio accepts validated media and reviews proposed edits over MCP. Live collaboration, synchronization services and a plugin marketplace are outside this release.

## 9. Motion layers and compositing

A V5 writer MUST include `studio.motion` in `requiredFeatures` when any sequence contains a generator or a registered motion effect, including a disabled effect. The reference reducer adds this bit in the transaction that first requires it and removes it when the last use disappears. A reader without this feature must decline render and mutation. Existing V5 documents without these constructs retain their original interpretation.

A generator uses `{"kind":"generator"}` on a video track. It starts as transparent black at sequence resolution. Its source origin is 0/1 and its speed is 1/1. Ordinary clip placement, trimming, enable, locking, undo and branch review apply. Use a background or a graphic to create pixels. A transparent generator with an enabled adjustment instead receives the composite of all enabled video contributions below it. Captions are composited last.

The normative [motion descriptor](motion.json) lists effect IDs, controls, ranges, enum order and defaults. Hash the original UTF-8 bytes including the final LF with SHA-256. Each instance has version `1.0.0`, the lowercase digest in `packageHash`, `enabled` and an object of `params`. Missing controls inherit descriptor defaults. Reject unknown controls and invalid references. Numeric controls accept finite scalars or curves of 1–100000 strictly increasing, clip-local integer frame keys with `value` and `toNext` equal to `hold` or `linear`. Values hold outside the endpoints. Link limits are scalars. The [example edit](examples/motion.json) adds a shader and a screen blend in one transaction.

1. Resolve enabled audio links, then the source time mapping and text source. Execute ordinary effects in `effectOrder`. Each operation consumes the preceding image. An effect on an adjustment can therefore change multiple tracks. Apply clip fades once. Apply the output display transform once, after the stack.
2. Evaluate picture effects in straight linear Rec.709 RGBA using normalized pixel centers, top-left origin, positive Y down. Quantize intermediate motion passes to unsigned normalized 16-bit channels. Use the same pipeline for seek, playback and export. Clamp samples at picture edges except for corner pin, which returns transparency outside its quad.
3. For a blend let S and D denote straight source and destination colors, a the source alpha times mix, and b destination alpha. Output alpha is a + b(1−a). Premultiplied output color is bD(1−a) + a[(1−b)S + bB(S,D)]. Divide by output alpha when positive. B is S for normal, S+D−SD for screen, min(1,S+D) for add, max(S,D) for lighten, abs(S−D) for difference and SD for multiply. Overlay uses 2SD for D below 0.5 and 1−2(1−S)(1−D) otherwise. Adjustment mix interpolates the original and filtered images.
4. Ellipse and rectangle masks use center and full extent in canvas units. Feather is an inward fraction. Multiply alpha by the mask or its inverse. Luma uses 0.2126 R + 0.7152 G + 0.0722 B. Alpha masks use the map alpha. Depth uses white for near. External maps reference an imported picture stream by `assetId` and `streamId`, follow source time and must pass ordinary media verification. Stills hold.
5. A clip can have one each of blend, adjustment, animated type and trail. Blend and adjustment occupy video layers and use fades instead of pair transitions. Adjustment excludes blend and trails on the same clip. Trails resample the preceding effect stack at earlier local frames, with step and exponential decay, independent of playback history. Cut accents evaluate over the selected edge or both edges. A V5 picture dissolve can also begin exactly at the cut with `"before": 0` and positive `after`. Other transition kinds require both handles.
6. The camera filter combines a centered zoom, deterministic shake, scan-band displacement, a radial wave, reflections and optional kaleidoscope sectors. Light and film controls include bloom, red halation, glints, grain, sharpen, glass diffusion, vignette, channel separation, scanlines, invert and flash. Backgrounds support a solid color, grid, plasma and tunnel. Seed and local presentation time determine the sample. GPU and software renderers implement the same operations. Floating-point rounding and installed fonts can affect pixels.

Studio assumes a Rec.709 matrix for untagged YUV at every resolution. Explicit matrix tags take precedence. Text styles pin the selected font by SHA-256. A missing or changed pinned font uses the bundled OVP Manrope in both preview and export. Preview and export preflight report the substitution and leave the saved style unchanged. New styles require an available family. Studio defaults to OVP Manrope on each platform. Legacy placeholder hashes consisting entirely of zeroes or the letter a remain unpinned.

## 10. Graphics, type and shader programs

A text clip references a style and keeps its Unicode string. Motion type uses shaped glyphs on all three platforms. The bundled OVP Manrope face provides a portable Latin fallback. System fonts depend on the faces available at render time. A font digest identifies the face data and does not grant redistribution rights. A missing family falls back to the bundled face. Variable font width and weight require corresponding axes. A title fits its line count, canvas height and `maxWidth`. X and Y specify the title anchor. Reveal and rise use progress across shaped clusters. Wave uses phase in cycles. Karaoke uses an array of local half-open frame intervals `[[start,end],…]`, one per whitespace-delimited word. Intervals must be ordered and nonoverlapping. Only the active word takes the accent color. Cues keep their positions in the word list across trims. The karaoke compiler uses beat markers within the selected lyric clip when there are enough boundaries. Otherwise it spaces the words evenly over the available frames.

Graphic layers use normalized positions, sizes and point arrays. Each color has the form `#RRGGBBAA` with an sRGB color and straight alpha. The graphic kinds are badge, bubble, lower third, end card, arrow, diagram, bars and particles. Build labeled artwork by stacking editable type above the graphic. Place points within the unit canvas. Particle count, seed, progress and local time determine the image.

The built-in `motion.shader` effect takes a whitespace-separated postfix expression. Programs are data. Readers must never pass project strings to a shell, native compiler or GPU compiler. A program has at most 1024 UTF-8 bytes, 64 instructions and 16 simultaneous RGB values. Reject invalid tokens, stack underflow, overflow and any final stack depth other than one. Numeric literals are finite with magnitude at most 10000. Clamp every intermediate component to that signed range. Each input is replicated over RGB except `rgb`, the current linear color. `x` and `y` are normalized, `time` is local seconds, and `a b c d` are animatable controls.

1. Unary operations are `sin cos abs fract invert luma red green blue saturate`. Trigonometric inputs use radians. Fract subtracts floor. Invert subtracts from one. Channel selectors and luma broadcast a scalar. Saturate clamps to [0,1].
2. Binary operations are `add sub mul min max`. The earlier operand is on the left. `vec3` takes the red components of three operands in push order. `mix` evaluates first + (second − first) × third componentwise.
3. Interpolate from the input color to the result using `amount`, preserve source alpha and clamp to [0,1]. For example, `rgb rgb luma a mix` desaturates with control a. This language has no loops, file references, provider access or arbitrary memory operations.

**Installed shader packages.** The `shader.plugin` video effect is part of `studio.motion`. It uses the ordinary V5 effect record and operation order. The project carries the manifest version, `enabled`, `packageHash` and control values in `params`. It never embeds shader source, paths or installation authority. An implementation must resolve the exact package before executing it. A missing package remains round-trippable and is bypassed with a warning in preview. An enabled unresolved effect blocks export. There is no project format migration.

The external `.ovpshader` contract is defined by `OVP-Shader-SDK/package.schema.json`. Its object contains exactly `manifest` and `source`. A directory maps `manifest.json` and the UTF-8 contents of `shader.glsl` or `shader.wgsl` to those two fields. Reject duplicate keys, unknown properties and oversized input. Compute `packageHash` as lowercase hex SHA-256 over the JCS object. Never identify a package by its display name. Changing the package creates a new identity. Built-ins ship with the host. All other installations require an explicit local action. Project loading, repository import and agent submission must never install a package. A local install can repair a damaged regular file at the verified package hash after preserving the damaged bytes in a separate backup. Preview caches must reflect package availability even when the project revision has not changed.

A manifest declares a name, numeric three-part version, and type `effect`, `generator`, `overlay`, `visualizer` or `transition`. Language defaults to GLSL. There are at most eight named controls and 32 partial presets. Validate defaults and presets against the same bounds as edits. Sliders accept ordered clip-local animation curves. Toggle and choice controls map to 0 or 1 and the zero-based index respectively. A color is straight sRGB `#RRGGBB` or `#RRGGBBAA`. Host keys beginning with `ovp` are reserved. `ovpMix` is a scalar in [0,1], default 1. `ovpAux` is the ID of a different video clip in this sequence and is required for transitions. The second input uses that clip's local source at the target's local frame clamped to its duration, including source retiming and excluding its other effects and fades. The transition spans the target clip and leaves the other clip in place.

A package defines one bounded `vec4 effect(vec2 uv)` or WGSL `fn effect(uv: vec2<f32>) -> vec4<f32>` function. Reject source longer than 8192 ASCII bytes, user bindings, extra functions, directives, loops, array indexing, derivatives, discard and more than 16 image sampling calls per pass. The host validates the compiled module and supplies all resources. The Shader SDK specifies the complete input table. The SDR pass receives straight sRGB RGBA8, normalized pixel centers from the top left, clamped bilinear sampling, local seconds, progress from 0 to 1, resolution, pass index, control values and mix-derived audio levels at 48 kHz in 960-sample hops. A silent timeline supplies zero levels.

For each of 1–4 passes, `source` reads the previous pass or the incoming clip image. `original` reads the incoming clip image on every pass. An absent `aux` reads that image too. With `history` of 1 or 2, recompute from at most that many frames earlier, stopping at the clip start. Seed `previous` with the incoming image and advance with each prior output. Use the stack prefix before this effect at each frame. Clamp each pass and blend the final result with the original by `ovpMix`. A renderer must not depend on the order in which the user visited frames.

### 10.1. Keys, masks and portable layers

`motion.chroma` measures color distance in linear Rec.709 chroma, applies spill suppression and multiplies the existing alpha. `motion.window` uses an integer `count` of 3–24 normalized, independently keyframable vertices in draw order, defaulting to four. Use `x0`, `y0` through `x23`, `y23`. The default `shape` is `polygon`. For `spline`, close a uniform Catmull–Rom curve through the control points, tessellating each arc into eight equal parameter steps. Tracked windows accept a consistent vertex count at each measured frame. Screen corner pinning still requires exactly four corners. The even-odd fill has feather measured in picture heights and optional inversion. Hue width is a circular half-width in degrees. At 180° all hues qualify. Modes apply a secondary correction, multiply alpha, or show an opaque matte. The correction uses a five-point piecewise linear curve with fixed black and white endpoints. The three interior controls are at 25%, 50% and 75%. See [motion.json](motion.json) for defaults, units and limits. The original package digest remains valid only for the original registered effects.

A standalone `ovp.layer.1` JSON preset stores a single title, generator or still slot, a frame length, an ordered effect map and any text style with its font fingerprint. Import checks local shader dependencies, requires the matching font and binds stills to a selected project asset. Presets carry no executable shader or external media paths. The destination gets a fresh track and clip identity. Timing stays in frames.

## 11. Audio links, tracking and analysis

The mixed timeline is sampled at 48000 Hz. The reference analyzer measures RMS, low, mid and high frequency envelopes and 48 logarithmic bands from 40 Hz through 16 kHz every 960 samples. Kick, snare and hat are energy estimates. Beat timestamps follow measured transient peaks. BPM summarizes intervals and may be zero when there is insufficient evidence. The analyzer estimates section boundaries from changes in energy. These measurements are editorial aids. The saved timing data defines the edit.

Beat and bar markers use `music_beat_` IDs and labels beginning with Beat or Bar. Analysis section markers use `music_section_`. Replacing the grid in a half-open frame range must preserve markers outside that range, even if the beat count or offset changes. Imported song sections use `mv_section_` and survive reanalysis. A `motion.link` targets one numeric parameter of another effect on the same clip. The target must exist and must not be timewarp or another link. One link may drive a given parameter. Its output is low + (high − low) × envelope. The envelope is a 0–1 clip-local curve. For a clip starting on frame S, sample each local frame i over [B(S + i) − B(S), B(S + i + 1) − B(S)) relative to the selected mix. Both endpoints must lie in the target range. Frequency bands are indexed 0–47. Links remain editable and reproducible after reopening. Run the link compiler again to resample a changed mix.

Tracked screen replacement uses the four destination corners in clockwise order from upper left. Each coordinate has its own editable curve. Reject singular transforms during rendering. Reframing writes a standard transform. Face avoidance writes a title position curve. A supplied face box is `[left,top,right,bottom]`. A measurement array is sampled every stride local frames. Missing observations are reported for manual review.

An embedded matte or depth map uses `maps` entries of the form `[localFrame,hexPng]` in strictly increasing order. Each image is an 8-bit single-channel 192×108 grayscale PNG covering the entire canvas. Decode values as linear data, interpolate bilinearly in space and linearly in time and hold the nearest endpoint outside the range. An effect may contain up to 1800 entries and 8 million hex characters total. Each image uses at most 65536 hex characters. Embedded maps and external asset references are mutually exclusive. Embedded masks use the luma shape. A head trim or split shifts key, word and map coordinates by the source window offset. Negative local times retain their original values.

## 12. Music video interchange and review

Studio serves the editing guide at `ovp://studio/guide`, the shader authoring guide at `ovp://studio/shaders` and the package schema at `ovp://studio/shaders/schema` through MCP `resources/list` and `resources/read`. These static resources contain public documentation only. Discover project tools with `tools/list` and consult the live grant for current access. Desktop discovery adds `media_list`, `media_import`, `media_import_status`, `export_start` and `export_status` and allows an empty `project_inspect` request. Use the returned revision after importing. `serverInfo.version` identifies the application release. Project and transaction schema versions remain independent.

Desktop `project_inspect` reports `access` for the current project and client. Only the local application may authorize a mode, duration and optional media folder. Revocation and expiry are checked on use. Existing grants with no mode remain Supervised. Access settings are local and do not travel in project.json.

- **Supervised** requires a local decision for each import batch, shader submission and export. Agents can commit to authorized private cuts.
- **Trusted** additionally allows automatic import of named files under the selected media folder, installation of validated shader submissions and export of an exact cut revision to a fresh file under the project’s Exports folder. A mixed import batch requires review. Studio announces the first playable edit in an alternate without changing the editor’s active cut.
- **Autonomous** additionally permits `project_commit` on Original through the normal validated, attributed and undoable transaction path. Only a live desktop grant with this mode can confer that permission on a desktop agent.

Use `project_commit` to deliver a playable edit on the authorized cut. Use `proposal_stage` for explicit review or changes to a protected Original. A local reviewer may preview a current proposal as an alternate cut without deciding it. The preview must match the displayed revision and review digest. Only a local decision can apply a pending proposal to Original.

`shader_list` exposes installed hashes and manifests plus built-in example source. `shader_validate` checks a draft without installing it. `shader_preview` accepts a draft package or an approved hash and requires preview access. `shader_submit` requires read, compile and stage permissions. It queues a draft for review unless desktop access allows automatic installation. Agents cannot read local shader files. `shader_apply` and `shader_remove` compile proposed edits for the standard transaction and review flow.

`motion_catalog` exposes the registered descriptor, its digest and shader vocabulary. `motion_compile`, `music_video_import` and `vision_compile` return a report and, for edits, a validated transaction bound to the inspected revision. Clients validate the transaction, then commit to an authorized cut or stage it for review. A compile request never changes the document. `music_analyze` and `visual_qc` return reports. Preview and vision requests need preview access. [Tool schemas](schemas/mcp-tools.json) define inputs and permissions are checked against the active grant.

Import consumes declarative `edl.json` and `song.json` objects. Resolve source codes and the soundtrack against already imported assets, using the optional `assets` map to disambiguate. Require an empty timeline. Set song FPS first, round absolute shot boundaries to frames, convert seconds to reduced source rationals and place soundtrack audio in samples. Main cuts share a video track. Overlapping overlays get separate tracks. Import fixed BPM plus origin or explicit beat times, sections, generated backgrounds, black, supported poses, dissolves, accents, grades and blend modes as editable entries. Inspect the loss report. Supply custom rendered plates when the edit relies on external scripts or effects. The importer never runs the originating project. Report nonempty drops, shocks, countdowns and letterbox cues for review because their visible treatment depends on external code.

Shot in-points are seconds from the first picture in the selected stream. Recover simple frame fractions within the floating-point precision of the shot’s timestamps, including when a short in-point comes from subtracting two late sync times. Preserve explicitly rounded decimals. Add the stream startOffset when converting to the asset clock, before calculating the initial frame for reverse playback. Start the soundtrack at timeline sample zero with its audio stream startOffset as sourceIn.

Ignore count-in beats before the cut and beats beyond its last frame. Keep original beat indices and favor downbeats when several beats round to one frame. If all beats would exceed 1000 operations, keep the cuts and section markers first, then place downbeats at a regular interval across the edit. The report gives the number of distinct in-range beat positions in beats and the number placed in beatMarkers, with a warning when these differ.

On import, supported camera SMPTE labels become sourceTimecode at the first picture frame. Drop-frame labels at 30000/1001 and 60000/1001 skip two and four numbers respectively at each minute except every tenth. Broadcast WAV time_reference becomes an exact rational number of seconds since midnight in ovp.probe.sampleClock. Clock alignment accounts for source trims and stream origins on unit-speed recordings. Reject non-overlapping clocks. During a sync preview with at least 60 seconds of overlap, compare the last five seconds after applying the predicted lag. Flag residual differences of at least 20 ms or inconclusive correlation. Alignment preserves duration.

Scene detection analyzes at most 3600 frames of a selected picture clip. The result contains candidate timeline frames. In review mode, `splitFrames` and `markerFrames` must be disjoint subsets of the current candidates without duplicates, with 1 to 450 frames in total. Omitted candidates leave no edit. Recheck the selection before generating a single transaction. Markers use sequence time. Splits proceed from last to first and include linked members at their corresponding frame or sample positions.

Visual review scans a half-open interval of up to 3600 rendered frames and reports suspected black ranges, freezes, isolated flashes, low text contrast and short reading times. Reading estimates use a one-second minimum and 20 characters per second. Review findings at the indicated frames. Analysis does not automatically remove frames or modify the edit.
