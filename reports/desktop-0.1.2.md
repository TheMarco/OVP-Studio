# OVP Studio 0.1.2 desktop preview

The [download page](https://themarco.github.io/OVP-Studio/#get) offers three builds. The editors share the V5 document format, Rust timeline engine and proposal review model.

| Platform | Distribution | Desktop |
| --- | --- | --- |
| macOS 14+, Apple silicon | Developer ID signed and Apple-notarized DMG | SwiftUI and Metal |
| Windows x64 | Unsigned portable ZIP, requires WebView2 | Tauri with embedded software preview and an optional native monitor |
| Ubuntu 24.04 x86-64 | Debian package with dependencies installed by apt | Tauri with embedded software preview and an optional native monitor |

## Agent workflows

Use **Connect Agent** to install a fixed `ovp-mcp --stdio` entry for Claude Code, Cursor or Codex. Mac and Windows also offer Claude Desktop. Leave the editor open and restart the agent. When it connects, Studio asks for access to the current project and shows the launcher and duration. Switch projects to change the target. Each project has independent grants and a **Revoke** action.

The [shared broker](../apps/mcp/src/studio.rs) uses [Unix sockets](../apps/mcp/src/studio/socket.rs) or [local Windows pipes](../apps/mcp/src/studio/pipe.rs). A project grant lets the agent inspect media and propose edits. Importing additional local files requires a separate confirmation of the exact list. A batch may contain up to 128 files. Accepting an import copies the media. Accepting a proposal applies the edit to the main timeline.

## Verification scope

- The [native build jobs](https://github.com/TheMarco/OVP-Studio/actions/workflows/ci.yml) run frontend checks and Rust tests, including config merges, project isolation, expiry and revocation, failed imports, atomic batch import and staging against an empty sequence.
- On Ubuntu the job installs the generated package. On Windows it extracts the portable ZIP. The [desktop check](../scripts/verify_desktop_agent.py) starts the actual editor, waits for the webview to open the demo, starts the shipped relay, discovers its tools and dismisses the permission dialog. The agent must receive a denial. The CLI export checks independently count 144 video frames with FFprobe.
- On Mac, the signed build passed the [offline acceptance workflow](../scripts/verify_v01_acceptance.py), [V5 checks](../scripts/verify_v5.py) and [agent evaluation](../scripts/run_eval_harness.py). A separate local test used the bundled engine and stdio helper with 43 synthetic video clips and one silent MP3. It declined an import, approved the batch in one revision, staged 107 cuts with a 23.976 to 24 fps change, then reopened the project and confirmed the main timeline was unchanged.
- Apple accepted the app and disk image separately. Both have stapled tickets. Verify downloaded files with the release's `SHA256SUMS`.

These checks cover the packaged startup and approval path, the shared editing logic and selected exports. They do not establish identical controls, hardware acceleration, interactive playback performance or compatibility with every third-party client version. Windows and Ubuntu checks run on hosted runners. Other Linux distributions and CPU architectures are outside the tested matrix.
