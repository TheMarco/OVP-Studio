# OVP Studio

[Source 0.10.0](https://github.com/TheMarco/OVP-Studio/tree/codex/neural-hub) · [Website](https://themarco.github.io/OVP-Studio/) · [Download 0.9.0](https://github.com/TheMarco/OVP-Studio/releases/tag/v0.9.0) · [Roadmap](ROADMAP.md) · [Manual](https://themarco.github.io/OVP-Studio/manual/) · [OVP format](https://themarco.github.io/OVP-Studio/format/) · [Developer kit](https://themarco.github.io/OVP-Studio/files/OVP-Developer-Kit-v5.zip) · [Credits](#open-source-credits)

**Windows and Linux suite 0.2.7, Studio build 3** · Pair an agent with the open project to request media from connected providers through Neural Hub. Review paid requests in Hub. Verified results import automatically for Trusted and Autonomous agents. Supervised imports require review. [See the workflow](OVP-Developer-Kit-v5/MCP-GUIDE.md#agent-generation-through-neural-hub-suite-027).


OVP Studio saves Open Video Project documents as `.ovp` packages. The native Apple Silicon editor, Tauri desktop client, CLI and local MCP adapter share a Rust reducer and SQLite history. See the [format specification](OVP-Developer-Kit-v5/OVP-Architecture-v5.md) for the JSON representation and editing rules.

Try the [interactive ripple trim](https://themarco.github.io/OVP-Studio/#try) in your browser. To try it in Studio, download the [North Atlantic sample project](https://themarco.github.io/OVP-Studio/assets/north-atlantic.zip), unzip it and open `North Atlantic.ovp`.

**[What’s new in 0.10.0](#neural-hub-in-studio-0100)** · [Watch the 32-second demo](https://themarco.github.io/OVP-Studio/#collaboration) · [Motion walkthrough](https://themarco.github.io/OVP-Studio/manual/#motion) · [MCP guide for agents](OVP-Developer-Kit-v5/MCP-GUIDE.md)

OVP Studio 0.10.0 connects to [Neural Hub](https://github.com/TheMarco/NeuralCreativeSuite). Open **OVP Studio → Manage Hub Connections…** on Mac. Create a color card or a reference tone and review the file on the selected cut. Media enters the project library only after you accept it. Your V5 project stays portable.

**[Windows and Linux with Neural Hub](https://themarco.github.io/NeuralCreativeSuite/#downloads)** · Open **Apps** in Hub and start OVP Studio 0.10.0. [Setup, updates and help](NEURAL-HUB.md#windows-and-linux-with-neural-creative-suite)

[Download Studio 0.10.0 for Mac](https://github.com/TheMarco/NeuralCreativeSuite/releases/download/v0.2.5/Install-OVP-Studio-0.10.0-macOS-arm64.zip). Setup includes Neural Hub and installs it if needed. The earlier standalone downloads above install Studio 0.9.0. Keep a backup of your project and close other copies of Studio first.

[Release notes, installation and rollback](NEURAL-HUB.md)

Trim a shot while a connected agent lowers the surf. See what it’s working on, pause its edits and undo just the mix while keeping your trim. Studio checks for conflicts at save time. You can also watch an agent work on an alternate cut without giving it access to Original.

Fit music to the length of your cut, search phrases across caption breaks and exchange TTML, SCC and MCC captions. [Import a Premiere Pro project](#effects-and-interchange) on Mac or via the CLI on any platform. [Connect an agent](#pair-an-agent) to compare rendered frames across cuts and check exposure.

On Mac, Control-click a movie, recording or image and choose **Open With → OVP Studio**. Studio copies it into the current project and adds it to the timeline. On the Projects screen, choose where to create a new project first. Double-click an `.ovp` package to open it in a tab.

Studio opens on **Recent Projects**. Keep multiple projects open in tabs, try alternate edits in **Cuts**, and change resolution or frame rate in **Project Settings**. To make a vertical version of an existing edit, create an alternate cut and choose **Vertical HD**. The original cut and source footage stay unchanged.

Try the **Motion** panel with [Afterglow](https://themarco.github.io/OVP-Studio/assets/Afterglow.zip). Unzip and open the project, select **Words** and change the karaoke timing. The [four-second preview](https://themarco.github.io/OVP-Studio/assets/Afterglow-preview.mp4) is silent. For offline help choose **Help → OVP Studio Help** on Mac or **?** in the desktop toolbar on Windows and Linux.

Back up important projects before updating Studio. Update every computer sharing a project to 0.8.0 or later before adding mask transitions. Earlier builds cannot read those transitions. Since 0.6.0, sync and ducking edits can use `clip.require` to check the reference clip. Update custom transaction readers with the V5 kit. Restart your agent after replacing the app. If you moved the app or extracted the Windows ZIP to a new folder, choose **Connect Agent → Reinstall** first. Projects that use motion layers require a reader that supports `studio.motion`. Existing V5 projects need no conversion.

| System | Installation |
| --- | --- |
| macOS 14 or later, Apple silicon | Open the signed and notarized DMG and drag OVP Studio to Applications. |
| Windows x64 | Extract the entire unsigned portable ZIP to a permanent folder. Run `ovp-desktop.exe` with WebView2 installed. |
| Ubuntu 24.04 x86-64 | Use the actual downloaded file name with `sudo apt install ./ovp-studio_*.deb` in a directory containing only that package. Open OVP Studio from Applications. |

All three editions share V5 projects, agent approvals, media import, proposal review and the rendering engine. The native Mac interface uses SwiftUI and Metal. Windows and Linux use the Tauri editor with [automatic playback acceleration](#playback-acceleration) and an optional detached monitor. The [v0.1.2 verification report](reports/desktop-0.1.2.md) covers the original desktop packages and agent approvals. See the [V5 review follow-up](reports/v5-hardening.md) and [Mac acceptance report](reports/v0.1-acceptance.md) for earlier coverage.

## Create and save a project

Choose **New Project** on the start screen or press the plus button in the project bar. Select the resolution and frame rate. Give the project a name and location, such as `Film.ovp`. Studio saves edits automatically. Press Command-S on Mac or Control-S on Windows and Linux to save immediately. Open the same document to resume editing.

On Mac, choosing **Replace** in New Project starts a blank project at the selected path. Studio keeps the original alongside it as `Film (Previous).ovp`, adding a number if that backup name is taken.

## Share a project with its media

On the Original Cut, choose **File → Collect Project and Media…** on Mac or **Collect Media…** in the desktop toolbar. Choose a destination for the copy. Studio collects the cut, verified media, timing data and portable color resources. The original project stays open. Install any required fonts and effect implementations on the receiving system and register collected OCIO profiles there.

By default the copy contains the Original Cut. **Including history shares every cut, including private drafts and their media.** Choose **Restore History** on first open to keep the imported undo history. Collect a new package after editing to share an updated history snapshot.

```sh
ovp project package /path/to/project --out Film.ovp
ovp project verify-package Film.ovp
ovp-check validate --package Film.ovp
```

For a history transfer, add `--history` to the package command. On the receiving system, run `ovp project restore-package-history Film.ovp` before opening the copy. The [standalone SDK guide](OVP-Developer-Kit-v5/README.md) also covers semantic diff, three-way merge and loading a sequence by ID. A successful save reuses unchanged chunks and removes obsolete chunks after publishing the index. The journal keeps the edit history independently. A full `project.json` remains available for interchange.

## Studio 0.10.0 for Mac

The Mac suite includes these changes. Studio 0.9.0 still uses the searchable editor manual. Existing V5 projects use the same format. Back up your project before upgrading.

- **New to editing?** Choose **Open Demo** to practice, or open a project and ask “I have no idea what to do.” Choose **Show me · Make my first video**. The guide starts with importing, placing a shot on the timeline or watching the edit, depending on what’s already there. It ends with making a movie you can share.
- **Ask Studio** opens with Command-J on Mac or F1 on Windows and Ubuntu. Type a question like “How do I do color grading?” and check the source in the [offline manual](OVP-Developer-Kit-v5/Studio-Help.html#ask-studio). Choose **Guides** to browse tasks, or **Show me** in an answer to find the control in your editor. **Ask about this** keeps your place while you ask “Where is it?” or “What’s next?” Choose **Resume guide** to return. **Done** clears the chat and ends the guide.
- **Learn as you go.** Choose **Why?** for an example or open **Words** to explain a term in the current step. You can also ask “What’s a playhead?” or browse the [editing glossary](OVP-Developer-Kit-v5/Studio-Help.html#glossary). When several outcomes are possible, the guide offers choices such as keeping the sound or keeping the picture.
- **A first color grade** starts with Temp, Tint, Saturation and Contrast, then shows how to adjust shadows, middle tones and highlights and check the whole shot. If whites already look natural, skip Temp and Tint. Use **Next** and **Previous** to move the outline without changing the picture. On Mac, **Close** on the color panel or **Edit** at the top hides the controls and keeps your grade.
- **Mac Media Pool** opens in Grid and remembers your choice of Grid, List or Details. Drag a thumbnail or filename onto an empty stretch of track. Check both outlines for a take with sound. A blocked drop leaves the existing clips in place. **+** still appends. The beginning of a short timeline now lines up with the zero mark on the ruler.

The manual works offline immediately. On Mac, choose **Ask Studio → Local AI → Set up in Neural Hub** to add Liquid AI’s optional LFM3-1.7B. Review [the separate terms](OVP-Developer-Kit-v5/Studio-Help.html#help-license) first. Copy an existing Studio download or download about 1.10 GB once. The original stays in place. Return to **Local AI** and switch on **Use local AI in OVP Studio**. Each editor asks separately.

While a guide is open, choose **Stuck?** for a check you can make at that control. You can also choose **Ask about this** and type “That didn’t work” without losing your place. Try it on a demo clip before changing a project.

Studio shows the full answer first. The model can then highlight a relevant paragraph. It can pick the wrong one and uses extra memory and battery power. Turn it off in Studio or manage the shared copy in Hub. [Setup, troubleshooting and removal](OVP-Developer-Kit-v5/Studio-Help.html#local-help) and the [Ask Studio architecture](docs/ask-studio-architecture.md) explain how this works.

## AI and agent scope

Ask Studio is typed, read-only help. Opening a guide does not edit a clip or give an agent project access. The editor can add hints based on your selection and cut. The optional model receives your question and candidate manual text on your device. Hub contacts Hugging Face only when you request a model download.

Use an external agent such as Claude Code or Codex for AI-assisted editing. [Pair the agent over MCP](#pair-an-agent) to create playable edits in Studio or request a proposal for review. The agent handles model selection, provider credentials, external generation and billing. Studio can import the resulting media and preserve its provenance.

Studio excludes direct AI provider connections, in-app provider accounts and spending controls from its product requirements and release checks. This is an intentional scope difference from the V4 reference kit’s [external provider client](OVP-Developer-Kit-v4/docs/agents.md#63-external-provider-client) and [external job requirements](OVP-Developer-Kit-v4/docs/runtime.md#92-job-lifecycle). MCP permissions, human approval, media validation and local analysis remain in scope.

## Build on Apple Silicon

Use macOS 14 or newer, Xcode with the Metal toolchain, Rust 1.95 or newer (this checkout pins 1.100.0), Python 3.11 or newer, OpenColorIO 2.1 or newer, pkg-config and FFmpeg with development libraries, FFprobe and the required H.264, HEVC and ProRes encoders. The desktop client and kit checks also use Node and npm. The first build needs access to the locked dependencies. The offline help library builds with Studio. For shared local AI, build the matching Neural Hub SDK and set `NEURAL_HUB_SDK` to its `target/sdk` directory before building the editor.

```sh
brew install ffmpeg pkg-config opencolorio cmake ninja
apps/macos/scripts/package_dmg.sh
open "apps/macos/dist/OVP Studio.app"
```

Use `OVP_RUNTIME_LIBRARIES` only to select specific compatible Homebrew files when the active libraries target a newer macOS than FFmpeg. Supply absolute paths to the versioned dylib files separated by a colon. The builder checks the requested library versions and records the origins of the selected files with the app’s notices. The system Homebrew configuration stays unchanged.

The script builds the app, CLI, `ovp-check` validator, MCP adapter and engine, bundles FFmpeg and FFprobe, rewrites their library paths, signs the app locally and verifies the disk image. The output is in `apps/macos/dist/`. For the app alone, run `apps/macos/scripts/build_app.sh`. Local builds use ad hoc signing by default. For repeated Mac builds, set `OVP_PREVIEW_SIGNING_IDENTITY` to the same Apple signing identity on each build so Keychain can recognize the app across rebuilds. The separate [notarization script](apps/macos/scripts/notarize_dmg.sh) uses `APPLE_SIGNING_IDENTITY` and `NOTARY_KEYCHAIN_PROFILE` to sign the nested binaries and submit the app and disk image separately. It staples each ticket and checks Gatekeeper acceptance.

## Build the desktop packages

Build from the repository root. The [CI workflow](.github/workflows/ci.yml) lists the native development dependencies for each system. Both packages use the React client and include the CLI and MCP adapter. The optional Hub SDK uses the same `NEURAL_HUB_SDK` setting. Standalone builds include the manual and interactive guides.

- On Debian or Ubuntu, run `bash scripts/package_linux.sh` with Node, npm, Rust and the native dependencies installed. Install the resulting local x86-64 package with `sudo apt install ./apps/desktop/dist-packages/ovp-studio_0.10.0-1_amd64.deb`. The script also accepts an existing binary directory for development builds.
- On Windows x64, build the frontend with `npm ci && npm run build` in `apps/desktop`. Return to the root and run `bash scripts/package_windows.sh` in MSYS2 UCRT64 with the [Rust](https://packages.msys2.org/packages/mingw-w64-ucrt-x86_64-rust), [FFmpeg](https://packages.msys2.org/packages/mingw-w64-ucrt-x86_64-ffmpeg) and [OpenColorIO](https://packages.msys2.org/packages/mingw-w64-ucrt-x86_64-opencolorio) packages listed in CI. It stages the portable archive under `apps/desktop/dist-packages` and checks an export with the compiler tools removed from PATH. The editor requires WebView2 and linked AAF needs Python. Process workers stay disabled where no sandbox is available.

## Playback acceleration

On Windows and Linux, Studio automatically selects an available Direct3D 12 or Vulkan GPU for composition. FFmpeg can decode supported footage through D3D11VA or DXVA2 on Windows and VA-API or CUDA on Linux. The codec, FFmpeg build and installed drivers determine what is available. These choices are independent. A failed hardware decode retries the same timestamp in software. A failed GPU render retries on the CPU.

Open **View Options** in the program monitor to see the active renderer, decoder and frame time. The embedded preview fits within 1280 × 720. Full-resolution stills and exports use the project dimensions. For troubleshooting, start the editor with `OVP_COMPOSITOR=cpu` to force software composition or `OVP_VIDEO_DECODE=software` to force software video decoding.

To measure rendering on your machine, install FFmpeg with libx264 and run these commands from the repository root.

```sh
cargo build --release --locked -p ovp-plan --example playback_probe
python3 scripts/verify_playback.py
```

On Windows, use `python` in the UCRT64 shell. Add `--require-hardware` to the Python command to require both accelerated decoding and GPU composition. The probe reports 1080p and embedded preview timings, missed frame budgets and seek latency for a generated H.264 clip. It includes CPU readback and excludes audio, window presentation and UI overhead.

## Editing a rough cut

The 0.9.0 includes these tools on Mac, Windows and Ubuntu. The [editor manual](OVP-Developer-Kit-v5/Studio-Help.html) includes offline search. To follow along, unzip [North Atlantic](website/assets/north-atlantic.zip) and import the [practice SRT](OVP-Developer-Kit-v5/examples/north-atlantic.srt) in **CC** on Mac or **Captions** on Windows and Ubuntu. The second cue starts on the cut at frame 96.

Import files to **Media**, search by name, bin or tag and open a take in **Source**. Use J, K and L to skim, I and O to mark a range, then Insert or Overwrite. Choose picture only to leave a locked song alone. Press F on a timeline shot to return to the source frame. **Preview edits before applying** shows both edges for supported edits. Undo and redo work independently in each cut.

Use **Tools** for linked trims, copied attributes, scene detection, proxy batches, a beat edit, camera choices, masks, titles, voiceover, mixing and review notes. **Captions** reads and writes SRT, WebVTT, TTML, SCC and MCC. Check conversion warnings, especially for character substitutions and 29.97 drop-frame broadcast timing. **Preview passage removal** cuts the selected time from all tracks after confirmation. Correcting cue text leaves the underlying video alone.

For a multicam edit, select two to four takes in **Tools** and record a pass with keys 1–4. Preview tiles follow playback. Applying the pass writes ordinary picture clips in one undo step. **Source** also lets you find visually similar shots by color and layout. In **Tools**, try Optical flow on a slow shot or draw and track a freeform polygon or spline.

**Buses and outputs** routes sound through subgroups and the master. Audition cleaned speech and check channel peaks. In Export you can queue movies and full-length mix, track or bus WAV files together. The queue stays on this device after closing Studio. Restored jobs wait for confirmation.

In a scene review, split or mark up to 450 candidates together. A delayed microphone follows the shot containing its first sample. Insert and Overwrite preserve that link on the surviving tail. In SRT, each timing line starts a new caption even if its blank separator is missing.

**Portrait cut** makes an alternate at 1080 × 1920. Review its framing before delivery. Open an agent’s alternate to watch it work. The agent can keep editing and exporting that draft. Access to Original and other cuts pauses until you return to Original or explicitly allow access in **Cuts**. Export a checked range or queue jobs with their cut and revision. See the [offline workflow guide](OVP-Developer-Kit-v5/Studio-Help.html#creator) and [editor_compile examples](OVP-Developer-Kit-v5/MCP-GUIDE.md#editor-commands).

### New editing tools

These tools have been available on all three platforms since 0.8.0. Start with a copy of a shared project if another editor is still using an older build.

| What you want to do | Where to start |
| --- | --- |
| Find where a take appears | Choose **Source → Find clip usage**. Inspect clips, masks and transitions across accessible cuts. Select a main sequence result to jump to it. |
| Shape a move | In **Titles and animation**, choose **Custom Bézier**. Drag the handles or type the four coordinates. Hold spans keep their steps. |
| Reuse animation | Copy a single key or a range. Select the destination property and choose **Paste at playhead**. Studio converts the timing between audio samples and picture frames. |
| Reveal one shot through another | In **Transitions → Mask**, choose a still or a movie. Studio crops the mask to fill the frame. Transparent areas dissolve normally. |
| Play a demanding section | Mark In and Out and choose **Background preview → Render preview**. Studio reuses unchanged frames during playback. Pause to inspect the live render. All cuts share 1 GiB of temporary space. |
| Even out speech | Select a recorded audio clip up to ten minutes long. In **Dynamic loudness**, check the gain, then apply or remove the editable curve. It holds gain through pauses and preserves your fades and manual gain keys. |

Both editors and MCP share the editing commands. The [offline manual](OVP-Developer-Kit-v5/Studio-Help.html) covers the controls and the [MCP guide](OVP-Developer-Kit-v5/MCP-GUIDE.md#editor-commands) covers actions, permissions and timing units. Only the local editor can clear previews across the whole project.

## Editing with the Mac app

Use Command-Z and Shift-Command-Z for history. Command-click adds or removes clips from a selection. Delete removes the selection in one edit, including linked members when link selection is enabled. Option-drag suppresses snapping. Escape cancels the current drag. Command-Option-L opens the keyboard clip list. Choose **Sequence → Editing Shortcuts** to reassign single-letter commands. **Sequence → Appearance** offers dark, light and system modes.

Studio records each edit immediately in local history. The project file updates after 750 ms idle or five seconds of continuous editing. A manual save writes it immediately.

Studio supports reverse and freeze for picture, variable picture speed, mixed-rate nested sequences and custom transition curves. Reversing a clip mirrors its active speed ramp and leaves linked audio playing forward. Audio tracks can feed named buses with gain, mono folding and stereo channel mapping. Studio outputs stereo.

At 1 GiB the editor warns about growing history. At 2 GiB it pauses new commits until the owner chooses **Keep here** or **Archive a copy**. The second choice writes and verifies a separate SQLite archive beside the local journal. Both keep the complete working history. **Inspect only** leaves the decision pending.

The export picker includes H.264 Review, Share and Master SDR profiles, ProRes 422 HQ and lossless PNG in MOV. The two experimental HDR encoders remain available to the command-line test tools. When transferring a timeline, review the loss report. FCPXML carries speed maps. Dense ramps can require a point per frame, and the exporter refuses a ramp that would exceed its one-million-point budget. EDL lists the sampled source interval and requires manual retiming. OTIO stores custom transition envelopes in OVP metadata.

## Projects, cuts and settings

Start in **Recent Projects**. Choose **New Project**, **Open Project** or **Open Demo**. Each project folder gets a tab. Switch with **Control-Tab**, or choose **Projects** to return to the list. Closing a tab leaves its files in place.

Choose **Project Settings** to change the canvas size or frame rate of the active cut. New projects use the same presets. For an existing edit, **Conform & Apply** maps picture timing to the nearest new frame and preserves audio sample positions. Studio rejects conversions that would lose an edit or run out of source media.

Use **Cuts → New Alternate Cut…** to try a different version inside one project. Switch with the cut selector. **Compare Cuts** shows what changed. **Merge into Original Cut** stages a proposal for your approval in Agent Review. Open **History** for earlier revisions and restore actions.

## Open an existing workspace

The portable document is `project.json`. Import local media through Studio or with `ovp project import DIR MEDIA --copy`. Keep referenced media and timing files with the project. Studio verifies approved media against the recorded hash. External files may need to be approved again after a move.

To recover missing media, choose **Locate offline media** in the desktop toolbar or **Locate offline assets** in the Mac media pool. Select the enclosing folder. Studio checks candidates against each original SHA-256 and commits matching relinks together. An unrelated file with the original name cannot replace a missing shot. The single-clip relink command also works for interchange placeholders.

Import scans presentation timestamps even when the two reported frame rates agree. Studio applies right-angle rotations, camera mirror flags and sample aspect ratios when decoding footage. JPEG photos keep their EXIF orientation in the bin, timeline and export. Common BT.601 and non-constant-luminance BT.2020 SDR sources are converted to the working gamut. Unsupported transfer functions, ambiguous timestamps and HDR input fail explicitly. Constant-speed audio between 0.25× and 4× uses stereo waveform-similarity overlap-add, including nested mixes. Audio rate ramps are unavailable.

On Mac, generate a ProRes proxy from the media pool and select **Proxy** in the monitor. Studio keeps each camera angle and its timing, including variable frame rates. Older single-camera proxies need to be regenerated. Until then, playback uses the originals. Master exports always use original media.

Use Command-click on Mac or Control-click in the desktop timeline to select multiple clips. Move, trim or delete the group as one edit. The inspector marks different parameter values as **Mixed** and applies an edit to clips carrying that effect. The cross-platform client offers a **Detached native monitor** in monitor settings. Its embedded software preview remains available if native presentation fails.

The journal and pairing IDs live in the OS application data directory under `OVP Studio/lineages`. A copy opened in a different directory starts an independent history. On macOS the CLI lives in the app’s `Contents/MacOS` folder or in `target/release` after the build.

When a file changes outside Studio, use **File → Review Project File…**. Inspect the changes, apply to the Original Cut, create an alternate cut, restore the journal version or retry a pending save. For CLI-managed projects, inspect external changes with `ovp project external DIR`. For a decision, pass `--action import|branch|restore|retry` plus the reviewed `--digest` and `--revision`. A changed file or head requires a fresh review. A committed edit can have a pending portable save. Check that the file is current before sharing it.

## Neural Hub in Studio 0.10.0

Suite 0.2.5 adds MP4 video, images and audio from compatible connected tools. Choose the account and check the inputs before approving **Run once**. The provider may charge for this request. On Mac choose **Create in Neural Hub…** from the File menu. On Windows and Linux use **Neural Hub**. To receive a pending offer, choose **Import from Neural Hub…**. Review the destination project and cut before accepting. The editor copies the media into the project. Place it on the timeline separately.

The Mac installer requires Neural Hub and automatically registers this editor. Use **OVP Studio → Manage Hub Connections…** to open the shared provider list. The standalone installers remain available for Studio 0.9.0. Studio opens, edits and exports local projects with Hub unavailable. V5 project files, agent pairing and cut permissions stay intact.

## Pair an agent

In Studio, open your project and keep Studio open. You can start with an empty timeline.

1. Choose **Connect Agent** in the toolbar. Click **Install** beside Claude Code, Cursor, Codex or, on Mac and Windows, Claude Desktop. Do this once per app.
2. Restart your agent. Ask in its chat, “Make a 20-second reel from the best shots in this project. Put it on the timeline and export a review movie.”
3. Confirm the project and agent names. Choose **Trusted** to let the agent build a playable alternate cut. Pick a media folder and **Allow & Remember** to work unattended. Only connect agents you recognize.
4. When the reel is ready, open it from **Cuts** and press **Space** to watch. Keep editing it there or choose **Merge into Original Cut** when you want to bring it back. New movies go into the project’s **Exports** folder.

**Autonomous** lets the agent edit Original directly. You can undo edits in History. Both Trusted and Autonomous can import from your chosen folder and its subfolders, install validated shaders and export new movies. Other import locations still ask. **Supervised** prompts for imports, shaders and exports. The agent client may have its own prompts.

To request a proposal, ask explicitly for a review. Choose **Agent Review → Preview on Timeline** to watch it in a separate cut before deciding. Approving applies the proposal to Original.

Use **Connect Agent → Revoke** to end access or reconnect with different settings. Existing grants without a mode stay Supervised. A different project requires a separate grant. If you move Studio, choose **Reinstall** beside your agent and restart the agent.

### Edit alongside an agent

Type the request in the chat of a [connected agent](#pair-an-agent) such as Codex or Claude. Studio does not listen for voice commands. The [narrated demo](https://themarco.github.io/OVP-Studio/#collaboration) shows a scripted session using Studio’s local MCP bridge. To try it yourself, [follow the steps with North Atlantic](https://themarco.github.io/OVP-Studio/manual/#agent-same-cut).

With **Autonomous** access on Original, try asking your agent to “announce the task, reserve the interview audio and balance the dialogue while I trim the opening.” Agents that announce their work appear above the viewer with a name, task, status and any progress they report. Match the color under a clip or on the ruler to the agent. Shared clips and overlapping ranges can show several colors. Dragging or trimming a clip takes priority over an agent reservation. Independent V5 edits can land while you work. Studio checks dependent edits again before saving them.

**Reserved** asks other agents to leave those clips or frames alone. Starting a drag there releases the reservation immediately. If you save a change that affects an agent’s inputs, **Targets changed** tells you the agent needs to check them again. Studio rejects results planned before that change, even when an agent measured one clip to edit another. Agents can use `edit_replan` to distinguish a temporary conflict from work that needs to be redone.

An agent can show a pending move or trim with a dashed outline. **Hide previews** turns off the outlines for this workspace. The next saved edit clears the suggested positions. They never change playback or the saved cut. When an agent finishes an alternate, Studio announces it in **Cuts** and leaves your current cut and playhead in place.

**Pause** blocks the agent’s timeline commits, media imports and proposals on that cut and releases its reservation. **Cancel** also ends the task and cancels pending imports. **Resume** allows new work. These controls last for this editor session. They cannot stop an external agent process or an export already running. Choose **Disconnect** beside a task to revoke that connection across all cuts in the project. Saved work stays in place. **Connect Agent → Revoke** also works when the agent has no active task.

Imports follow your media folder and approval rules. If the agent starts or finishes a task while an import is waiting, you can still approve it. History credits the agent and the run that requested it.

**Undo** targets your last edit on this cut, including a proposal you approved. **Redo** keeps independent agent changes too. On Original, if an agent edit depends on yours, Undo stops and names the edit and its revision so you can find it in History. On alternate cuts, Undo can also reach agent edits once yours are undone. If a later agent edit depends on yours, Undo steps back through the newer edits first. On a cut with only agent edits, Undo steps through those edits.

In **History** on either cut, choose **Undo last agent edit** or pick a revision, a task, or its separate audio mix edits. Studio previews the changes and keeps independent work. Mix recovery covers track mix, audio clip effects and fades. Mixed picture and sound transactions stay together.

**Compare task** shows the timeline changes between the task checkpoint and its last save, including other edits in that interval. **Restore checkpoint** rolls back everyone's work on that cut since the checkpoint. Review the warning before confirming.

Both editors and connected agents follow the same stream of events for each cut. Agents can subscribe or poll, then recover missed gestures, conflicts and saved edits after reconnecting. After an editor restart, saved revisions remain available and Studio tells clients to refresh their live state. [Read the live MCP workflow](apps/mcp/src/studio/COLLABORATION.md) or [run the collaboration tests](apps/mcp/COLLABORATION_TESTS.md).

### How the desktop connection works

The MCP handshake includes a short editing workflow. Clients supporting resources can read `ovp://studio/guide` with `resources/read` even before project access is granted. The same [MCP guide](OVP-Developer-Kit-v5/MCP-GUIDE.md) ships with each app and the developer kit. The bridge reports the Studio release in `serverInfo.version`. Read the active schema with `schema_get` for project format details.

The [installer](apps/mcp/src/install.rs) adds an `ovp-studio` entry to the agent’s user settings. The fixed command is the app’s bundled `ovp-mcp --stdio`. Settings contain no project path, pairing ID or credential. The bridge advertises the agent tool catalog even before Studio opens. On this transport, `project_inspect` accepts an empty object to discover the current project and main branch. Explicit IDs still have to match.

Call `media_list` to find existing asset IDs, streams and the main sequence settings. Follow `nextOffset` for more results. For missing media, call `media_import` with the returned `projectId` and a `files` array of 1–128 absolute local file paths. Use the same explicit `branchId` for media, timeline and export calls. The agent must identify individual files. An approved folder permits automatic imports, without exposing a directory listing. Poll `media_import_status` with the returned `requestId` while the status is `awaitingApproval` or `importing`. On `complete`, use the returned revision and assets in input order to compile the edit. A declined or failed batch adds no assets.

On an empty V5 timeline, put `sequence.settings` before the first `clip.insert` in the same transaction to set frame rate and canvas size. For a populated timeline, validate and submit `sequence.conform` with the requested FPS, width and height. MCP simplifies timing fractions when validating, staging and committing. For example, `0/24000` becomes `0/1`. See the [V5 specification](OVP-Developer-Kit-v5/OVP-Architecture-v5.md) for the operation and its limits.

The [local bridge](apps/mcp/src/studio.rs) uses a private Unix socket on Mac and Linux or a local named pipe on Windows and checks the app and helper executable paths and user. Studio binds access to the client launcher and reported name in the open project’s local history. Shared launchers can require new approval after restarting. An app update can also change the launcher identity. The display name alone is insufficient to identify a client. The journal keeps display information and pairing IDs. Opening the access list never reads credentials. Studio stores credentials in the OS credential store and keeps the approved grant in memory while the project is open. On reconnect, it retrieves only the matching active grant. Each tool call still checks the client, project, expiry and revocation. Connections from earlier builds without display information need fresh in-app approval and remain available to revoke. Changing projects cancels unanswered requests. Keep untrusted software isolated from your account and credential vault.

### Headless workflows

The headless CLI retains an explicit project and challenge workflow. For a CLI-managed project, use `ovp mcp pair PROJECT ACTOR --ttl-minutes 60`. Run `ovp-mcp --project PROJECT --pairing-id ID --confirm-pairing` and enter the challenge within five minutes. Then start the adapter with the same project and pairing ID. Use `ovp mcp revoke PROJECT PAIRING_ID` to end access. Opening a project in either editor reserves main edits, pairing issuance and review decisions for Studio.

## Fit a music clip to the cut

Select an unlinked music clip at normal speed, before adding effects, fades or transitions. Open **Fit music to length**, enter the target duration in frames and choose **Check fit**. Review the nearest beat-aligned duration and number of joins. **Apply fit** creates ordinary timeline clips with editable equal-power crossfades. The original recording stays intact. The clip and target can each be up to ten minutes long.

## Make a music video

The **Motion** tab in Studio lets you work with editable titles, graphics, adjustments, effects, beat markers and visual review on Mac, Windows and Linux. Open [Afterglow.ovp](OVP-Developer-Kit-v5/examples/motion/Afterglow.ovp/project.json) in this build to explore seven editable layers without importing media.

1. Import your footage and soundtrack. For a [claude-music-video](https://github.com/TheMarco/claude-music-video) edit, choose **Import EDL** on an empty timeline. Select `edl.json` beside `song.json` on Mac or both files together on Windows and Linux. Studio resolves imported names. Agents can supply an explicit code-to-asset map. Check warnings for custom artwork and grades.
2. Choose **Analyze mix** and **Mark beats**. Set beats per bar and snap to beats or bars. Add an adjustment at the playhead, open **Light and film**, and right-click a numeric control to link it to kick, snare, hat, RMS, a beat pulse or one of 48 bands. Set the low and high outputs first. Reapply a link after changing the soundtrack.
3. Create a title or shape. Use the diamond to keyframe numeric controls. Choose **Time words to beats** for automatic karaoke timing. You can also enter the word intervals in local frames, for example `[[0,12],[12,24]]`. Set mode to karaoke. The bundled Latin font travels with the application. Install any custom font on every rendering machine.
4. Choose an imported matte or depth asset, or run local analysis. For screen replacement put the replacement on a higher track, select it and identify the filmed screen and four corners. Check any missing tracking samples. Run **Check next 240 frames** and click findings to review them.
5. Agents can discover the same commands through `motion_catalog`, stage a `motion_compile`, `music_video_import` or `vision_compile` transaction, and inspect `music_analyze` and `visual_qc` results. Creative direction and media sourcing stay with the external agent.

### Optional local vision setup

Run `python3 scripts/setup_vision.py` from the repository or extracted V5 SDK using Python 3.10–3.13. On Windows use `py -3.12 scripts/setup_vision.py`. The installer creates an isolated environment under `~/.ovp-studio/vision` and downloads OpenCV, NumPy, ONNX Runtime and two checksum-verified model files. Use `--tracking-only` to omit the models and runtime. Automatic masks use U²-Net human segmentation. Relative depth uses Depth Anything V2 Small. Frontal faces use OpenCV detection. Tracking uses optical flow and a fitted homography. All inference runs locally on the CPU. The editor does not upload footage. Install only where new analysis is needed. A saved edit renders without this environment. Use imported full-resolution maps for long shots and fine edges. Automatic embedded maps are sampled at 192×108 and limited to 1800 samples and 8 million hex characters per effect.

The [motion specification](OVP-Developer-Kit-v5/OVP-Architecture-v5.md) describes the bounded shader language and cross-platform renderer. Port GLSL to the Shader SDK below. Render custom Python visuals as plates. Review estimates, especially in low light, with changing tempo or when a face is obscured.

## Shader Studio

Open **Motion → Shader Studio** to browse ten built-in looks, preview one on a clip, adjust its controls and apply it. Try **Prism Echo** for a short color trail or **Beat Rings** on a new layer above music. The editor can create, inspect, install and export `.ovpshader` files. Packages are pinned by content hash. Share the package with collaborators alongside your project.

The [Shader SDK](OVP-Shader-SDK/README.md) includes a working example, [package schema](OVP-Shader-SDK/package.schema.json), [sample sources](OVP-Shader-SDK/examples) and the supported GLSL and WGSL function signatures. Start with `ovp shader new MyLook.ovpshader`. Rendering requires a Metal, Vulkan or Direct3D 12 adapter and uses an SDR RGBA8 pass. An agent can read `ovp://studio/shaders`, check a draft and submit it for local review. Installing a shader and accepting a proposed edit are separate actions.

## Effects and interchange

Studio extensions for grading, LUTs and retiming use a package hash derived from the [Studio effect descriptor](crates/ovp-domain/src/studio-effects.json). A project folder cannot install a worker. To install a trusted process effect, obtain the expected hash independently and run `ovp install-plugin DIRECTORY --expected-hash HASH`. The host checks the package and requires a working process sandbox. Version 1 uses `rgba8-srgb`. A manifest entry component ending in `_rgba16` selects version 2 with straight-alpha `rgba16le-linear-rec709` frames. Both protocols send a newline-delimited JSON header followed by packed pixels and require one complete result frame. See the [reference worker](crates/ovp-suite/src/test_worker.c). An unavailable effect is preserved with a preview warning and blocks a master that would omit it.

For persistent process effects use an entry ending in `_stream` (8-bit sRGB) or `_stream_rgba16` (16-bit linear Rec.709). The [version 3 protocol](crates/ovp-plan/src/plugins/stream.rs) exchanges a JSON line with `op`, `version` and monotonic `id` per request. Reply with the same fields, `ok` set to true and a `bytes` count of zero except on process. Handshake must declare `deterministic` as true, zero `latency` and `dependencies` of `[0,0]`. Configure supplies format, dimensions and parameters. Process carries a byte count and one packed frame immediately after the line, with the same size in reply. Drain precedes reconfiguration and close. A failed exchange retires the worker. Legacy entries keep the single-frame protocol.

```sh
target/release/ovp interchange export /path/to/project --format aaf --out cut.aaf
target/release/ovp interchange import cut.aaf --out /path/to/new-project
target/release/ovp project relink /path/to/new-project /path/to/media.mov --clip CLIP_ID --sequence main
```

Binary AAF uses linked media and a local Python 3.9+ interpreter with the included pyaaf2 wheel. `aaf-json` exports a diagnostic manifest. Other export formats include `otio`, `fcpxml` and `edl`. Import accepts `.aaf`, `.fcpxml`, `.otio` and Premiere Pro `.prproj`. Read the loss report. Premiere, OTIO and FCPXML imports leave media offline until you choose a file. Use **File → Relink Selected Clip…** on Mac or the CLI command above. The project records the requested trim separately while a placeholder is static. Relinking checks known hashes, checks the stream type and validates the resulting edit before commit. Keep the source media available at the chosen path.

On Mac, choose **File → Timeline Interchange → Import Premiere Pro Project**. On any platform, run `ovp interchange import cut.prproj --out Cut.ovp` with a new destination. Studio reads plain or gzip-compressed projects. It preserves sequence cuts, A/V links, source trims, track locks and marker labels. Rebuild transitions, grades and effects after relinking. Use rendered plates for nested or generated material and import caption files separately.

## Color and local analysis

To create a project with an OCIO view, run `ovp project init DIR --ocio-config CONFIG --working SPACE --display DISPLAY --view VIEW`. Omitting the last three options asks OCIO for the scene-linear role and default display and view. Use a working space compatible with the compositor’s linear Rec. 709 input. Match your output view to the intended master tags. The preset cannot infer an arbitrary view’s primaries or HDR encoding.

Use `ovp install-ocio DIR CONFIG` to register a matching bundle on another computer. Configuration and resolved transform hashes are checked at load and export. Registering a config from Studio leaves a built-in SDR project unchanged. Missing transforms can produce a preview warning and block export.

On Mac, open **OCIO Color, Local Analysis & Verified Plugins** and choose **Analyze Loudness**. Studio measures the main sequence locally with the streaming 48 kHz mixer. **Show report** reveals the result in Finder. Studio keeps the analysis history and reports beside the journal in application data. An unchanged snapshot reuses its existing report. Mac speech recognition requires on-device support. SRT and VTT import remain available offline.

## Verify a build

For every patch and release, follow the [release checklist](RELEASING.md). Update the README, website, help and developer guides before packaging. Run `python3 scripts/release_docs.py` to check them together.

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
python3 scripts/verify_render_quality.py
python3 scripts/verify_large_edit.py
python3 scripts/verify_long_audio.py
```

The [export check](scripts/verify_render_quality.py) uses FFmpeg and ffprobe to measure timing between flashes and audio pulses. It compares decoded frames against a lossless reference with SSIM and PSNR and checks that deliberate offsets, drift and picture damage are detected. These checks run on synthetic test footage in CI.

The one-hour check writes a temporary 1.38 GB stereo WAV. Use `--seconds 61` for a smaller window-boundary check. With Codex and Claude Code installed, `python3 scripts/verify_mcp_clients.py` checks local tool discovery without a model turn. The Swift timeline index benchmark command is in CI. In a logged-in Mac session, `bash apps/macos/scripts/verify_ui_scale.sh` builds the production SwiftUI timeline and transcript panel against the packaged engine. It sends local ruler events to an offscreen test window, checks the resulting playhead and rendered pixels, decodes native receipts and history, and compares the updated view model with the engine snapshot and an alternate branch.

Without `OVP_TEST_APP`, the harnesses use `target/release`. The [CI workflow](.github/workflows/ci.yml) lists Rust, GPU, storage and frontend checks. For the React client, run `npm ci`, `npm test` and `npm run build` in `apps/desktop`. The native Tauri host also needs the platform development libraries.

## Open-source credits

Open **About OVP Studio → Credits** in either editor. The [0.10.0 source index](licenses/releases/0.10.0/README.md) links the matching source, packaging instructions and supplemental notices for the published downloads.

### Libraries and test material

The Mac suite uses Neural Hub’s optional llama.cpp and ggml runtime. Liquid AI supplies the separate LFM3-1.7B download. [Help credits and terms](THIRD_PARTY_NOTICES.md#ask-studio-development-builds) cover both.

Thank you to the ArtCraft Team and the contributors to [FilmCraft](https://github.com/storytold/filmcraft) and [craft-libs](https://github.com/storytold/craft-libs) for sharing their work.

- **FilmCraft** — Studio uses `filmcraft-audio-dsp` to find beat-aligned edits for **Fit music to length** and to match waveforms when syncing longer recordings. We also adapted one of FilmCraft’s Premiere Pro test files for our import tests.
- **craft-libs** — Studio uses `craft-prproj` to read Premiere Pro projects and `craft-captions` to import and export TTML, SCC and MCC captions. The Premiere reader includes a port of [willluecke’s LLM Video Editor parser](https://github.com/willluecke/llm-video-editor).

See the [third-party notices](THIRD_PARTY_NOTICES.md#filmcraft-and-craft-libraries) for the exact source revisions, copyright credits and MIT license.

### Workflow inspiration

[OpenCut Classic](https://github.com/OpenCut-app/opencut-classic) inspired the interactive easing graph and keyframe clipboard. [Kdenlive](https://github.com/KDE/kdenlive) inspired clip usage across sequences and background timeline previews. [OpenShot](https://github.com/OpenShot/openshot-qt) inspired the image and video mask transitions. [MLT](https://github.com/mltframework/mlt) inspired dynamic loudness leveling and our [export sync and picture checks](scripts/verify_render_quality.py). We implemented these workflows independently with Studio’s existing engine and FFmpeg.

## License

OVP Studio is distributed under [GPL-3.0-or-later](LICENSE). The four Rust crates in the [V5 developer kit](OVP-Developer-Kit-v5/README.md) declare [Apache-2.0](LICENSE-APACHE) — `ovp-sdk`, `ovp-time`, `ovp-format` and `ovp-domain`. The [Shader SDK’s guide, schema and examples](OVP-Shader-SDK/README.md#license) use GPL-3.0-or-later. See the [third-party notices](THIRD_PARTY_NOTICES.md), [workspace inventory](SPDX-INVENTORY.json) and the license information supplied with the V4 kit. The Mac bundle contains a separate inventory with checksums of its packaged helpers and libraries.
