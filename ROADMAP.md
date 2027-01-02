# OVP Studio roadmap

We want OVP Studio to be the place where an editor can **review, revise and finish a video made with an agent**. Bring an agent you already use, such as Claude or Codex. Give it a brief in its own chat. In Studio, inspect its choices, change a shot by hand and ask for another pass. You keep the project, the source media and the final say.

The most important test comes after the first cut.

> Keep my new opening and the song exactly where they are. Make the second chorus move faster and show me two endings. Let me compare them before I decide.

An editor should be able to make that request without describing the timeline from scratch, exporting a reference movie or surrendering their own changes.

## Where we are in 0.10.0

Suite 0.2.5 adds approval and review for compatible provider video, images and audio. Timeline placement stays in Studio.

Studio 0.10.0 adds a reviewed handoff for PNG and WAV files. The Mac installer verifies a shared Neural Hub before installing Studio. The editor controls import and placement. Next comes shared provider sign-in, verification of the desktop installers and recovery tests on all platforms.


Studio 0.9.0 lets you and a connected agent work on one timeline. Both editors show announced tasks, protect active drags and let you review or undo agent work in History. The [source and notice index](licenses/releases/0.10.0/README.md) explains the records included on each platform.

Studio connects to external agents through a local [Model Context Protocol bridge](OVP-Developer-Kit-v5/MCP-GUIDE.md). Trusted agents can import named files from a chosen folder, create a playable alternate cut, install validated shaders and export a review movie. Autonomous access also allows direct edits to Original. Proposals can be watched on a separate timeline before approval. Manual editing and local export work without an agent or a provider account.

Agents can check which edits are available, compare rendered frames across cuts and inspect video scopes. If a reference clip changes after an agent measures audio sync or ducking, Studio asks for a fresh edit. Unrelated changes can be kept.

There are limits. You can watch an agent work in its own draft. Opening a different alternate can pause its access. Studio handles recording. Agents can export new movies only to the project’s Exports folder. Some analysis tools require optional local models. The [editor manual](https://themarco.github.io/OVP-Studio/manual/) covers the controls on each platform.

## Studio 0.10.0 for Mac

Ask Studio finds steps in the bundled manual and can point to a specific control. Try a first grade by moving the highlight from Temp to Tint, Saturation and Contrast. Manual search works offline. On Mac, Neural Hub manages one optional LFM3 installation. Each editor asks independently before using it to highlight a passage. The manual and guides work with Hub stopped. On Mac, the Media Pool now has Grid, List and Details views and can place a take on empty tracks without overwriting existing clips.

The next release checks include working through a first edit without prior editing vocabulary, trying the same help questions with and without the model and verifying linked media placement on short timelines.

## Editing and verification

The [0.8.0 editor](README.md#new-editing-tools) adds clip usage across cuts, custom Bézier easing, keyframe copy and paste, still and movie mask transitions, background playback previews and dynamic loudness leveling. The same editing commands are available through MCP.

The [export regression check](scripts/verify_render_quality.py) measures audio offset and drift and compares decoded pictures with a lossless reference. The real-film trial below will also test editorial choices, revision safety and delivery on each platform.

## Live collaboration

An editor can trim a shot while a connected agent adjusts a different part of the timeline. Try [lowering the sound during a picture edit](README.md#edit-alongside-an-agent), then undo just the agent’s mix in History. If a change affects the agent’s inputs, the agent must check its plan again. The [collaboration tests](apps/mcp/COLLABORATION_TESTS.md) cover simultaneous edits, interruptions and recovery.

## Next milestone — finish a real film together

We will pause broad feature expansion and follow a project from an empty timeline to a delivered movie. First, map each step to the tools an unfamiliar agent can discover from Studio's own instructions. Record which steps work, which need a deliberate human decision, and which require an avoidable workaround. Check both the Mac and desktop editors.

| Trial | What counts as a pass |
| --- | --- |
| Start from scratch | Connect from a fresh client, confirm the project and import the selected files with approval. No terminal commands, manual copying or screen control. |
| Build a reference cut | Use a 24 fps music-video edit with 43 source clips, a separate soundtrack and 107 cuts. Check the frame boundaries and audio positions against the edit list. Report unsupported effects before proposing substitutes. |
| Check the picture | Inspect frames around cuts, titles and effects. Catch a deliberately misplaced title or a flash on the wrong frame, then propose a correction. |
| Revise together | Change the opening by hand while a proposal is pending. The outdated proposal must stop for review. Stage a new chorus edit that leaves the opening and soundtrack untouched. |
| Compare endings | Review two alternatives, accept one and undo it. Verify that the other version and the editor's earlier work are still available. |
| Deliver and return | Save, quit, reopen and export in Studio. Check the movie's duration, selected frames, caption timing and audio sync. Repeat on macOS, Windows and Ubuntu. |

Use a small, redistributable fixture for automated checks. Keep the production footage and soundtrack private. Publish the steps, results and known limitations so other editors can reproduce the workflow with their own material.

## What the trial will guide

1. **Make tools discoverable.** Close gaps in the MCP guide, examples and tool descriptions wherever a fresh agent has to guess. Return a useful next action when permissions, media or project state change.
2. **Let agents check their work.** Make it practical to compare the proposed result with the original at the frames that matter. Include timing and sound checks where a still image cannot reveal the problem.
3. **Protect the editor's decisions.** Make the target cut, affected range and edits that must stay untouched clear. Give alternatives names people recognize. Show conflicts before applying changes.
4. **Expand creative control.** Use the existing [shader SDK](OVP-Shader-SDK/README.md), motion tools and editable layers to build reusable looks. Prioritize the effects that real projects need. Keep their parameters accessible to the editor.

## How we will decide what ships

For each failure, keep a small reproduction and a regression check. Review changes in small batches. Track wrong-target edits, lost work, drift, silent substitutions and failed exports separately from requests for new tools. Treat any reproducible loss of work or unexpected change to approved material as a release blocker.

Before calling this workflow stable, have independent editors complete it from a clean install using only the published instructions. Verify the actual packages on all three platforms, including microphone permissions, recording recovery and reopening projects. Report what was tested on hardware and what was simulated.

Provider credentials and chat stay with the external agent. Studio will focus on the editable project, clear consent and the editor's ability to finish the film by hand.
