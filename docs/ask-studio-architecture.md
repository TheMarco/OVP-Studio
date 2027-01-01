# Ask Studio architecture

**Shared help preview.** Studio answers from its own manual and lessons. Neural Hub manages the optional Liquid AI LFM3-1.7B model for the four creative editors. The first useful answer never waits for the model.

Every guide control has a troubleshooting tip in `guide/recovery.json`. A lesson step may override it when two workflows use the same control differently, as sync and ducking do. **Stuck?** and typed recovery questions use authored instructions. A prerequisite still takes priority when a selection is missing. These checks run locally even when Hub is closed.

A beginner asking “How do I do color grading?” needs to know **where to click, what to look for and when to stop**. Studio teaches all three offline.

```text
Question + small context → Local search → Answer and guide
                                                 │
                         ┌───────────────────────┴───────────────────────┐
                     Show me                                  Optional local AI
                         ↓                                              ↓
              Check the live selection                      Hub picks an excerpt
                         ↓                                              ↓
        Highlight a control or prerequisite                Mark one paragraph
                         ↓
                 User makes the edit
```

The two branches are independent. Highlighting a paragraph never changes a destination or moves a guide. Agent permissions stay separate.

| Component | Owner in this preview |
| --- | --- |
| Content and live state | Studio ships versioned instructions and checks the current controls. |
| Retrieval | The [shared library](../crates/neural-help/src/lib.rs) runs inside the editor. [Studio’s adapter](../crates/ovp-help/src/lib.rs) adds video-specific intent and navigation rules. |
| Installation and inference | Neural Hub verifies one shared copy and runs a local helper. Each editor opts in separately. |
| Permissions and actions | Authenticated Hub peers can request only the model operations assigned to their role. The user makes each edit in the app. |

The 0.10.0 shared help work is a development preview. A standalone Studio build can search and guide without the Hub SDK. Earlier builds that kept a local model in Studio have a separate installation. Hub can copy and verify it after a new license decision.

