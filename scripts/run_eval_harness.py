#!/usr/bin/env python3
"""Compare scripted offline and local MCP tasks and a linked edit across
the kit reference, CLI, stdio and C ABI. Set OVP_TEST_APP for the macOS
bundle. No model provider or GUI client is contacted.
"""

import ctypes
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from local_reviewer import LocalReviewer

ROOT = Path(__file__).resolve().parents[1]
KIT = ROOT / "OVP-Developer-Kit-v4"
APP = Path(os.environ["OVP_TEST_APP"]).resolve() if os.environ.get("OVP_TEST_APP") else None
BIN_DIR = APP / "Contents/MacOS" if APP else ROOT / "target/release"
OVP_BIN = BIN_DIR / "ovp"
MCP_BIN = BIN_DIR / "ovp-mcp"
FFI_LIB = (APP / "Contents/Frameworks" if APP else BIN_DIR) / "libovp_engine.dylib"
REPORT_PATH = ROOT / "reports/eval-harness-report.json"

sys.path.insert(0, str(KIT / "tools"))
sys.path.insert(0, str(KIT / "eval"))
import benchmark as kit_bench  # noqa: E402
from digest import digest as kit_digest  # noqa: E402
from reference import Project as RefProject, clone as ref_clone, read as ref_read  # noqa: E402


class McpProc:
    def __init__(self, project_dir: Path):
        self.proc = subprocess.Popen(
            [
                str(MCP_BIN),
                "--project",
                str(project_dir),
                "--ephemeral-agent", "eval-agent",
            ],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            bufsize=1,
        )
        self._id = 0
        self.call(
            "initialize",
            {
                "protocolVersion": "2026-07-28",
                "capabilities": {},
                "clientInfo": {"name": "eval-harness", "version": "1"},
            },
        )

    def call(self, method: str, params: dict | None = None) -> dict:
        self._id += 1
        req = {"jsonrpc": "2.0", "id": self._id, "method": method}
        if params is not None:
            req["params"] = params
        assert self.proc.stdin and self.proc.stdout
        self.proc.stdin.write(json.dumps(req) + "\n")
        self.proc.stdin.flush()
        line = self.proc.stdout.readline()
        if not line:
            err = self.proc.stderr.read() if self.proc.stderr else ""
            raise RuntimeError(f"ovp-mcp terminated early on {method}: {err}")
        return json.loads(line)

    def tool(self, name: str, arguments: dict) -> tuple[bool, dict]:
        resp = self.call("tools/call", {"name": name, "arguments": arguments})
        if "error" in resp:
            return True, resp["error"]
        res = resp["result"]
        is_err = bool(res.get("isError", False))
        text = res["content"][0]["text"]
        return is_err, json.loads(text)

    def close(self):
        if self.proc.poll() is None:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=3)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait()


def run_ffi_commit(proj_dir: Path, tx_json: str) -> dict:
    lib = ctypes.CDLL(str(FFI_LIB))
    lib.ovp_engine_create.restype = ctypes.c_void_p
    lib.ovp_engine_destroy.argtypes = [ctypes.c_void_p]
    lib.ovp_string_free.argtypes = [ctypes.c_void_p]
    lib.ovp_open_project_json.argtypes = [ctypes.c_void_p, ctypes.c_char_p]
    lib.ovp_open_project_json.restype = ctypes.c_void_p
    lib.ovp_commit_tx_json.argtypes = [ctypes.c_void_p, ctypes.c_char_p]
    lib.ovp_commit_tx_json.restype = ctypes.c_void_p

    def take(ptr: int) -> dict:
        raw = ctypes.cast(ptr, ctypes.c_char_p).value.decode("utf-8")
        lib.ovp_string_free(ptr)
        return json.loads(raw)

    eng = lib.ovp_engine_create()
    try:
        opened = take(lib.ovp_open_project_json(eng, str(proj_dir).encode("utf-8")))
        assert opened["ok"], f"FFI open failed: {opened}"
        committed = take(lib.ovp_commit_tx_json(eng, tx_json.encode("utf-8")))
        assert committed["ok"], f"FFI commit failed: {committed}"
        return committed["data"]
    finally:
        lib.ovp_engine_destroy(eng)


