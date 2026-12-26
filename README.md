# OVP Studio

[Website](https://themarco.github.io/OVP-Studio/) · [Mac preview](https://github.com/TheMarco/OVP-Studio/releases/tag/v0.1.0) · [Manual](https://themarco.github.io/OVP-Studio/manual/) · [OVP format](https://themarco.github.io/OVP-Studio/format/) · [Developer kit](https://themarco.github.io/OVP-Studio/files/OVP-Developer-Kit-v5.zip)

OVP Studio saves Open Video Project documents as `.ovp` packages. The native Apple Silicon editor, Tauri desktop client, CLI and local MCP adapter share a Rust reducer and SQLite history. See the [format specification](OVP-Developer-Kit-v5/OVP-Architecture-v5.md) for the JSON representation and editing rules.

Try the [interactive ripple trim](https://themarco.github.io/OVP-Studio/#try) in your browser. To try it in Studio, download the [North Atlantic sample project](https://themarco.github.io/OVP-Studio/assets/north-atlantic.zip), unzip it and open `North Atlantic.ovp`.

**Release status** — The Apple Silicon test image passed [project checks](reports/v5.json) and [interchange tests](reports/interchange.json). The [V5 review follow-up](reports/v5-hardening.md) covers the format, SDK and editor changes. The [verification report](reports/v0.1-acceptance.md) identifies which checks ran on each build. The [Mac app and disk image](https://github.com/TheMarco/OVP-Studio/releases/tag/v0.1.0) are signed with Developer ID and notarized by Apple. If you downloaded the earlier locally signed preview, download the installer again. The Debian ARM64 sample predates V5. Native Windows and Linux V5 qualification remains open.

## Create and save a project

Choose **File → New Project…** on Mac or **New…** in the desktop toolbar. Give the project a name and location, such as `Film.ovp`. Studio saves edits automatically. Press Command-S on Mac or Control-S on Windows and Linux to save immediately. Open the same document to resume editing.

## Share a project with its media

On the main branch, choose **File → Collect Project and Media…** on Mac or **Collect Media…** in the desktop toolbar. Choose a destination for the copy. Studio collects the cut, verified media, timing data and portable color resources. The original project stays open. Install any required fonts and effect implementations on the receiving system and register collected OCIO profiles there.

By default the copy contains the current cut. **Including history shares every branch, including private drafts and their media.** Choose **Restore History** on first open to keep the imported undo history. Collect a new package after editing to share an updated history snapshot.

```sh
ovp project package /path/to/project --out Film.ovp
ovp project verify-package Film.ovp
ovp-check validate --package Film.ovp
```

For a history transfer, add `--history` to the package command. On the receiving system, run `ovp project restore-package-history Film.ovp` before opening the copy. The [standalone SDK guide](OVP-Developer-Kit-v5/README.md) also covers semantic diff, three-way merge and loading a sequence by ID. A successful save reuses unchanged chunks and removes obsolete chunks after publishing the index. The journal keeps the edit history independently. A full `project.json` remains available for interchange.

## AI and agent scope

Use an external agent such as Claude Code or Codex for AI-assisted editing. [Pair the agent over MCP](#pair-an-agent) to inspect a project and stage edits for human review in Studio. The agent handles model selection, provider credentials, external generation and billing. Studio can import the resulting media and preserve its provenance.

Studio excludes direct AI provider connections, in-app provider accounts and spending controls from its product requirements and release checks. This is an intentional scope difference from the V4 reference kit’s [external provider client](OVP-Developer-Kit-v4/docs/agents.md#63-external-provider-client) and [external job requirements](OVP-Developer-Kit-v4/docs/runtime.md#92-job-lifecycle). MCP permissions, human approval, media validation and local analysis remain in scope.

## Build on Apple Silicon

Use macOS 14 or newer, Xcode with the Metal toolchain, Rust 1.93 or newer, Python 3.11 or newer, OpenColorIO 2.1 or newer, pkg-config and FFmpeg with development libraries, FFprobe and the required H.264, HEVC and ProRes encoders. The desktop client and kit checks also use Node and npm. The first build needs access to the locked dependencies.

```sh
brew install ffmpeg pkg-config opencolorio
apps/macos/scripts/package_dmg.sh
open "apps/macos/dist/OVP Studio.app"
```

The script builds the app, CLI, `ovp-check` validator, MCP adapter and engine, bundles FFmpeg and FFprobe, rewrites their library paths, signs the app locally and verifies the disk image. The output is in `apps/macos/dist/`. For the app alone, run `apps/macos/scripts/build_app.sh`. Local ad hoc signing is for testing. The separate [notarization script](apps/macos/scripts/notarize_dmg.sh) uses `APPLE_SIGNING_IDENTITY` and `NOTARY_KEYCHAIN_PROFILE` to sign the nested binaries and submit the app and disk image separately. It staples each ticket and checks Gatekeeper acceptance.

## Build the desktop packages

Build from the repository root. The [CI workflow](.github/workflows/ci.yml) lists the native development dependencies for each system. Both packages use the React client and include the CLI and MCP adapter.

- On Debian or Ubuntu, run `bash scripts/package_linux.sh` with Node, npm, Rust and the native dependencies installed. Install the resulting local package with `sudo apt install ./apps/desktop/dist-packages/ovp-studio_0.1.0-1_$(dpkg --print-architecture).deb`. The script also accepts an existing binary directory for development builds.
- On Windows x64, build the frontend with `npm ci && npm run build` in `apps/desktop`. Return to the root and run `bash scripts/package_windows.sh` in MSYS2 UCRT64 with the [Rust](https://packages.msys2.org/packages/mingw-w64-ucrt-x86_64-rust), [FFmpeg](https://packages.msys2.org/packages/mingw-w64-ucrt-x86_64-ffmpeg) and [OpenColorIO](https://packages.msys2.org/packages/mingw-w64-ucrt-x86_64-opencolorio) packages listed in CI. It stages the portable archive under `apps/desktop/dist-packages` and checks an export with the compiler tools removed from PATH. This workflow is pending a Windows runner. The editor requires WebView2 and linked AAF needs Python. Process workers stay disabled where no sandbox is available.

## Editing with the Mac app

Use Command-Z and Shift-Command-Z for history. Command-click adds or removes clips from a selection. Delete removes the selection in one edit, including linked members when link selection is enabled. Option-drag suppresses snapping. Escape cancels the current drag. Command-Option-L opens the keyboard clip list. Choose **Sequence → Editing Shortcuts** to reassign single-letter commands. **Sequence → Appearance** offers dark, light and system modes.

Studio records each edit immediately in local history. The project file updates after 750 ms idle or five seconds of continuous editing. A manual save writes it immediately.

Studio supports reverse and freeze for picture, variable picture speed, mixed-rate nested sequences and custom transition curves. Reversing a clip mirrors its active speed ramp and leaves linked audio playing forward. Audio tracks can feed named buses with gain, mono folding and stereo channel mapping. Studio outputs stereo.

At 1 GiB the editor warns about growing history. At 2 GiB it pauses new commits until the owner chooses **Keep here** or **Archive a copy**. The second choice writes and verifies a separate SQLite archive beside the local journal. Both keep the complete working history. **Inspect only** leaves the decision pending.

The export picker offers H.264 SDR and ProRes 422 HQ. The two experimental HDR encoders remain available to the command-line test tools. When transferring a timeline, review the loss report. FCPXML carries speed maps. Dense ramps can require a point per frame, and the exporter refuses a ramp that would exceed its one-million-point budget. EDL lists the sampled source interval and requires manual retiming. OTIO stores custom transition envelopes in OVP metadata.

## Open an existing workspace

The portable document is `project.json`. Import local media through Studio or with `ovp project import DIR MEDIA --copy`. Keep referenced media and timing files with the project. Studio verifies approved media against the recorded hash. External files may need to be approved again after a move.

To recover missing media, choose **Locate offline media** in the desktop toolbar or **Locate offline assets** in the Mac media pool. Select the enclosing folder. Studio checks candidates against each original SHA-256 and commits matching relinks together. An unrelated file with the original name cannot replace a missing shot. The single-clip relink command also works for interchange placeholders.

Import scans presentation timestamps even when the two reported frame rates agree. Right-angle display rotations and sample aspect ratios are normalized at decode. Common BT.601 and non-constant-luminance BT.2020 SDR sources are converted to the working gamut. Unsupported transfer functions, ambiguous timestamps and HDR input fail explicitly. Constant-speed audio between 0.25× and 4× uses stereo waveform-similarity overlap-add, including nested mixes. Audio rate ramps are unavailable.

Use Command-click on Mac or Control-click in the desktop timeline to select multiple clips. Move, trim or delete the group as one edit. The inspector marks different parameter values as **Mixed** and applies an edit to clips carrying that effect. The cross-platform client offers a **Detached native monitor** in monitor settings. Its embedded software preview remains available if native presentation fails.

The journal and pairing IDs live in the OS application data directory under `OVP Studio/lineages`. A copy opened in a different directory starts an independent history. On macOS the CLI lives in the app’s `Contents/MacOS` folder or in `target/release` after the build.

When a file changes outside Studio, use **File → Review Project File…**. Inspect the changes, import into main, create a branch, restore the journal version or retry a pending save. For CLI-managed projects, inspect external changes with `ovp project external DIR`. For a decision, pass `--action import|branch|restore|retry` plus the reviewed `--digest` and `--revision`. A changed file or head requires a fresh review. A committed edit can have a pending portable save. Check that the file is current before sharing it.

## Pair an agent

1. In **Pair MCP**, check the project, client identity and expiry. Choose **Start Pairing**.
2. Choose **Copy MCP Config**. Run its local command with the same arguments and add `--confirm-pairing` once. Enter the displayed challenge on standard input within five minutes. The challenge works once.
3. Use the copied configuration in your client. It contains a project path and a pairing ID. The adapter resolves its grant in the OS credential vault and checks authorization on each request. Revoke a pending or active grant in the pairing window.
4. Inspect staged changes in **Agent Review**. The local reviewer can approve, reject, refresh a stale review and selectively reverse a run.

Keep Studio open for a desktop-owned project. The stdio adapter and editor resolve a confirmed pairing from the OS vault for every request. Their [local transport](apps/mcp/src/ipc.rs) uses authenticated encryption and a fresh server challenge per request on a loopback-only endpoint. No HTTP server is involved. Anyone who controls both the owner’s local files and their unlocked credential vault is outside this protection.

After a project is opened in either editor, its device-local journal reserves main edits, pairing issuance and review decisions for Studio. CLI-created projects remain available to headless workflows until opened in the editor. For CLI pairing use `ovp mcp pair PROJECT ACTOR --ttl-minutes 60`. Supply the returned challenge only to the trusted adapter. Use `ovp mcp revoke PROJECT PAIRING_ID` to end access. Keep untrusted clients isolated from the owner's OS account, local journal and credential vault.

## Effects and interchange

Studio extensions for grading, LUTs and retiming use a package hash derived from the [Studio effect descriptor](crates/ovp-domain/src/studio-effects.json). A project folder cannot install a worker. To install a trusted process effect, obtain the expected hash independently and run `ovp install-plugin DIRECTORY --expected-hash HASH`. The host checks the package and requires a working process sandbox. Version 1 uses `rgba8-srgb`. A manifest entry component ending in `_rgba16` selects version 2 with straight-alpha `rgba16le-linear-rec709` frames. Both protocols send a newline-delimited JSON header followed by packed pixels and require one complete result frame. See the [reference worker](crates/ovp-suite/src/test_worker.c). An unavailable effect is preserved with a preview warning and blocks a master that would omit it.

For persistent process effects use an entry ending in `_stream` (8-bit sRGB) or `_stream_rgba16` (16-bit linear Rec.709). The [version 3 protocol](crates/ovp-plan/src/plugins/stream.rs) exchanges a JSON line with `op`, `version` and monotonic `id` per request. Reply with the same fields, `ok` set to true and a `bytes` count of zero except on process. Handshake must declare `deterministic` as true, zero `latency` and `dependencies` of `[0,0]`. Configure supplies format, dimensions and parameters. Process carries a byte count and one packed frame immediately after the line, with the same size in reply. Drain precedes reconfiguration and close. A failed exchange retires the worker. Legacy entries keep the single-frame protocol.

```sh
target/release/ovp interchange export /path/to/project --format aaf --out cut.aaf
target/release/ovp interchange import cut.aaf --out /path/to/new-project
target/release/ovp project relink /path/to/new-project /path/to/media.mov --clip CLIP_ID --sequence main
```

Binary AAF uses linked media and a local Python 3.9+ interpreter with the included pyaaf2 wheel. `aaf-json` exports a diagnostic manifest. Other export formats include `otio`, `fcpxml` and `edl`. Import accepts `.aaf`, `.fcpxml` and `.otio`. Read the loss report. OTIO and FCPXML imports leave media offline until you choose a file. Use **File → Relink Selected Clip…** on Mac or the CLI command above. The project records the requested trim separately while a placeholder is static. Relinking checks known hashes, checks the stream type and validates the resulting edit before commit. Keep the source media available at the chosen path.

## Color and local analysis

To create a project with an OCIO view, run `ovp project init DIR --ocio-config CONFIG --working SPACE --display DISPLAY --view VIEW`. Omitting the last three options asks OCIO for the scene-linear role and default display and view. Use a working space compatible with the compositor’s linear Rec. 709 input. Match your output view to the intended master tags. The preset cannot infer an arbitrary view’s primaries or HDR encoding.

Use `ovp install-ocio DIR CONFIG` to register a matching bundle on another computer. Configuration and resolved transform hashes are checked at load and export. Registering a config from Studio leaves a built-in SDR project unchanged. Missing transforms can produce a preview warning and block export.

On Mac, open **OCIO Color, Local Analysis & Verified Plugins** and choose **Analyze Loudness**. Studio measures the main sequence locally with the streaming 48 kHz mixer. **Show report** reveals the result in Finder. Studio keeps the analysis history and reports beside the journal in application data. An unchanged snapshot reuses its existing report. Mac speech recognition requires on-device support. SRT and VTT import remain available offline.

## Verify a build

The following commands exercise the packaged Mac tools in temporary workspaces. The acceptance test uses Keychain, Metal and real codecs. By default it launches the standalone `ovp-mcp` executable. macOS may ask whether that executable can read the test pairing created by `ovp`. To exercise the CLI’s own paired stdio server instead, run `OVP_TEST_MCP_TRANSPORT=cli python3 scripts/verify_v01_acceptance.py`. The report identifies the server used. The evaluation harness runs the kit scorer and deterministic local MCP tasks. It does not contact a model provider.

```sh
python3 -m venv /tmp/ovp-checks
source /tmp/ovp-checks/bin/activate
python3 -m pip install jsonschema==4.26.0
export OVP_TEST_APP="$PWD/apps/macos/dist/OVP Studio.app"
python3 scripts/generate_inventory.py --check
python3 scripts/generate_inventory.py --bundle "$OVP_TEST_APP" --check
python3 scripts/verify_v5.py
python3 scripts/verify_v01_acceptance.py
python3 scripts/run_eval_harness.py
python3 scripts/verify_interchange.py
python3 scripts/verify_large_edit.py
python3 scripts/verify_long_audio.py
```

The one-hour check writes a temporary 1.38 GB stereo WAV. Use `--seconds 61` for a smaller window-boundary check. With Codex and Claude Code installed, `python3 scripts/verify_mcp_clients.py` checks local tool discovery without a model turn. The Swift timeline index benchmark command is in CI. In a logged-in Mac session, `bash apps/macos/scripts/verify_ui_scale.sh` builds the production SwiftUI timeline and transcript panel against the packaged engine. It sends local ruler events to an offscreen test window, checks the resulting playhead and rendered pixels, decodes native receipts and history, and compares the updated view model with the engine snapshot and an alternate branch.

Without `OVP_TEST_APP`, the harnesses use `target/release`. The [CI workflow](.github/workflows/ci.yml) lists Rust, GPU, storage and frontend checks. For the React client, run `npm ci`, `npm test` and `npm run build` in `apps/desktop`. The native Tauri host also needs the platform development libraries.

## License

The Rust workspace declares GPL-3.0-or-later. See the [third-party notices](THIRD_PARTY_NOTICES.md), [workspace inventory](SPDX-INVENTORY.json) and the license information supplied with the V4 kit. The Mac bundle contains a separate inventory with checksums of its packaged helpers and libraries.
