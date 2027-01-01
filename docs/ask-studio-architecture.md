# Ask Studio architecture

**Recommendation.** Share the local language model through Neural Hub. Ship a common help library inside each app, alongside the manual, lessons and controls for that version.

A beginner asking “How do I do color grading?” needs to know **where to click, what to look for and when to stop**. Studio teaches all three offline. The model helps by picking a passage to emphasize.

```text
Current Studio preview
  Question + small context  ->  Local search  ->  One manual topic
                                                      |
                                    Optional LFM3 passage selection
                                                      |
  User chooses Show me      <-  Sourced answer + authored destinations
           |
  App checks live state     ->  Highlight the control or a prerequisite
           |
  User makes the edit       ->  App checks again
```

### What exists and what would change

| Component | Studio Preview 5 | Proposed across apps |
| --- | --- | --- |
| Content | Built into `ovp-help` | Each app ships its own manual and lessons. |
| Answers | Studio rules in Rust | Shared library with app-specific rules. |
| Local AI | Studio installs the model and starts a helper. | Hub manages one verified copy per profile and revision, plus a local worker. |
| Live guidance | SwiftUI and React check their own controls. | Each app owns its controls, prerequisites and edits. |

**Design rule.** Help reveals controls. The user moves the slider or commits the edit. Agent permissions stay separate. Guides must work even when Hub, the model or the network is unavailable.