[Walkthrough](#from-a-question-to-a-control) · [Content](#the-content-pipeline) · [Search](#how-search-chooses-an-answer) · [Protocol](#the-studio-protocol) · [LLM](#the-local-language-model) · [UI](#guidance-in-the-editor) · [Hub](#what-belongs-in-neural-hub) · [Interface](#a-local-passage-selection-api) · [Second app](#adopting-help-in-another-app) · [Rollout](#verification-and-rollout)

## From a question to a control

> **“How do I do color grading?”** A good first answer must work even if the person has never heard of white balance. It should also let someone who already knows the term go straight to the right slider.

### What happens on Mac

1. **Ask.** The editor sends the question and a few facts, such as whether a project is open and whether a picture is selected. The Rust engine matches `color`, the Color grading section of the bundled manual.
2. **Answer.** The engine selects the Mac paragraphs and shared instructions. If local AI is enabled, the model can emphasize one of those passages. Independently, the engine attaches the nine steps of the `color` lesson.
3. **Show me.** The user chooses the guide. SwiftUI opens the Color workspace. Before outlining a slider, the editor checks whether there is a visible, unlocked shot under the playhead. If the user needs to position the red line, the guide points them to the timeline first.
4. **Teach.** The guide sits by the color controls and highlights `grade-temp`. It names **Temp**, shows which way to move it and explains when to skip it. **Why?** explains the effect and **Words** defines unfamiliar terms.
5. **Check again.** A new selection, an Undo or another editor’s change can invalidate the previous advice. The host evaluates current state when presenting the step. Moving through the guide never adjusts the picture.

### The same intent can lead to different help

| What the person asks | How the system responds |
| --- | --- |
| “What is white balance?” | Define the term, give an example and connect it to the relevant control. |
| “How do I change the contrast?” | Show just Contrast, keeping its place in the nine-step lesson. |
| “I did that. What’s next?” | From Contrast, continue to Lift. The Mac guide points to a slider. The portable guide explains the three channel values. |
| “How do I close the color panel?” | On Mac, show how to leave Color while preserving the grade. Resetting a grade is a different operation. |

**On Windows and Ubuntu**, the host opens Inspector. If the clip needs a `color.grade` effect, it shows the user where to add it. Selecting a help result cannot add the effect.

**Trace the example** in the [color lesson](../crates/ovp-help/guide/lessons/color.json), [destination rules](../crates/ovp-help/src/guide.rs), [Mac controls](../apps/macos/Sources/OVPStudio/Views/ColorGradingDockView.swift) and [portable Inspector](../apps/desktop/src/components/Inspector.tsx).

## The content pipeline

A help system has two sources of truth. The manual describes the product. The running app knows what is possible now. A lesson connects the two through names the app recognizes.

### Authored inputs

| Source | What it contributes |
| --- | --- |
| [Manual chapters](../website/templates/chapters.html) | Human-readable instructions. A section or subheading ID becomes the topic ID. Ordered lists preserve their order. Paragraphs may target `mac` or `portable`. |
| [Search terms](../crates/ovp-help/guide/terms.txt) | Phrases people actually type, grouped by topic. “Grading” and “color correction” lead to `color`. |
| [Glossary](../crates/ovp-help/guide/glossary.json) | Definitions, examples, aliases and optional lesson and control references. An entry can restrict which phrases trigger an inline explanation. |
| [Lesson books](../crates/ovp-help/guide/lessons) | Groups of tasks with a sample question and steps. A step can override the panel, control or editor, declare a prerequisite or supply playback-specific advice. |

### From authoring to a bundled answer

1. [The manual builder](../scripts/studio_help.py) combines the chapters and [generated glossary](../scripts/guide_content.py) into `Studio-Help.html`. The website uses the same sources. The HTML manual has its own browser search.
2. [The index builder](../scripts/help_index.py) reads that offline HTML and emits `guide/manual.json`. It checks anchors and paired editor variants. The glossary has a dedicated matcher, so definitions do not compete with task instructions.
3. Rust embeds the JSON and aliases at compile time. On first use it builds an in-memory search index. [The lesson loader](../crates/ovp-help/src/lessons.rs) filters the registered books for the editor, fills in inherited controls and panels, and attaches glossary terms.

### A step a beginner can follow

> **White balance · Temp**   /   `grade-temp`  ·  Find something white or gray. Too blue? Move Temp a little right. Too yellow? Move it left. Looks natural? Skip this step.

The required `detail` field supplies **Why?** Here it explains why a white shirt is useful and why a warm sunset may be intentional. Write the first line so the user can act without opening the explanation.

## How search chooses an answer

Studio uses **extractive retrieval-augmented generation (RAG)**. The app finds and presents material written for the product. The optional model can highlight one displayed passage. The current implementation uses lexical search and explicit rules, with no vector database or embedding service.

### Routing and retrieval

1. **Resolve a follow-up first.** With an open project and a valid bookmark, a short question such as “Where is it?” can resolve directly to the current step. A new, specific question goes back to search.
2. **Check the glossary and known intents.** Exact definition requests use the glossary. In an audio context, “What is gain?” can resolve to audio gain. Studio-specific rules also recognize common tasks, ambiguous requests and unsupported operations.
3. **Rank the remaining questions.** Normalize words, handle selected typos and score the manual with BM25-style term frequency and document length. Titles, aliases, phrases, term rarity and the strongest passage affect the score. Short continuations can favor the previous topic.
4. **Reject weak evidence.** The ranked path checks how much of the question matched. It returns at most three topics. The first supplies the answer. Up to two others appear as related reading. A miss produces an honest message and no destinations.
5. **Assemble the answer.** Filter instructions by editor. Keep ordered procedures together where required. A selector can change only the reading highlight. Separate rules map the topic and the user’s wording to zero, one or several guides.

### When guessing would be costly

| Situation | Behavior |
| --- | --- |
| “My subtitles are off.” | Offer timing and visibility as separate choices. |
| A request could mean trimming or exporting a section. | Offer distinct outcomes, including keeping the section in a new file. |
| The person wants to reverse an agent edit. | Present the recovery choices for the person to decide. Skip model selection. |
| A Mac user explicitly asks for Windows instructions. | Show the requested instructions without opening a Mac control. |

**Debug the right layer.** If the topic is wrong, check vocabulary, ranking and intent rules. If the topic is right but the excerpt is poor, inspect the passage boundaries and optional selector. If the instruction points at the wrong place, check the lesson and host adapter.

**Source files** include [search](../crates/ovp-help/src/search.rs), [clip rules](../crates/ovp-help/src/search/clips.rs), [glossary matching](../crates/ovp-help/src/glossary.rs) and [answer assembly](../crates/ovp-help/src/answer.rs).

## The Studio protocol

Both editors call [`ovp_help::request`](../crates/ovp-help/src/lib.rs) with JSON. This API takes no project handle. The Mac [C bridge](../crates/ovp-ffi/src/lib.rs) returns a JSON envelope with `ok` and `data` or `error`. The caller frees it with `ovp_string_free`. The [Tauri command](../apps/desktop/src-tauri/src/lib.rs) returns a value or error through `help_request`. Both run blocking work off the UI thread.

### A real request

```json
{
  "action": "ask",
  "question": {
    "text": "How do I change the contrast?",
    "useModel": false,
    "context": {
      "editor": "mac", "projectOpen": true, "hasMedia": true,
      "hasClips": true, "selection": "picture", "onOriginal": true
    }
  }
}
```

### Selected fields from the response

```json
{
  "mode": "guide", "source": {"id": "color"},
  "passageIds": [0, 2, 3, 4, 5],
  "destinations": [{
    "lesson": "color", "panel": "Color", "control": "color",
    "offset": 3, "start": 0,
    "steps": [{"control": "grade-contrast", "label": "Contrast"}]
  }]
}
```

The **source** is a manual topic. The **destination** is a path through the UI. Here the destination names the color guide, while `steps[start].control` names the actual slider. Passage IDs refer to the original topic. A returned `highlight` indexes the displayed `excerpts`. Neither is a lesson step number.

| Actions | Contract |
| --- | --- |
| `info` | Returns lessons and glossary entries for the requested editor. |
| `ask` | Returns evidence, hints, optional definitions and navigation choices. Optional fields include `previousTopic`, `previousPassages` and `step`. With `useModel` true, an eligible reply includes a bounded `selection` for the separate SDK. |

The request limit is 16,384 bytes. The trimmed question must be nonempty, at most 2,048 bytes and free of NUL characters. The decoder rejects unknown fields. A search miss returns `unknown`. A malformed request returns an error.

## The local language model

### One constrained decision

1. Studio assembles the complete manual answer. An unknown question, recovery decision, step reply, continuation or single passage needs no model. An eligible `selection` contains the typed question and exactly the visible excerpts in order.
2. After opt-in, the editor submits those two fields using Neural Hub’s local SDK. There is no project handle, selection metadata, previous chat or UI command in that request. Typed text can contain private information, so the user should leave it out.
3. The [selection contract](../crates/neural-help/src/selection.rs) constructs a fixed multiple-choice prompt. Hub launches its bundled llama.cpp helper with the verified model. A grammar constrains output to one valid letter. Only a checked zero-based index returns to the editor.
4. SwiftUI or React checks that the same turn is current before changing the highlight. A stop, new question or closed window discards late work. The original words, order, warnings, source and destinations survive every choice, timeout or failure.

For example, a poor model choice once hid the instruction to click the row of time numbers when a beginner asked how to move the playhead. The [regression checks](../crates/ovp-help/tests/selector.rs) now require the full instruction to survive a selection.

### Installation and removal

Open **Ask Studio → Local AI**. A compatible Hub can download the pinned model or verify a separate copy of the earlier Studio file. Both paths require a current license decision in the manager. Only a new download needs network access. The original file stays in place. Installation leaves each editor disabled until its own switch is turned on. The manager can revoke one editor or remove the shared copy after showing the affected editors.

Studio ships the [GPL offline library](../crates/neural-help/LICENSE), UI adapters and guides. Hub owns the inference executable, third-party notices, model provenance and license handling. See the [distribution notes](../licenses/README.md) and [setup guide](../OVP-Developer-Kit-v5/Studio-Help.html#local-help). The model is never bundled in Studio.

## Guidance in the editor

A guide has a bookmark and a live check. The bookmark answers **which step?** The editor answers **is it safe and useful to point there now?** The check can change without another question or model call.

### Follow-ups that keep their place

The editor keeps up to ten turns in memory. To continue it can send a topic, passage indices and a small bookmark. For a shortened lesson, the absolute step is `offset + current index` in the full lesson for this editor. The one-step Contrast answer therefore continues from index 3.

```json
{
  "action": "ask",
  "question": {
    "text": "I did that. What's next?",
    "step": {"lesson": "color", "index": 3, "state": "guiding"},
    "context": {"editor": "mac", "projectOpen": true}
  }
}
```

| State for the same question | Result |
| --- | --- |
| `reading` | The user has only seen the answer. Offer to start at Contrast. |
| `guiding` | Return the full lesson at index 4, Lift. The user can open it. |
| `blocked` | Stay at Contrast and show how to get ready. The host supplies the current prerequisite locally. |

**Ask about this** keeps the guide position and draft. **Resume guide** returns to it. **Done** clears the conversation and closes the guide. An explicit new topic can still take the user elsewhere.

### Where the guide appears

**SwiftUI** resolves a named panel, chooses a dock or open sheet and uses `.helpSpotlight` on the control. **React** looks up registered `data-help` values, places the guide at a `data-guide-host` and marks the current control. The app owns the mapping. The model cannot provide a selector or simulate a click.

**Example safeguard.** Before recommending removal of a middle piece, the host checks the current selection, locks, adjacent pieces, source continuity, speed and relevant linked audio. Undoing the second split makes the timeline the next target again. This check protects the advice. The editor still validates any edit separately.

**Trace** [follow-ups](../crates/ovp-help/src/follow_up.rs), [Mac state](../apps/macos/Sources/OVPStudio/Views/AskStudioModel.swift), [Mac guidance](../apps/macos/Sources/OVPStudio/Views/GuidedHelp.swift), [React state](../apps/desktop/src/components/AskStudio.tsx) and [React guidance](../apps/desktop/src/components/GuidedHelp.tsx).

## What belongs in Neural Hub

The broker owns the verified model, machine compatibility checks, per-editor consent, queue, cancellation and cleanup. No project-specific knowledge base goes in Hub. Each editor can ship a different version, retain its manual offline and validate controls without IPC. Keep both source trees at matching SDK revisions for the pilot.

**Source map in the Neural Hub checkout**

- `docs/Shared Help.md` describes the contract, build and tests.
- `crates/neural-help` holds local retrieval and bounded selection. `scripts/sync-help.py` and `scripts/sync-web-help.py` check Studio’s pinned sources.
- `apps/hubd/src/help.rs` and `model.rs` own the broker and runtime. `tools/help-runtime` and `licenses/help` contain the helper and source records.
- `crates/hub-client/src/help.rs`, `bindings/swift` and `bindings/web` handle editor requests, cancellation and user controls.

## A local passage selection API

The SDK requires `help.select.v1` and checks `help.status` before sending a question. The authenticated peer determines the app. A request cannot choose a different identity, model file, cloud provider or system prompt.

| Method | Behavior |
| --- | --- |
| `manager.open` with `view: help` | Open model settings. |
| `help.status`, `help.access` | Report availability, revision and limits or change this editor’s preference. |
| `help.select` | Submit one in-memory job and return a private handle promptly. |
| `help.result`, `help.cancel` | Poll or cancel it on the same session. A ready result carries one choice. |
| `help.info`, `help.install`, `help.stop`, `help.revoke`, `help.remove` | The manager controls terms, setup, revocation and removal. |

The SDK uses a dedicated connection. Jobs run serially with a deadline. A disconnect retires that session’s work. Editor UI threads stay available for reading, cancelling and new questions. No text goes to the provider queue.

### Example input to help.select and output from help.result

```json
{
  "question": "My picture looks green. What do I move?",
  "candidates": [
    "Temp adjusts blue and yellow.",
    "Tint adjusts green and pink."
  ]
}
```

```json
{"state": "ready", "choice": 1}
```

**Hub** accepts a question up to 2,048 bytes and 1 to 23 candidates within the 32,768-byte helper input limit. The fixed prompt is the same across apps. The complete input limit includes the internal model path, delimiters and prompt.

**The app** validates the zero-based choice against the original list. Discard late results if the question, document, guide or content revision changed. Never move the user to a new step on a reply.

**Fallback.** On denial, timeout, restart or invalid output, keep the manual answer. Keep prompts out of persistent history, logs, diagnostics and other apps. Never retry in the cloud.

## Adopting help in another app

An audio editor illustrates the boundary. A request to “turn just these words down” needs a selection, an explanation of gain and an audible check. It requires no knowledge of video tracks. The example below describes the contract. The editor’s own guide pack is authoritative for labels.

### What the second app supplies

| Interface | Example for the audio editor |
| --- | --- |
| Versioned content | Bundle the manual for this release, a lesson such as `quieter-selection`, a definition of gain, and phrases like “too loud” and “only this bit”. |
| Coarse context | Send facts such as `documentOpen` and `hasTimeSelection` to the local library. Keep samples, names, timestamps and transcript text inside the editor. |
| Local readiness | Check the actual selection, track state and available operation. With no selection, point to the waveform. If the selection vanishes, withdraw the next instruction. |
| Native controls | Map a symbolic control such as `selection-level` to that build’s UI. Explain how to preview, listen for a change and undo. The user decides whether to apply it. |
| Acceptance cases | Check no selection, one range, multiple tracks, the whole track, unsupported versions and a switch to another project while the model is running. |

### The smallest reusable library

Give the shared library a **content bundle**, **question**, **context flags** and optional **bookmark**. It returns a complete manual answer before calling an optional passage selector. Extract Studio-specific topic rules, such as `trim-choices`, into the Studio adapter. An audio editor should never need to implement video timeline logic.

Give each bundle an app ID, exact app version, platform, language, schema version and content revision. Validate every topic, control and prerequisite against each host during the build. Keep bookmarks scoped to the active app, document and content revision. Invalidate them when that scope changes.

**Where to draw the line.** NeuralChroma could teach white balance on an image. Neural Vektor could explain fill versus stroke. Even when the words overlap, each app searches its own content, supplies its own examples and highlights its own controls.

## Verification and rollout

A useful test starts with a person’s words and ends with a visible or audible result. Matching a topic alone cannot prove that someone found the correct control.

### Existing Studio checks

```sh
python3 scripts/studio_help.py --check
cargo test --locked -p ovp-help --tests
python3 scripts/release_docs.py
```

After editing help sources, regenerate with `python3 scripts/release_docs.py --refresh` before checking. The [release guide](../RELEASING.md) covers the offline manual, generated index, SDK and website.

| Risk | Evidence to collect |
| --- | --- |
| Search chooses the wrong task | [Retrieval tests](../crates/ovp-help/tests/retrieval.rs) require at least 92% first-choice matches and every expected topic in the first three. Keep [unanswerable questions](../crates/ovp-help/tests/unanswered.txt) separate. |
| A correct answer opens the wrong control | Run the [answer](../crates/ovp-help/tests/answers.rs) and [follow-up](../crates/ovp-help/tests/follow_up.rs) fixtures. Verify the actual highlights with [SwiftUI](../apps/macos/scripts/verify_ask_studio.swift) and [WebKit](../apps/desktop/tests/webkit.jsx). |
| The optional model makes help worse | Compare the same questions with and without the model. The opt-in `scripts/check-help-macos.sh` in Neural Hub takes `HUB_TEST_STUDIO` and `HUB_TEST_GGUF` and exercises the real Studio engine and licensed model. Inspect incorrect answers and latency separately. |

### Before distributing a build

Verify a manual answer with Hub stopped, one verified copy shared by all four editor identities, independent opt-ins and revocation, no cross-app access to handles, replacement after cancellation and a restart during a question. Preserve older installations during the trial. Give beginners unfamiliar tasks and check whether they find the control, finish the task and recover from a mistake. A valid highlight alone cannot measure usefulness.

**Maintenance rule.** A changed control, name or workflow needs a matching help change and one realistic question. Known questions catch regressions. Unfamiliar tasks tell us how well we serve new users.
