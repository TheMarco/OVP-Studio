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
