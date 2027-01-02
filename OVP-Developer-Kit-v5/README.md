# Open Video Project · V5 developer kit

This kit targets `5.0.0-draft.1`. It includes a Rust SDK, the `ovp-check` command, a numbered video fixture and JSON schemas. The validator runs without Studio, a GPU, FFmpeg or an AI account. See the [V5 specification](OVP-Architecture-v5.md) for timing, routing, packaging, history and compatibility rules.

## Editor help in this checkout

The [offline manual](Studio-Help.html#ask-studio) includes features under development after 0.9.0. Ask Studio searches this manual in the editor. Its optional local model and runtime are independent of the Rust SDK, validator and project format. The SDK ZIP includes the manual and its [editing glossary](Studio-Help.html#glossary). Model weights are an optional download in the editor. Try [Make your first edit](Studio-Help.html#quick-start) or [Find a control](Studio-Help.html#show-me). On Mac, see [Media Pool layouts](Studio-Help.html#media-layout), [timeline placement](Studio-Help.html#place-media) and the [grading walkthrough](Studio-Help.html#color).

The [suite edition](https://themarco.github.io/NeuralCreativeSuite/#downloads) includes Hub on Mac, Windows and Linux. Follow the [Studio installation guide](Studio-Help.html#install) for your platform. Hub provider connections and MCP editor pairing have separate permissions.

## Quick start

**Windows and Linux suite 0.2.7, Studio build 3** · Pair an agent with the open project to request media from connected providers through Neural Hub. Review paid requests in Hub. Verified results import automatically for Trusted and Autonomous agents. Supervised imports require review. [See the workflow](MCP-GUIDE.md#agent-generation-through-neural-hub-suite-027).


For an assistant editing in Studio, start with the [MCP editing guide](MCP-GUIDE.md). Studio also serves it as `ovp://studio/guide`. The [offline editor manual](Studio-Help.html) walks through the same features in the desktop interface.

Use Rust 1.93 or newer. After extracting the ZIP, run these commands from `OVP-SDK-5`, the workspace root. The first build needs the locked Cargo dependencies or a populated local cache.

```sh
cargo build --locked --release -p ovp-sdk
kit=OVP-Developer-Kit-v5
target/release/ovp-check validate "$kit/examples"
target/release/ovp-check apply "$kit/examples" "$kit/examples/reverse.json" reversed.json
target/release/ovp-check diff "$kit/examples" reversed.json
target/release/ovp-check apply "$kit/examples" "$kit/examples/scene-batches.json" shots.json
target/release/ovp-check apply "$kit/examples" "$kit/examples/timewarp.json" ramped.json
cargo test --locked -p ovp-sdk
```

A matching Apple Silicon validator is included in the Mac application under `Contents/MacOS/ovp-check`. Each command emits JSON. Success exits 0. Invalid input or I/O failure exits 1. An unresolved three-way merge exits 2 and writes no project. Output snapshots use new paths and keep relative references. On a second run, choose unused output filenames and update the `diff` command to match. An existing destination is never replaced. If you move a document, move its referenced media too.

### Follow the examples

- [Scene batches](examples/scene-batches.json) splits the SDK’s 144-frame opening shot at frames 96 and 48 in that order. The next operation scales the middle and final shots. Run `target/release/ovp-check diff OVP-Developer-Kit-v5/examples shots.json` after the quick start to inspect the three clips.
- [Swap two shots](examples/clip-batches.json) lifts the original clip and places its second half first. Both placements keep exact source times and fit in one undoable edit.
- [Practice subtitles](examples/north-atlantic.srt) follow the three shots of the 24 fps [North Atlantic project](https://themarco.github.io/OVP-Studio/assets/north-atlantic.zip). Open the untrimmed project and follow the [caption exercise](Studio-Help.html#practice-captions). The second cue covers frames 96 through 167.
- Read the [operation rules](OVP-Architecture-v5.md) for linked splits, marker movement, caption batches and editable animation keys. Keep each ordered transaction intact when submitting it for review.

## Compatibility with Studio builds

Studio 0.9.0 adds live collaboration to the local MCP bridge. The V5 project schema version is unchanged. Use the installed server’s `tools/list` and `available_actions` to check what a particular build and cut allow. The [0.10.0 guide](Studio-Help.html#whats-new) shows the editor controls.

- For shared edits, read the [MCP guide](MCP-GUIDE.md). Inspect the cut, announce the task and retain the returned run ID. An agent’s reservation yields to a human drag. Preserve the exact transaction ID across retries. A lost reply can follow a successful save.
- Live presence and previews belong to a Studio session. Do not write them into project JSON. Reconnect to the bridge to recover missed events and refresh your view when instructed.

- A [mask transition](Studio-Help.html#media-transitions) references an asset and picture stream. Preserve its settings and include that media when collecting a project. Older readers can reject the mask even when the project’s schema version matches.
- [Bézier easing](Studio-Help.html#custom-easing) writes editable keys. Preserve `generated` on intermediate samples. The [keyframe clipboard](Studio-Help.html#copy-keys) pairs offsets with the source rate so a paste can convert between picture frames and 48 kHz audio samples.
- [Dynamic loudness](Studio-Help.html#dynamic-loudness) writes a separate `audio.gain` effect named `ovp_level`. Keep the clip’s other gain effects and fades.
- [Clip usage](Studio-Help.html#clip-usage) and [background previews](Studio-Help.html#background-preview) return reports. No saved operation or preview media needs to travel with the document.

The four Rust crates use [Apache-2.0](../LICENSE-APACHE). The bundled [Shader SDK](../OVP-Shader-SDK/README.md#license) has its own GPL-3.0-or-later license. See [project credits](Studio-Help.html#credits) for component acknowledgements and the projects that inspired these workflows.

### Neural Hub intake in the suite edition

With suite 0.2.5, **Create in Neural Hub…** can return MP4 video, PNG images and WAV audio. The person using Hub selects the tool and account and approves each generation. The editing agent has no spending permission. After an import, refresh the cut and media list before editing. Importing an asset leaves the timeline unchanged.

The Mac installer requires Neural Hub. **OVP Studio → Manage Hub Connections…** opens the shared provider list. Importing media remains optional.

External creation runs in a companion app. Both shells import approved files with the normal V5 branch media importer. Media approval can advance the revision without adding a clip. Inspect the destination cut again before editing. Project files contain local assets, with no Hub dependency or provider credential. No new V5 command or agent grant is required.

## Using the SDK

Extract the archive beside your Rust project. Add the path dependency below to Cargo.toml, put the Rust example in `src/main.rs` and run `cargo run` from your project directory. Keep the extracted workspace together so Cargo can find the three sibling crates that implement the wire format, exact time and editing rules.

```toml
[dependencies]
ovp-sdk = { path = "../OVP-SDK-5/OVP-Developer-Kit-v5" }
```

```rust
use ovp_sdk::{edit, format, read, semantic};
use std::path::Path;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let examples = Path::new("../OVP-SDK-5/OVP-Developer-Kit-v5/examples");
    let original = read(examples)?;
    let tx = format::parse_dto(&std::fs::read_to_string(examples.join("trim.json"))?)?;
    let draft = edit(&original, &tx)?;
    for change in semantic::diff(&original, &draft)? {
        println!("{}", change.path);
    }
    Ok(())
}
```

`read` accepts a JSON file or a directory containing `project.json`. `parse` checks strict JSON, the matching schema and editorial invariants. `upgrade` creates a V5 copy of a valid V4 snapshot. `edit` reduces a transaction without editing the input. `write_new` validates before publishing. `semantic::merge` returns either a project or explicit conflicts. The `routing`, `segments`, `time` and `format` modules expose the underlying primitives.

## Useful commands

| Command | Result |
|---|---|
| `ovp-check validate PROJECT` | Strict JSON, project schema and editorial rules, even when media is offline |
| `ovp-check validate --package Film.ovp` | Also check the current index, all referenced chunks, reconstructed snapshot, material hashes, timing, LUTs and optional collection and history records |
| `ovp-check upgrade OLD OUT.json` | New V5 JSON with unchanged media references |
| `ovp-check apply PROJECT TX.json OUT.json` | One validated edit |
| `ovp-check diff BEFORE AFTER` | Changes keyed by stable JSON Pointer paths |
| `ovp-check merge BASE OURS THEIRS OUT.json` | Valid merged document or conflict report |
| `ovp-check index DIRECTORY` | Refresh the segment index, reclaim obsolete chunks and report `newChunks` and `reusedChunks` |
| `ovp-check sequence DIRECTORY ID` | Read one sequence after verifying the index against project.json |

Package validation reads the current document and checks the structure of any archived history. Only a history restore replays revisions and verifies historical media. A missing or stale index can be rebuilt with `ovp-check index Film.ovp` after checking `project.json`. Corrupt media must be repaired separately.

The companion Studio CLI handles media collection, local journals, rendering and permissions. Use `ovp project package SOURCE --out Film.ovp` for a portable copy. Add `--history` only when every branch may be shared. Use `ovp project verify-package Film.ovp` to check media and timing. Run `ovp project restore-package-history Film.ovp` before the first open on the receiving machine to adopt the included edit graph.

## Motion and music video edits

Open [Afterglow.ovp](examples/motion/Afterglow.ovp/project.json) in Studio for a self-contained four-second study with seven editable layers. It has a silent soundtrack.

Use [the motion example](examples/motion.json) with the original example project. It screens a pulsing grid over the picture. The standalone validator checks the whole transaction including the shader stack, parameter bounds, source kind, feature declaration and descriptor hash.

```sh
target/release/ovp-check apply OVP-Developer-Kit-v5/examples OVP-Developer-Kit-v5/examples/motion.json motion-cut.json
target/release/ovp-check validate motion-cut.json
```

In Rust, `ovp_sdk::motion::catalog()` returns the [registered motion effects](motion.json) with defaults, ranges, options, the package digest and shader tokens. Call `motion::effect("motion.finish", serde_json::json!({"grain":0.2}))` to construct an instance. Submit it in an ordinary `effect.put` through `edit`. The reducer manages the `studio.motion` feature bit. No GPU, model download or interpreter is needed to validate or edit saved maps and automation.

Agents start with `project_inspect`, then call `motion_catalog`. This example creates an editable title. Replace the project ID and branch with the values returned by inspection. Use the returned transaction in `proposal_stage`, then review it in Studio.

```json
{"projectId":"film","branchId":"main","action":"layer","start":24,"length":48,"text":"Hold it","effects":[{"type":"motion.type","params":{"mode":"karaoke","words":[[0,24],[24,48]]}}]}
```

Send this object to `motion_compile`. Use `action: "title"` with `clipId` and `text` to change copy. The karaoke action times a selected title to marked beats and otherwise divides its duration between words. For audio links supply the target effect ID, parameter name, channel and range. Read [the V5 specification](OVP-Architecture-v5.md) for the compositing order, shader language, local sampling, analysis interchange and limits. The optional `scripts/setup_vision.py` installer is included in the archive for Studio users.

## Installed shaders

Start with the [Shader SDK](../OVP-Shader-SDK/README.md), [schema](../OVP-Shader-SDK/package.schema.json) and [ten editable examples](../OVP-Shader-SDK/examples). Use `ovp shader validate` on a package and `ovp shader preview` for a GPU check. The standalone domain library can preserve unavailable effect references. Validating an installed `shader.plugin` requires the host to register its approved manifest. Studio owns compilation and rendering. The [MCP guide](MCP-GUIDE.md) covers desktop access modes, playable edits, proposals and exports.

## Versioned contracts

- [Project](schemas/project.schema.json), [transactions](schemas/transaction.schema.json), [receipts](schemas/receipt.schema.json) and [errors](schemas/error.schema.json)
- [Expanded agent contracts](schemas/expanded-tools.json) and [compact tool discovery](schemas/mcp-tools.json)
- [Collection](schemas/collection.schema.json), [history](schemas/history.schema.json) and [segment index](schemas/segment-index.schema.json), each with wire version 1. The [presentation index](schemas/index.schema.json) is for variable-rate media.
- [Speed ramp](examples/timewarp.json), [registered descriptor](studio-effects.json) and [inspector controls](schemas/inspector.json)
- [Reference snapshot](examples/project.json), [tail trim](examples/trim.json), [reverse](examples/reverse.json) and [numbered media](examples/media/numbered.mov)

The project and transaction schemas target `5.0.0-draft.1`. Agent tools cover both draft generations. The unchanged plugin, job, receipt, error, intent, proposal, handoff and presentation-index contracts keep their own identifiers. The workspace includes the earlier normative chapters and reference fixtures used to verify shared behavior.