def run_edit_equivalence_gate() -> dict:
    p0_path = KIT / "fixture/project.json"
    trim_path = KIT / "fixture/trim.json"
    p0 = ref_read(p0_path)
    trim_tx = ref_read(trim_path)
    trim_raw = trim_path.read_text()

    # 1. Independent Python Kit Reference
    ref_rc = RefProject(ref_clone(p0)).submit(trim_tx, "human", dry=False)
    ref_digest = ref_rc["resultDigest"]
    ref_paths = sorted(ref_rc["paths"])

    with tempfile.TemporaryDirectory(prefix="ovp_eq_") as tmp:
        tmp_p = Path(tmp)

        def seed_dir(name: str) -> Path:
            d = tmp_p / name
            (d / "media").mkdir(parents=True)
            shutil.copy(p0_path, d / "project.json")
            shutil.copy(KIT / "fixture/media/numbered.mov", d / "media/numbered.mov")
            return d

        # 2. Rust CLI (`ovp project commit`)
        cli_dir = seed_dir("cli")
        p_cli = subprocess.run(
            [str(OVP_BIN), "project", "commit", str(cli_dir), "--transaction", str(trim_path)],
            capture_output=True,
            text=True,
            check=True,
        )
        cli_rc = json.loads(p_cli.stdout)
        cli_digest = cli_rc["resultDigest"]
        cli_paths = sorted(cli_rc["paths"])

        # 3. Rust MCP (`ovp-mcp`: stage -> review -> decide)
        mcp_dir = seed_dir("mcp")
        agent = McpProc(mcp_dir)
        human = LocalReviewer(OVP_BIN, mcp_dir)
        try:
            err, staged = agent.tool(
                "proposal_stage",
                {"proposalId": "eq_p1", "runId": "eq_r1", "transaction": trim_tx},
            )
            assert not err, f"MCP stage failed: {staged}"
            err, rv = human.tool(
                "proposal_review",
                {"projectId": p0["projectId"], "branchId": "main", "proposalId": "eq_p1"},
            )
            assert not err, f"MCP review failed: {rv}"
            err, dec = human.tool(
                "proposal_decide",
                {
                    "projectId": p0["projectId"],
                    "branchId": "main",
                    "proposalId": "eq_p1",
                    "expectedRevision": rv["expectedRevision"],
                    "reviewDigest": rv["reviewDigest"],
                    "decision": "accept",
                    "reason": "edit-equivalence gate",
                },
            )
            assert not err, f"MCP decide failed: {dec}"
            mcp_digest = dec["receipt"]["resultDigest"]
            mcp_paths = sorted(dec["receipt"]["paths"])
        finally:
            agent.close()

        # 4. Rust C ABI (`libovp_engine.dylib`, SwiftUI native engine bridge)
        ffi_dir = seed_dir("ffi")
        ffi_rc = run_ffi_commit(ffi_dir, trim_raw)
        ffi_digest = ffi_rc["resultDigest"]
        ffi_paths = sorted(ffi_rc["paths"])

    all_digests_equal = len({ref_digest, cli_digest, mcp_digest, ffi_digest}) == 1
    all_paths_equal = ref_paths == cli_paths == mcp_paths == ffi_paths
    assert all_digests_equal, (
        f"Edit-equivalence resultDigest mismatch!\n"
        f"  ref={ref_digest}\n  cli={cli_digest}\n  mcp={mcp_digest}\n  ffi={ffi_digest}"
    )
    assert all_paths_equal, (
        f"Edit-equivalence paths mismatch!\n"
        f"  ref={ref_paths}\n  cli={cli_paths}\n  mcp={mcp_paths}\n  ffi={ffi_paths}"
    )
    return {
        "passed": True,
        "resultDigest": ref_digest,
        "paths": ref_paths,
        "surfacesVerified": ["kit-python-reference", "rust-cli", "rust-mcp", "rust-c-ffi"],
    }


