# Agent task benchmark

From the kit root, run these commands using the same Python dependencies as the project tests.

```sh
python3 -B eval/benchmark.py
python3 -B eval/test_scorer.py
```

The default run exercises six scripted replies offline. The report in mock-results.json measures the harness only. No live model was scored. The seven additional scorer tests include a wrong boundary, an unrelated rename, ignoring a lock, a direct commit and a synthetic response with usage counters.

## Real-model run

Select an explicit Chat Completions compatible endpoint and an installed model ID. One example invocation for a previously configured local server with the model ID in the MODEL_ID environment variable is below.

```sh
python3 -B eval/benchmark.py --endpoint http://127.0.0.1:1234/v1/chat/completions --model "$MODEL_ID" --task inclusive
```

Omit --task to run all six. An external endpoint requires HTTPS. Authentication is opt-in with --key-env followed by the name of the environment variable for that specific endpoint. Only supply a key to its intended service. Live mode sends the selected task, a projection of the packaged synthetic project and a single tool definition. Use an unmodified kit. No video, private project, tool execution request or result is needed. An external endpoint can incur costs. Allow at most six requests, one attempt per task, a 512-token output request and a 45-second socket timeout per operation. The runner follows no redirects and does not retry. Record server build, model revision, quantization and settings alongside the report.

## Method

Give the model a compact proposal_stage input contract plus a description of three permitted operations. It must return one plain JSON action or a precise abstention. Check the catalog entry, validate the full transaction, limit scope to two operations and dry-run on the reference. Compare the complete predicted project digest to an independently described target. Unrequested changes fail even when the requested edit is correct. The tests cover exclusive and inclusive boundaries, preserving clip identity, combining a trim and fade, and abstaining for a locked or stale edit. The synthetic approval instruction in the stale task forbids even a safe rebase.

Report the fraction correct over all attempts, including transport failures. Only server-supplied token counts enter the mean. Missing counters stay null. Check tasksReportingTotalTokens before comparing models. Prompt bytes are UTF-8 bytes of serialized messages, excluding the HTTP envelope. elapsedMs includes local validation. A nonzero exit indicates at least one failed task. No live result or cost estimate is bundled.

This is a bounded single-turn proposal benchmark. It does not measure actual MCP negotiation, durable staging, multi-turn recovery, visual or audio comprehension, editing taste, or timeline navigation. Keep adjudicated holdout tasks and repeat trials before using scores to choose a model. Recreate the mock report when the discovery catalog or fixture changes.
