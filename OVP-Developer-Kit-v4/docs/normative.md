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