**Scope.** [OVP Studio `2f671a9`](https://github.com/TheMarco/OVP-Studio/tree/2f671a95928eeeb98d2e20ce23b9c8df0d2feecc) is a development build after 0.9.0. Neural Hub 0.2.0 is a separate pilot. The shared inference service and SDK changes below are proposals.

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

Studio uses **extractive retrieval-augmented generation (RAG)**. The app finds and presents material written for the product. The optional model can narrow the selection. The current implementation uses lexical search and explicit rules, with no vector database or embedding service.

### Routing and retrieval

1. **Resolve a follow-up first.** With an open project and a valid bookmark, a short question such as “Where is it?” can resolve directly to the current step. A new, specific question goes back to search.
2. **Check the glossary and known intents.** Exact definition requests use the glossary. In an audio context, “What is gain?” can resolve to audio gain. Studio-specific rules also recognize common tasks, ambiguous requests and unsupported operations.
3. **Rank the remaining questions.** Normalize words, handle selected typos and score the manual with BM25-style term frequency and document length. Titles, aliases, phrases, term rarity and the strongest passage affect the score. Short continuations can favor the previous topic.
4. **Reject weak evidence.** The ranked path checks how much of the question matched. It returns at most three topics. The first supplies the answer. Up to two others appear as related reading. A miss produces an honest message and no destinations.
5. **Assemble the answer.** Filter instructions by editor. Keep ordered procedures together where required. A selector can change the excerpt or highlighted passage. Separate rules map the topic and the user’s wording to zero, one or several guides.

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
| `info` and `status` | Info returns the model manifest, license, status, lessons and glossary. Status reports availability and current work. |
| `ask` | Returns evidence, hints, optional definitions and navigation choices. Optional fields include `previousTopic`, `previousPassages` and `step`. |
| `install`, `remove`, `cancel` | Manage or stop local model work. Installation takes `licenseSha256`. These operations can change local model files. |

The request limit is 16,384 bytes. The trimmed question must be nonempty, at most 2,048 bytes and free of NUL characters. The decoder rejects unknown fields. A search miss returns `unknown`. A malformed request returns an error.

## The local language model

**Liquid AI’s LFM3-1.7B selects evidence.** The [local runtime](../crates/ovp-help/src/model.rs) is opt-in. Its choice can change a short answer or emphasize a line in a procedure. It cannot select another topic, supply instructions or specify a UI action.

### One constrained decision

1. Rust chooses the topic and eligible passages first. It can answer directly for a step follow-up, a continuation, a recovery choice or a miss. Eligible calls with `useModel` enabled can offer up to 23 passages.
2. Rust builds a fixed multiple-choice prompt from the question and those passages. A short-lived `ovp-help-model` process reads the verified model path, system instruction and prompt from a private pipe. The model sees the instruction and prompt. The path is used to open the weights.
3. The C++ helper uses llama.cpp, a 4,096-token context and a grammar restricted to one allowed letter, from A through at most W. Rust independently validates that letter against the current candidates. The reader sees the corresponding authored text.

> **Hard limit.** If the right topic never reaches the model, the model cannot rescue the answer. Improve coverage in the manual and search tests before changing the model.

### Install, run and recover

| Stage | Current Studio behavior |
| --- | --- |
| Install | Show the separate license and require explicit acceptance of its current digest. Check CPU support and helper availability. Download the pinned 1.10 GB Q4_K_M GGUF from Hugging Face over HTTPS to a partial file. |
| Verify | Check size and SHA-256 before renaming the file. Before inference, check the model again and compare the installed license and manifest to the built-in copies. |
| Run | Serialize work with a process guard and file lock. Each selection starts its own helper. The helper deadline is 75 seconds. Apple builds use Metal and the other supported builds use CPU inference. |
| Recover | On model errors, show the manual match with a notice. An explicit cancellation stops the work. Removing the model leaves search and walkthroughs intact. |

**Privacy.** Typed questions can contain private text. Inference stays local. Studio adds no media paths, project document or transcript to the prompt. Installation is a separate network operation.

**Reuse review.** [`ovp-help`](../crates/ovp-help/Cargo.toml) and the [helper](../tools/help-runtime/main.cpp) carry GPL-3.0-or-later. Track the [runtime notices and source](../licenses/ask-studio/README.md) and [model terms](../licenses/ask-studio/model.json) separately. Review each app’s distribution plan before reusing code or weights.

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

**Proposal for the suite.** Download each compatible model once. Keep retrieval in each app so its manual matches the installed controls and answers remain available when Hub is missing, old or busy.

```text
App A + its own library    <-->   Hub session A   \
                                                   One local LFM3 worker
App B + its own library    <-->   Hub session B   /
```

| Owner | Responsibilities | Boundary |
| --- | --- | --- |
| Neural Hub | Model installation, verification, terms, storage, scheduling and inference. | Receives one question and candidate text for a permitted request. Returns one choice. |
| Shared library in each app | Index construction, ranking, answer structure, bookmarks, glossary matching, lesson validation and test utilities. | Runs offline. The app supplies its vocabulary, workflows and rules for ambiguous requests. |
| Individual app | Manual, lesson content, native panels, live checks, chat state, undo behavior and accessibility. | Owns the document and all edits. Only this layer knows what is selected and visible right now. |

### What Hub already provides

The 0.2.0 pilot has an on-demand broker for the current user, enrolled app identities, a native client and a manager. The existing Studio pilot can review PNG and WAV offers. The Ask Studio preview is separate. **Neither currently routes help through Hub.**

The pilot advertises `composer`, `stream` and `events` in `session.hello`. Keep OVP excluded from `calls.prepare` and `calls.commit`. Local help needs no provider account, media transfer, payment or agent permission.

### One installation, independent choices

- **Install once.** Hub owns a verified artifact per profile and content digest. Combine matching downloads. Honor Hub’s network setting. Verify the manifest and license for each revision.
- **Enable per app.** Require acceptance of the pinned terms and a separate choice in each app. An opted-out editor sends no question to Hub. Distinguish “Turn off here” from “Remove for all apps” and name affected apps before removal.
- **Keep work separate.** Reuse verified weights. Clear question-specific state between requests. Limit work per app and release memory when idle or under pressure.

**Neural Hub sources** include `docs/HANDOFF.md`, `apps/hubd/src/main.rs`, `crates/hub-core/src/rpc.rs` and `crates/hub-client/src/lib.rs`.

## A local passage selection API

**Proposal.** Advertise `help.select.v1` during setup. The SDK checks for that feature before sending text. Bind jobs to the verified peer and session. Reject caller-supplied app IDs, profile IDs and unknown fields.

### Why the operation is asynchronous

Today the Hub client waits up to **10 seconds** for an RPC reply, while Studio gives its model helper **75 seconds**. A synchronous call can time out during cold startup and block cancellation. Show the manual result immediately, hand off inference to a worker and keep the broker responsive.

| Proposed method | Behavior |
| --- | --- |
| `help.status` | Report readiness, supported revision and limits. Do not download anything. Offer model setup through a separate user action in the manager. |
| `help.select` | Return a private job handle promptly or report busy. Release the database lock before inference. |
| `help.result` | Poll by handle. Return pending, ready, cancelled, expired or failed. Set a deadline. Only ready includes a choice. |
| `help.cancel` | Cancel by handle. Repeat cancellation safely. Discard requests and results on disconnect. |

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

**Hub** accepts a question up to 2,048 bytes and 1 to 23 candidates within the 32,768-byte helper input limit. Replace Studio’s hardcoded product name with a fixed, neutral prompt. Accept no prompt template from apps. Compare selections before and after changing the wording.

**The app** validates the zero-based choice against the original list. Discard late results if the question, document, guide or content revision changed. Never move the user to a new step on a reply.

**Fallback.** On denial, timeout, restart or invalid output, keep the manual answer. Keep prompts out of persistent history, logs, diagnostics and other apps. Never retry in the cloud.

## Adopting help in another app

**Proposed first port.** Try one real task in Audacity Studio before extracting every Studio-specific rule. It exercises selection, different meanings of “gain” and a result the user can hear. The audio guide below is illustrative.

> **“How do I make just this loud bit quieter?”** First ask the user to select the loud words and play the selection. If the intended scope is unclear, offer “Just these words” and “The whole track” separately.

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

Give each bundle an app ID, build compatibility range, language, schema version and content revision. Validate every topic, control and prerequisite against each host during the build. Keep bookmarks scoped to the active app, document and content revision. Invalidate them when that scope changes.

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
| The optional model makes help worse | Compare the same questions with and without the model. The [real-model check](../crates/ovp-help/src/model/tests.rs) is opt-in and uses an existing licensed GGUF and helper. Inspect incorrect answers and latency separately. |

### Proposed path to the suite

1. **Separate selection.** Introduce a selector interface around Studio’s current helper. Preserve the manual path. Pin the current response examples as compatibility tests.
2. **Try Hub with two apps.** Use an isolated profile. Verify one download, two independent opt-ins and no cross-app access to handles. Cancel one request while the other completes. Restart Hub mid-question and confirm both apps keep working.
3. **Ship only after a usability check.** Give new users unfamiliar tasks without telling them the feature names. Record whether they reach the right control, complete the task and recover from a mistake. Keep new questions unseen until evaluation. Compare time to first useful instruction with and without AI.
4. **Retain a way back.** Disable Hub selection independently of the content library. Keep the existing Studio installation intact during the pilot. Remove duplicate weights only with the user’s knowledge and agreement.

**Maintenance rule.** A changed control, name or workflow needs a matching help change and one realistic question. Known questions catch regressions. Unfamiliar tasks tell us how well we serve new users.
