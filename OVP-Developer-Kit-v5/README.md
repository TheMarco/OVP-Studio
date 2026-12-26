# Open Video Project · V5 developer kit

This kit targets `5.0.0-draft.1`. It includes a Rust SDK, the `ovp-check` command, a numbered video fixture and JSON schemas. The validator runs without Studio, a GPU, FFmpeg or an AI account. See the [V5 specification](OVP-Architecture-v5.md) for timing, routing, packaging, history and compatibility rules.

## Quick start

Use Rust 1.93 or newer. After extracting the ZIP, run these commands from `OVP-SDK-5`, the workspace root. The first build needs the locked Cargo dependencies or a populated local cache.

```sh
cargo build --locked --release -p ovp-sdk
kit=OVP-Developer-Kit-v5
target/release/ovp-check validate "$kit/examples"
target/release/ovp-check apply "$kit/examples" "$kit/examples/reverse.json" reversed.json
target/release/ovp-check diff "$kit/examples" reversed.json
target/release/ovp-check apply "$kit/examples" "$kit/examples/timewarp.json" ramped.json
cargo test --locked -p ovp-sdk
```

A matching Apple Silicon validator is included in the Mac application under `Contents/MacOS/ovp-check`. Each command emits JSON. Success exits 0. Invalid input or I/O failure exits 1. An unresolved three-way merge exits 2 and writes no project. Output snapshots use new paths and keep relative references. On a second run, choose unused output filenames and update the `diff` command to match. An existing destination is never replaced. If you move a document, move its referenced media too.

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

## Versioned contracts

- [Project](schemas/project.schema.json), [transactions](schemas/transaction.schema.json), [receipts](schemas/receipt.schema.json) and [errors](schemas/error.schema.json)
- [Expanded agent contracts](schemas/expanded-tools.json) and [compact tool discovery](schemas/mcp-tools.json)
- [Collection](schemas/collection.schema.json), [history](schemas/history.schema.json) and [segment index](schemas/segment-index.schema.json), each with wire version 1. The [presentation index](schemas/index.schema.json) is for variable-rate media.
- [Speed ramp](examples/timewarp.json), [registered descriptor](studio-effects.json) and [inspector controls](schemas/inspector.json)
- [Reference snapshot](examples/project.json), [tail trim](examples/trim.json), [reverse](examples/reverse.json) and [numbered media](examples/media/numbered.mov)

The project and transaction schemas target `5.0.0-draft.1`. Agent tools cover both draft generations. The unchanged plugin, job, receipt, error, intent, proposal, handoff and presentation-index contracts keep their own identifiers. The workspace includes the earlier normative chapters and reference fixtures used to verify shared behavior.
