# First cut · Offline interaction harness

Open `First-cut.html` in a desktop browser. It runs locally without a build step, external assets, model, network calls or media engine. The transaction editor simulates agent input. The browser draws the same numbered card as the silent source fixture. The active preview follows the draft. The Project tab and Project JSON download always reflect the committed revision. Reloading resets the session.

## Walkthrough

1. The opening is 144 frames. The supplied 96-frame tail trim is already staged. The amber handle marks the proposed end. The striped area shows the difference. Scrub or step to output frame 95 to see source frame 118.
2. Apply the transaction. Revision 1 now holds 96 frames. Choose **Load extend · 120** and apply. Revision 2 holds 120 frames. Undo restores 96 frames at revision 3. Redo restores 120 at revision 4.
3. Drag the amber handle, focus it and use the arrow keys, or type a new tail in the numeric field. The editable transaction changes with the control. Edit the JSON value of `to` directly and inspect the new difference. Apply is the only action that commits an ordinary trim. The tail is an exclusive sequence boundary, so a tail of 120 includes output frames 0 through 119.
4. To see a conflict, reload and choose **Load extend · 120** before applying the first trim. Its base is revision 1 and the project is still at revision 0. **Refresh base** creates another draft with a fresh ID at the current revision. Inspect it before applying. Replaying an identical transaction after acceptance leaves the current cut intact.

## Scope

The embedded project and transactions match the draft v4 (`4.0.0-draft.1`) fixture, with per-stream `duration` inside `assets.roll.streams.picture`. Only one clip on the main branch and one `clip.trim` operation with `edge=tail`, `to`, and `mode=place` are supported in this minimal harness. The fixture allows 1–216 whole frames because 9.010 seconds of source remain at 24000/1001 fps. Requests are limited to 8,192 characters.

The harness logic is verified with Node.js (`node tests/harness.cjs`) using simulated controls. Its drawing commands for all 240 frames are rendered to an RGB buffer and match the decoded source SHA-256 in `fixture/results.json`. Desktop browser layout remains an interactive check on target machines.
