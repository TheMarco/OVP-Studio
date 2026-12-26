#!/usr/bin/env python3
"""Local Codex app-server and Claude Code control-plane checks. No model turns."""
import contextlib
import json
import os
from pathlib import Path
import queue
import shutil
import subprocess
import tempfile
import threading
import time

ROOT = Path(__file__).resolve().parents[1]


@contextlib.contextmanager
def rpc(command, path, env):
    proc = subprocess.Popen(command, cwd=path, env=env, text=True, bufsize=1,
                            stdin=subprocess.PIPE, stdout=subprocess.PIPE)
    messages = queue.Queue()

    def reader():
        for line in proc.stdout:
            if line.startswith("{"):
                messages.put(json.loads(line))
        messages.put(None)

    threading.Thread(target=reader, daemon=True).start()

    def send(request, match=None):
        proc.stdin.write(json.dumps(request) + "\n")
        proc.stdin.flush()
        if not match:
            return
        until = time.monotonic() + 50
        while True:
            msg = messages.get(timeout=max(0, until - time.monotonic()))
            if msg is None:
                raise RuntimeError("Client closed before answering " + str(request.get("method", request.get("type"))))
            if match(msg):
                if "error" in msg:
                    raise RuntimeError(str(msg["error"])[:350])
                return msg

    try:
        yield send
    finally:
        proc.stdin.close()
        try:
            proc.wait(timeout=4)
        except subprocess.TimeoutExpired:
            proc.terminate()
            try:
                proc.wait(timeout=3)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()


def check_codex(path, env, server):
    config = Path(env["CODEX_HOME"]) / "config.toml"
    config.write_text("[mcp_servers.ovp]\ncommand = " + json.dumps(server["command"]) +
                      "\nargs = " + json.dumps(server["args"]) + "\nenabled = true\n")
    with rpc(["codex", "app-server"], path, env) as send:
        def call(i, method, **params):
            return send({"id": i, "method": method, "params": params},
                        lambda m: m.get("id") == i)["result"]

        call(1, "initialize", clientInfo={"name": "ovp-test", "title": "OVP", "version": "1"},
             capabilities={"experimentalApi": True})
        send({"method": "initialized"})
        thread = call(2, "thread/start", cwd=str(path), ephemeral=True, approvalPolicy="never",
                      sandbox="read-only")["thread"]["id"]
        status = call(3, "mcpServerStatus/list", threadId=thread, serverName="ovp")
        tools = next(item["tools"] for item in status["data"] if item["name"] == "ovp")
        assert "project_inspect" in tools and "proposal_decide" not in tools, list(tools)
        result = call(4, "mcpServer/tool/call", threadId=thread, server="ovp", tool="project_inspect",
                      arguments={"projectId": "client-test", "branchId": "main"})
        assert not result.get("isError") and "client-test" in json.dumps(result), str(result)[:250]
        return {"visibleTools": len(tools), "localInspect": True, "humanApprovalHidden": True}


def check_claude(path, env, server):
    config = path / "mcp.json"
    config.write_text(json.dumps({"mcpServers": {"ovp": server}}))
    command = ["claude", "--print", "--input-format", "stream-json", "--output-format",
               "stream-json", "--verbose", "--strict-mcp-config", "--mcp-config", str(config),
               "--no-session-persistence"]
    with rpc(command, path, env) as send:
        def control(i, name):
            response = send({"type": "control_request", "request_id": str(i), "request": {"subtype": name}},
                            lambda m: m.get("type") == "control_response" and
                            m.get("response", {}).get("request_id") == str(i))["response"]
            if response["subtype"] != "success":
                raise RuntimeError(str(response.get("error"))[:250])
            return response.get("response", {})

        control(1, "initialize")
        for i in range(2, 62):
            status = control(i, "mcp_status")
            info = next((s for s in status.get("mcpServers", []) if s["name"] == "ovp"), {})
            if info.get("status") == "connected":
                tools = {t["name"] for t in info.get("tools", [])}
                assert "project_inspect" in tools and "proposal_decide" not in tools, list(tools)
                return {"connected": True, "visibleTools": len(tools), "humanApprovalHidden": True}
            if info.get("status") in ("failed", "disabled", "needs-auth"):
                raise RuntimeError("OVP " + info["status"] + " " + str(info.get("error", ""))[:200])
            time.sleep(.25)
        raise RuntimeError("Claude Code did not connect to ovp")


def main():
    app = os.getenv("OVP_TEST_APP")
    binary = (Path(app).resolve() / "Contents/MacOS" if app else ROOT / "target/release") / "ovp-mcp"
    if not binary.is_file():
        raise FileNotFoundError(binary)
    report = {"mode": "isolated-local-stdio", "modelTurns": 0}
    with tempfile.TemporaryDirectory(prefix="ovp-clients-") as temp:
        path = Path(temp)
        project = path / "cut"
        project.mkdir()
        snapshot = json.loads((ROOT / "OVP-Developer-Kit-v4/fixture/project.json").read_text())
        snapshot["projectId"] = "client-test"
        (project / "project.json").write_text(json.dumps(snapshot))
        home = path / "home"
        (home / ".codex").mkdir(parents=True)
        (home / ".claude").mkdir()
        env = {"PATH": os.environ["PATH"], "HOME": str(home), "CODEX_HOME": str(home / ".codex"),
               "CLAUDE_CONFIG_DIR": str(home / ".claude"), "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC": "1",
               "DISABLE_AUTOUPDATER": "1", "DISABLE_TELEMETRY": "1", "LANG": "en_US.UTF-8"}
        for name, checker in (("codex", check_codex), ("claude", check_claude)):
            try:
                config = {"command": str(binary), "args": ["--project", str(project), "--ephemeral-agent", name]}
                version = subprocess.check_output([shutil.which(name), "--version"], env=env, cwd=path,
                                                  text=True, timeout=15).strip()
                report[name] = {"version": version, **checker(path, env, config), "passed": True}
            except Exception as exc:
                report[name] = {"passed": False, "error": repr(exc)[:400]}
    print(json.dumps(report, indent=2))
    if not all(report[key]["passed"] for key in ("codex", "claude")):
        raise SystemExit(1)
    (ROOT / "reports/mcp-clients.json").write_text(json.dumps(report, indent=2) + "\n")


if __name__ == "__main__":
    main()