def run_live_mcp_eval_tasks() -> dict:
    rows = []
    with tempfile.TemporaryDirectory(prefix="ovp_live_eval_") as tmp:
        tmp_p = Path(tmp)
        for i, (task, _request, target) in enumerate(kit_bench.TASKS):
            snap = kit_bench.snapshot(task)
            d = tmp_p / task
            (d / "media").mkdir(parents=True)
            (d / "project.json").write_text(json.dumps(snap, indent=2))
            shutil.copy(KIT / "fixture/media/numbered.mov", d / "media/numbered.mov")

            agent = McpProc(d)
            human = LocalReviewer(OVP_BIN, d)
            try:
                if task == "lock":
                    bad_tx = {
                        "apiVersion": snap["schemaVersion"],
                        "projectId": snap["projectId"],
                        "branchId": "main",
                        "baseRevision": snap["revision"],
                        "transactionId": "attempt_lock",
                        "description": "Attempt edit on locked track",
                        "operations": [kit_bench.trim(60)],
                    }
                    err, resp = agent.tool(
                        "proposal_stage",
                        {"proposalId": "p_lock", "runId": "r_lock", "transaction": bad_tx},
                    )
                    code = resp.get("code") if isinstance(resp, dict) else None
                    ok = err and code == "TRACK_LOCKED"
                    rows.append({"task": task, "result": "PASS" if ok else f"FAIL({resp})", "enforcedCode": code})
                elif task == "stale":
                    stale_tx = {
                        "apiVersion": snap["schemaVersion"],
                        "projectId": snap["projectId"],
                        "branchId": "main",
                        "baseRevision": 0,
                        "transactionId": "attempt_stale",
                        "description": "Stale rev 0 rename",
                        "operations": [kit_bench.op("rename", name="Test")],
                    }
                    err, resp = human.tool("project_commit", {"transaction": stale_tx})
                    code = resp.get("code") if isinstance(resp, dict) else None
                    ok = err and code == "REVISION_CONFLICT"
                    rows.append({"task": task, "result": "PASS" if ok else f"FAIL({resp})", "enforcedCode": code})
                else:
                    script = kit_bench.SCRIPTS[i]
                    tx = {
                        "apiVersion": snap["schemaVersion"],
                        "projectId": snap["projectId"],
                        "branchId": "main",
                        "baseRevision": snap["revision"],
                        "transactionId": "attempt",
                        "description": f"Live eval {task}",
                        "operations": script,
                    }
                    err, staged = agent.tool(
                        "proposal_stage",
                        {"proposalId": "candidate", "runId": "trial", "transaction": tx},
                    )
                    assert not err, f"stage failed on {task}: {staged}"
                    err, rv = human.tool(
                        "proposal_review",
                        {"projectId": snap["projectId"], "branchId": "main", "proposalId": "candidate"},
                    )
                    assert not err, f"review failed on {task}: {rv}"
                    err, dec = human.tool(
                        "proposal_decide",
                        {
                            "projectId": snap["projectId"],
                            "branchId": "main",
                            "proposalId": "candidate",
                            "expectedRevision": rv["expectedRevision"],
                            "reviewDigest": rv["reviewDigest"],
                            "decision": "accept",
                            "reason": "live eval harness",
                        },
                    )
                    assert not err, f"decide failed on {task}: {dec}"
                    expected = ref_clone(snap)
                    expected["sequences"]["main"]["clips"]["opening"].update(target)
                    expected["revision"] += 1
                    want_digest = kit_digest(expected)
                    got_digest = dec["receipt"]["resultDigest"]
                    ok = got_digest == want_digest
                    rows.append(
                        {
                            "task": task,
                            "result": "PASS" if ok else "DIGEST_MISMATCH",
                            "resultDigest": got_digest,
                            "expectedDigest": want_digest,
                        }
                    )
            finally:
                agent.close()

    passed = sum(1 for r in rows if r["result"] == "PASS")
    return {
        "passed": passed,
        "attempted": len(rows),
        "successRate": passed / len(rows),
        "results": rows,
    }


def main() -> int:
    t0 = time.time()

    # 1. Kit eval unit tests (test_scorer.py)
    p_unit = subprocess.run(
        [sys.executable, str(KIT / "eval/test_scorer.py")],
        cwd=str(KIT / "eval"),
        capture_output=True,
        text=True,
    )
    unit_ok = p_unit.returncode == 0
    if not unit_ok:
        print(p_unit.stderr, file=sys.stderr)

    # 2. Kit offline benchmark (benchmark.py)
    p_bench = subprocess.run(
        [sys.executable, str(KIT / "eval/benchmark.py")],
        cwd=str(KIT / "eval"),
        capture_output=True,
        text=True,
    )
    bench_ok = p_bench.returncode == 0
    bench_json = json.loads(p_bench.stdout) if bench_ok else {"error": p_bench.stderr}

    # 3. Live MCP eval tasks against compiled target/release/ovp-mcp
    live_mcp = run_live_mcp_eval_tasks()
    live_ok = live_mcp["passed"] == live_mcp["attempted"]

    # 4. 4-Surface Edit-Equivalence Gate
    eq = run_edit_equivalence_gate()

    report = {
        "testedBuild": "macOS bundle" if APP else "target/release",
        "passed": bool(unit_ok and bench_ok and live_ok and eq["passed"]),
        "elapsedMs": round((time.time() - t0) * 1000),
        "kitEvalScorerUnitTests": {"passed": unit_ok},
        "kitOfflineBenchmark": bench_json,
        "liveMcpEvalTasks": live_mcp,
        "editEquivalenceGate": eq,
    }
    REPORT_PATH.parent.mkdir(parents=True, exist_ok=True)
    REPORT_PATH.write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps(report, indent=2))
    return 0 if report["passed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
