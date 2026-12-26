# Open Video Project · revision 4

Start with **OVP-Architecture-v4.md** for the single-file edition (Chapters 1–14 + Appendices A–M). For an agent with limited context use the chapters in `docs/`. The separate files in `schemas/` contain the authoritative machine contracts (`4.0.0-draft.1`). Initial development targets macOS arm64. This kit provides a runnable reference and production architecture baseline.

| File | Purpose |
|---|---|
| `docs/decisions.md` | Executive summary, V3 → V4 changelog, ADRs, glossary and scope |
| `docs/product.md` | Chapters 1–2: Product outcomes, desktop UX and human review |
| `docs/normative.md` | Chapters 3–5: Format, per-stream timing, SDR color registry, 34 commands, migration |
| `docs/agents.md` | Chapter 6: Unified 22-tool MCP discovery/validation, 5 intents, branches and SQLite store |
| `docs/runtime.md` | Chapters 7–10: Rust, Tauri underlay/native viewer, Metal/VideoToolbox, AI jobs, plugins, licensing |
| `docs/research.md` | Chapters 11–12: Companion app reviews, engine evidence, golden dissolve and SDR transfer vectors |
| `docs/backlog.md` | Chapters 13–14: Verification, v0.1 cut line, P0–P5 roadmap and reference register |
| `AGENTS.md` and `CLAUDE.md` | First assignment for implementation agents |

## Try the workflow

Open `First-cut.html` locally for a single-tail interaction demo (see `walkthrough.md`). Run `tools/rehearsal.py` to exercise the branch-ready SQLite workflow with mock actors: it compiles a linked trim, stages it, reopens the database, records acceptance, re-evaluates a grade after a human extension, rejects stale approvals, and selectively reverses the grading run while retaining the human extension. Output is recorded in `evidence/rehearsal.json`.

## Reproduce

Use Python 3.12 in a virtual environment with `jsonschema==4.26.0`. Tests also use Node.js (v22+) for the browser harness and cross-language JCS digest vectors. Media probes need `ffmpeg` and `ffprobe` (plus optional `melt` if re-probing MLT). From the extracted kit root run:

```sh
python3 -m pip install -r requirements.txt
python3 -B tools/rehearsal.py
python3 -B tools/inspect_edit.py fixture/project.json fixture/trim.json fixture/extend.json --receipts
python3 -B tests/conformance.py
OVP_FULL_10K=1 python3 -B tests/operations.py
python3 -B tests/review.py
node tests/harness.cjs
python3 -B eval/test_scorer.py
python3 -B eval/benchmark.py
python3 -B fixture/check_frames.py
python3 -B golden/check_dissolve.py
python3 -B golden/check_dissolve.py --transfer-vectors
```

The three domain suites contain **28 + 8 + 23 = 59 tests** (up from 49 in V3). The optional benchmark has 7 scorer checks and 6 offline mock cases. No live LLM measurement is bundled; read `eval/README.md` before running against an endpoint. The default golden check gates FFmpeg and emits exact SDR transfer vectors (`srgb`, `rec709-scene`, `bt1886`); preserved Linux MLT 7.30 dissolve failure evidence lives in `evidence/linux-mlt-7.30-dissolve.json`.

`tools/contracts.py` regenerates all schemas (including both `mcp-tools.json` and `expanded-tools.json` from a single source in `tools/catalog.py`) and canonical fixtures. `tools/reference.py` is the pure strict reducer; `tools/migrate.py` upgrades v3 (`3.0.0-draft.1`) snapshots to v4 (`4.0.0-draft.1`); `tools/workflow.py` adds the 5-intent compiler, private multi-edit branches, and conservative SQLite review/revert store. Neither serves remote callers. Keep the separately distributed v2 and v3 kits for historical reproduction.
