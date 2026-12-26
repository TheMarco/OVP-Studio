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
