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

The collector must stage the complete package beside its destination, reject existing destinations and publish only after validation. `collection.json` records version 1, the exported revision and schema, media file count, history inclusion and runtime dependencies. Installed code, executable workers, font binaries, permission grants and credentials are excluded. A recipient must install matching fonts and effects independently. Unreferenced caches and unaccepted takes are excluded. Review optional metadata before sharing.

Studio records durable commits in a device-local SQLite journal. The portable JSON is a snapshot, so an interrupted write may leave a newer journal head. External edits require explicit reconciliation. Working copies and imported packages never confer access to the source machine.

## 3. Incremental storage and validation

Revision patches and checkpoints support incremental journal replay. A V5 portable save also writes canonical UTF-8 JSON chunks under `segments`. Store the project header with an empty sequence map. Store one header per sequence with an empty clip map. Bucket clip records by the first SHA-256 byte of their UTF-8 ID modulo 16. A non-empty bucket contains a map of complete clips. Store an empty bucket as null in the manifest. Name chunks with the lowercase SHA-256 of their canonical bytes and the suffix `.json`.

The manifest has `format: "ovp-segments"`, `version: 1`, `snapshot` (SHA-256 of the exact portable JSON bytes), `meta` (project header digest) and `sequences` (sequence IDs mapped to a metadata digest and 16 ordered bucket references). Publish a manifest atomically after its chunks. A changed clip rewrites its bucket. A revision change also changes the project header. Unchanged chunk files are reused. The full portable JSON remains the interchange source of truth.

Selective readers check the snapshot binding, load only the specified sequence’s chunks and verify all addressed bytes before decoding. Missing, altered or stale indexes require rebuilding from the checked portable document. These indexes accelerate access and are never authorization to commit. A full open, imported change or proposed merge requires full domain validation. A reducer starting from a validated head may check only the final values of renamed clips and reuse untouched leaf sequences with unchanged dependencies. Always recheck affected parents against the new child duration.

## 4. Time, reverse and freeze

Video and caption timeline coordinates are integral sequence frames. Audio timeline coordinates are integral sample frames at 48,000 Hz. Intervals are half-open. For rate N/D, picture boundary f corresponds to floor(f × 48000 × D / N) audio samples. Convert both endpoints separately. Preserve intentional offsets.

`sourceIn` is a nonnegative rational time in seconds at the first displayed sample. For a clip-local index k, source time equals `sourceIn + (k / trackRate) × speed`. V5 allows negative picture speed for reverse and exactly `0/1` for freeze. A reverse clip starts on the last desired picture, not one past it. For example, to reverse the first 48 frames of 24 fps footage, use `sourceIn = 47/24`, `speed = -1/1` and `length = 48`. Freeze reads the same timestamp for every frame. Text, stills and placeholders retain their static timing constraints.

A positive rate envelope on the versioned `core.timewarp` effect multiplies the base speed. Per-frame rate samples use the left edge of the output interval, with hold or linear interpolation and held exterior values. Sum the samples over the interval from zero to k, negate for negative handles and round the integrated total to billionths before multiplying by the signed speed and dividing by the track rate. Multiple active time maps on one clip are invalid. A trim or split advances the origin through the same map and rebases every key without discarding exterior keys.

Forward coverage must include the mapped end boundary. Reverse and freeze validate the first and last displayed samples against the half-open stream span. Validate transition handles in the actual playback direction. Audio speed stays positive. Studio’s pitch-preserving mixer supports 0.25× through 4× constant audio speed. A picture direction change never reverses linked audio implicitly.

Use `clip.playback` to change `sourceIn` and `speed` together. Its other arguments are `sequenceId` and `clipId`. Existing `clip.speed` retains the current origin. Track locks and revision checks still apply.

## 5. Mixed-rate nesting and transitions

Nested sequences form an acyclic graph of at most 16 levels. The parent’s source mapping yields seconds. Select the child picture at floor(mapped seconds × child FPS). Resolve each nesting level independently. A child may have a different rational frame rate from its parent. Audio stays sample based. Revalidate parent ranges when child content changes. This profile uses frame selection without synthetic interpolation.

Existing `dissolve` and `equalPower` transitions retain V4 semantics. V5 accepts a portable video mix envelope in the transition’s `kind` field.

```json
{"envelope":{"id":"late","version":1,"weights":[0,1000,10000]}}
```

The identifier names a curve. Version 1 stores 2–256 unsigned weights in basis points. Start at 0, end at 10000 and keep each value in that range. Let t be the normalized frame-center position over the transition. Evaluate weights at t × (count − 1) with linear interpolation and divide by 10000. This is the incoming picture weight. Use the complement for the outgoing picture in the project blend space. Both sides require the same coverage and adjacency checks as a dissolve. Presets can travel without executable code. Unknown envelope versions must fail explicitly.

Effects retain the namespaced type, semantic version, parameter object and package identity contract. Register new implementations through verified manifests. Preserve unavailable effects during unrelated edits, warn during diagnostic preview and refuse a fidelity export that would silently drop one.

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

`sequence.routing` replaces a whole graph in one verified edit with fields `sequenceId` and `routing`. An empty object clears the override. A locked audio track prevents changing the shared graph.

## 7. Portable history and merge

By default a package carries only the main cut. Explicit inclusion exports **all branches, including private drafts**, along with any media reachable in their revisions. Treat the history file as a snapshot of the export, never a live replica. Recollect after further edits to ship updated history.

Version 1 of the editorial archive contains a validated `root`, a `branches` array and ordered `changes`. Each change contains revision, parent, branch, reversible JSON Pointer patches, result digest, timestamp and optional undo/redo marker. Patch triples consist of path, before and after. An empty array encodes absence. A one-item array contains a value, including JSON null. Import only into a fresh local lineage. Verify branch ancestry, every reconstructed snapshot, before/after patches, media, revision digests and final main head before publishing. Issue local import receipts. Do not replay previous access grants, proposals, remote operations or prior approvals. An ordinary snapshot open starts a new history root.

For semantic merge, compare two descendants with a common base of the same project ID and schema. Ignore revision alone. Coalesce rational pairs and ordered arrays, including key lists, as indivisible values. Merge identical or disjoint edits. Reject competing values, conflicting orders and deletion against a descendant edit. Validate the complete result, including new overlaps, dependency cycles and source bounds. A successful offline merge gets the local revision plus one. A conflict returns paths, reasons and values, leaving the output path untouched. The caller supplies the common ancestor and reviews the result before replacing any working edit.

## 8. Compatibility and release policy

1. Studio has a single native project format. Earlier drafts are development references. Compatibility tooling may read and round-trip V4 fixtures or convert them to the current schema in a separate output. Preserve IDs, revision, timing, provenance and optional fields. Refuse automatic reinterpretation of V4 metadata already named `ovp.routing`.
2. V5 writers must declare this exact draft version. Reject unknown schema versions before editing. Older tools must not silently down-convert signed timing, mixed-rate nesting, envelopes or bus graphs. No automatic downgrade is defined.
3. Tolerate unknown optional namespaced data by preserving it. A required unknown feature prevents mutation and rendering. Studio can offer inspection of otherwise understood data. Data affecting rendering must never be smuggled in as ignorable metadata.
4. Validate transaction versions independently. V4 transactions retain the original operation set. V5-only operations require a V5 project. Plugin, handoff, history and segment protocols have independent version numbers. Tool discovery must apply the active grant. Human decisions stay local.
5. AI model selection, provider credentials and paid generation belong to external agents. Studio accepts validated media and reviews proposed edits over MCP. Live collaboration, synchronization services and a plugin marketplace are outside this release.
