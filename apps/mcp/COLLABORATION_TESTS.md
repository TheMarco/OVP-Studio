# Testing a shared Studio timeline

Run these checks from the repository root with the [build dependencies](../../.github/workflows/ci.yml) installed. They use disposable projects. The live desktop tests use Studio's normal local pairing flow, including the OS credential store.

## Human gestures and two agents

```sh
cargo test --locked -p ovp-mcp --lib -- collaboration_ live_review::
cargo test --locked -p ovp-store --lib -- collaboration_crash_during disconnect_on_another
cargo test --locked -p ovp-session --lib -- portable:: cached_pairing_expiry
OVP_SIM_SEED=12345 OVP_SIM_CLIPS=12 OVP_SIM_ROUNDS=2500 \
  cargo test --locked --release -p ovp-mcp --lib -- --ignored collaboration_soak --nocapture
```

The simulator holds a human trim while two agents move another clip and mix a dialogue track. Some rounds force the human to land first or last. Others race all three writers against a viewer reading the timeline. Two valid batches also compete for the same clip, and some trials submit two identical requests at once.

A separate test follows a Trusted agent on its draft. It races the agent's move with a human trim, then races another save with switching cuts. Each save must either be visible when the switch completes or be refused. Original and the other draft must remain unchanged.

A separate model updates only the fields each winner intended to change. The check compares the complete project digest after each save, verifies authors, events, pauses, retries and Undo/Redo, then reopens the journal and compares both it and the portable file to the model. On macOS it also checks rendered pixels against four distinct frames of the numbered test movie. The seed repeats the intentions. Thread scheduling can change the order of saves.

For a large project, try `OVP_SIM_CLIPS=2000 OVP_SIM_ROUNDS=180` with the same command. For CI, the short test runs without the long soak or renderer. The crash test interrupts both a rebased agent batch and the editor's selective reversal at five journal and file-write boundaries, then checks recovery and retries. After a crash just after renaming the file, it makes a new edit before saving the file again. The session tests verify that retrying a saved edit can repair a pending project file without broadcasting a duplicate or overwriting an external edit.

## Editor checks

```sh
npm --prefix apps/desktop run typecheck
npm --prefix apps/desktop test -- src/clipDrag.test.ts src/components/CollaborationBar.test.tsx src/events.test.ts
python3 scripts/verify_webkit.py --browser "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
```

The browser test exercises the React timeline and History controls with synthetic pointer events. It simulates pointer capture, a background refresh between press and drag, a rapid drop, cancellation, scrolling the captured clip offscreen and a cut switch. Use the Chromium executable for your system.

On macOS, run the native transport and production MCP relay checks with the same build.

```sh
cargo build --release --locked -p ovp-mcp -p ovp-ffi
export OVP_TEST_LIB="$PWD/target/release"
bash apps/macos/scripts/verify_ui_scale.sh --collaboration
bash apps/macos/scripts/verify_live_events.sh
```

## Optional live MCP client trial on macOS

Use a fresh client session with just this stdio server. Replace both occurrences of `/workspace/VideoStudio` with the absolute repository path. The launcher builds a temporary test editor and starts the real bundled relay. It grants that relay 15 minutes of Autonomous access to a copy of the sample, limits the tools offered to the client, and revokes the pairing on success or normal teardown. The launcher does not start a model itself.

```json
{
  "mcpServers": {
    "studio": {
      "command": "/bin/bash",
      "args": ["/workspace/VideoStudio/apps/macos/scripts/verify_live_events.sh", "--agent-trial"],
      "env": {"OVP_TEST_LIB": "/workspace/VideoStudio/target/release"}
    }
  }
}
```

For browser input, install the desktop dependencies with `npm ci --prefix apps/desktop` and add `"OVP_TEST_CHROME": "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"` to the server's `env` object. Make sure `node` is on its PATH. This starts a headless browser with a temporary profile and drives the React timeline through mouse input. The second drag receives the agent's new revision before release. The test checks browser pointer capture and compares each event and transaction with the expected one before forwarding it to the same engine. Without this variable the native script sends the human gestures directly.

Give the agent this task.

> Use Studio tools on project film, cut main and sequence main. Inspect the timeline and collaboration status. Announce your task and the opening clip with activity_update. Trim the tail of opening by exactly two frames once. Preserve the human's positions. Use edit_replan with your runId, honor wait and replan, validate, commit, recover safely if the reply is lost, verify the timeline and call edit_release. Use apiVersion 5.0.0-draft.1 and one clip.trim with edge tail, mode place and delta -2. Send runId alongside the transaction to project_commit. You may save this edit on Original in the disposable project.

The scripted editor starts a drag after the announcement, renews its gesture while the agent thinks and saves it when the agent sees the blocker. A second drag starts when the agent has a safe plan. After the agent saves, the test drops the reply, saves the second human move and restarts the relay. Recover by checking the identical transaction or retrying it unchanged. Use the server's standard error trace to verify the outcome independently of the agent's answer.

A pass requires exactly three revisions, human moves at r1 and r3, and one agent trim at r2 under the announced task. Opening must start at frame 4 and last 142 frames. Ending must start at frame 205 and last 144 frames. The trial compares the entire final project, checks that both participants released their work and prints `PASS` after revoking access.
