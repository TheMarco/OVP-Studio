#!/usr/bin/env python3
"""
OVP v0.1 End-to-End Acceptance Suite (SHIP-001)
Exercises a one-minute sequence using target/release or the OVP_TEST_APP bundle.
  1. Project init + real CFR video & 48 kHz PCM WAV import (SHA-256 + ffprobe)
  2. Multi-track linked edit (exact B(f) audio sample math)
  3. Live stdio JSON-RPC MCP server with least-privilege grant filtering
  4. Assistant edit_compile (`trim.linked`) + proposal_stage
  5. Hard kill + restart of the selected stdio server proving SQLite WAL proposal survival
  6. Local reviewer accepts the proposal
  7. Assistant stages linear exposure grade (`r2`), human makes competing edit,
     stale reviewDigest rejected with STALE_REVIEW, refreshed rebase accepted
  8. Real Metal GPU `preview_get_frame` + BS.1770-4 `audio_summary` over MCP
  9. Local selective revert of r2 removes grade while preserving later human edit
 10. Live grant revocation blocks assistant immediately (PERMISSION_DENIED)
 11. Checked atomic exports (SDR, ProRes, PQ and HLG) with video + 48 kHz audio,
     independently verified via `ffprobe`
 12. Final portable `project.json` validated against V5 `project.schema.json`
"""

import copy
import json
from fractions import Fraction
import os
import select
import shutil
import subprocess
import sys
import tempfile
from contextlib import ExitStack
import time
from pathlib import Path
from local_reviewer import LocalReviewer

ROOT = Path(__file__).resolve().parents[1]
APP = Path(os.environ["OVP_TEST_APP"]).resolve() if os.environ.get("OVP_TEST_APP") else None
BIN_DIR = APP / "Contents/MacOS" if APP else ROOT / "target/release"
OVP_BIN = BIN_DIR / "ovp"
MCP_BIN = BIN_DIR / "ovp-mcp"
# Exercise either published stdio entry point with the same OS-backed pairing flow.
TRANSPORT = os.environ.get("OVP_TEST_MCP_TRANSPORT", "ovp-mcp")
if TRANSPORT not in ("cli", "ovp-mcp"):
    raise ValueError("OVP_TEST_MCP_TRANSPORT must be cli or ovp-mcp")
FIXTURE_MOV = ROOT / "OVP-Developer-Kit-v4/fixture/media/numbered.mov"
PROJECT_SCHEMA = ROOT / "OVP-Developer-Kit-v5/schemas/project.schema.json"


def run_cli(*args):
    cmd = [str(OVP_BIN), *map(str, args)]
    p = subprocess.run(cmd, capture_output=True, text=True)
    if p.returncode != 0:
        raise RuntimeError(f"CLI failed ({p.returncode}): {' '.join(cmd)}\nSTDOUT: {p.stdout}\nSTDERR: {p.stderr}")
    return json.loads(p.stdout)


class McpClient:
    def __init__(self, project_dir: Path, pairing_id: str):
        command = [str(OVP_BIN), "mcp", "serve"] if TRANSPORT == "cli" else [str(MCP_BIN)]
        self.proc = subprocess.Popen(
            [*command, "--project", str(project_dir)],
            env={**os.environ, "OVP_PAIRING_ID": pairing_id},
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            bufsize=1,
        )
        self._id = 0

    def call(self, method: str, params: dict | None = None) -> dict:
        self._id += 1
        req = {"jsonrpc": "2.0", "id": self._id, "method": method}
        if params is not None:
            req["params"] = params
        assert self.proc.stdin and self.proc.stdout
        self.proc.stdin.write(json.dumps(req) + "\n")
        self.proc.stdin.flush()
        if sys.platform == "darwin" and not select.select([self.proc.stdout], [], [], 90)[0]:
            self.kill()
            raise TimeoutError(f"MCP timed out on {method}. Check for a macOS Keychain access dialog.")
        line = self.proc.stdout.readline()
        if not line:
            err = self.proc.stderr.read() if self.proc.stderr else ""
            raise RuntimeError(f"MCP server closed unexpectedly on {method}: {err}")
        return json.loads(line)

    def tool(self, name: str, arguments: dict) -> tuple[bool, dict]:
        resp = self.call("tools/call", {"name": name, "arguments": arguments})
        if "error" in resp:
            return True, resp["error"]
        res = resp["result"]
        is_err = bool(res.get("isError", False))
        text = res["content"][0]["text"]
        return is_err, json.loads(text)

    def kill(self):
        if self.proc.poll() is None:
            self.proc.kill()
            self.proc.wait()


def main():
    t_start = time.time()
    report = {"testedBuild": "macOS bundle" if APP else "target/release", "stdioAdapter": "ovp mcp serve" if TRANSPORT == "cli" else "ovp-mcp",
              "steps": [], "passed": False}

    with tempfile.TemporaryDirectory(prefix="ovp_v01_accept_") as tmp, ExitStack() as cleanup:
        tmp_path = Path(tmp)
        proj_dir = tmp_path / "studio_proj"

        # 1. Init project
        init_out = run_cli("project", "init", proj_dir, "--fps", "24000/1001", "--size", "192x108", "--name", "V0.1 Acceptance Cut", "--id", "film")
        assert init_out["status"] == "initialized"
        report["steps"].append({"step": "project_init", "ok": True, "schemaVersion": init_out["schemaVersion"]})

        # Synthesize real 10s 48 kHz stereo PCM WAV with 1.5s silence in the middle for BS.1770 verification
        wav_src = tmp_path / "voice_48k.wav"
        subprocess.run(
            [
                (BIN_DIR / "ffmpeg" if APP else "ffmpeg"), "-y", "-v", "error",
                "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000:duration=4",
                "-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo:d=1.5",
                "-f", "lavfi", "-i", "sine=frequency=523.25:sample_rate=48000:duration=4.5",
                "-filter_complex", "[0:a]aformat=channel_layouts=stereo,volume=-12dB[a0];[1:a]aformat=channel_layouts=stereo[a1];[2:a]aformat=channel_layouts=stereo,volume=-12dB[a2];[a0][a1][a2]concat=n=3:v=0:a=1[out]",
                "-map", "[out]", "-c:a", "pcm_f32le", "-ar", "48000", str(wav_src),
            ],
            check=True,
        )

        # 2. Import real CFR video + real 48 kHz WAV audio
        imp_v = run_cli("project", "import", proj_dir, FIXTURE_MOV, "--asset-id", "a_video", "--copy")
        imp_a = run_cli("project", "import", proj_dir, wav_src, "--asset-id", "a_audio", "--copy")
        assert imp_v["receipt"]["revision"] == 1
        assert imp_a["receipt"]["revision"] == 2
        report["steps"].append({"step": "media_import_video_and_48k_audio", "ok": True, "revisions": [1, 2]})

        # 3. Place linked V1 and A1 shots. Audio offsets are in samples.
        place_tx = {
            "apiVersion": init_out["schemaVersion"],
            "projectId": "film",
            "branchId": "main",
            "baseRevision": 2,
            "transactionId": "tx_place_initial",
            "description": "Place linked video and 48 kHz audio clips",
            "operations": [
                {
                    "op": "clip.insert", "sequenceId": "main", "clipId": "c1", "mode": "place",
                    "clip": {
                        "name": "Shot 1", "trackId": "v1",
                        "source": {"kind": "asset", "assetId": "a_video", "streamId": "picture"},
                        "start": 0, "length": 144, "sourceIn": {"n": 1001, "d": 1000},
                        "speed": {"n": 1, "d": 1}, "enabled": True,
                        "effects": {}, "effectOrder": [], "linkGroup": "lg1"
                    }
                },
                {
                    "op": "clip.insert", "sequenceId": "main", "clipId": "c2", "mode": "place",
                    "clip": {
                        "name": "Shot 2", "trackId": "v1",
                        "source": {"kind": "asset", "assetId": "a_video", "streamId": "picture"},
                        "start": 144, "length": 96, "sourceIn": {"n": 1001, "d": 200},
                        "speed": {"n": 1, "d": 1}, "enabled": True,
                        "effects": {}, "effectOrder": [], "linkGroup": "lg2"
                    }
                },
                {
                    "op": "clip.insert", "sequenceId": "main", "clipId": "a_c1", "mode": "place",
                    "clip": {
                        "name": "Voice 1", "trackId": "a1",
                        "source": {"kind": "asset", "assetId": "a_audio", "streamId": "sound"},
                        "start": 0, "length": 288288, "sourceIn": {"n": 0, "d": 1},
                        "speed": {"n": 1, "d": 1}, "enabled": True,
                        "effects": {}, "effectOrder": [], "linkGroup": "lg1",
                        "fades": {"head": 240, "tail": 240}
                    }
                },
                {
                    "op": "clip.insert", "sequenceId": "main", "clipId": "a_c2", "mode": "place",
                    "clip": {
                        "name": "Voice 2", "trackId": "a1",
                        "source": {"kind": "asset", "assetId": "a_audio", "streamId": "sound"},
                        "start": 288288, "length": 192192, "sourceIn": {"n": 5, "d": 1},
                        "speed": {"n": 1, "d": 1}, "enabled": True,
                        "effects": {}, "effectOrder": [], "linkGroup": "lg2",
                        "fades": {"head": 240, "tail": 240}
                    }
                }
            ]
        }
        # Use the whole-minute frame boundary at 24000/1001. Keep the two
        # shots under review at the end so a ripple trim also checks the cut.
        samples_per_frame = 2002
        expected_frames = round(Fraction(60 * 24000, 1001))
        prelude = expected_frames - (144 + 96 - 12 + 6)
        shots = place_tx["operations"]
        inserts = []
        for i, start in enumerate(range(0, prelude, 201)):
            count = min(201, prelude - start)
            for template, unit in [(shots[0], 1), (shots[2], samples_per_frame)]:
                op = copy.deepcopy(template)
                op["clipId"] += f"_intro_{i}"
                op["clip"].update(start=start * unit, length=count * unit,
                                  sourceIn={"n": 0, "d": 1}, linkGroup=f"intro_{i}")
                inserts.append(op)
        for op in shots:
            clip = op["clip"]
            clip["start"] += prelude * (samples_per_frame if clip["trackId"] == "a1" else 1)
        place_tx["operations"] = inserts + shots
        place_file = tmp_path / "place.json"
        place_file.write_text(json.dumps(place_tx))
        place_rc = run_cli("project", "commit", proj_dir, "--transaction", place_file)
        assert place_rc["revision"] == 3
        report["steps"].append({"step": "place_linked_video_audio", "ok": True, "revision": 3})

        # Pair with the OS keyring. Only the agent uses stdio.
        grant = run_cli("mcp", "pair", proj_dir, "assistant", "--ttl-minutes", "30")
        assert "token" not in grant
        pairing_id = grant["pairingId"]
        def revoke_pairing():
            return subprocess.run([OVP_BIN, "mcp", "revoke", proj_dir, pairing_id], text=True, capture_output=True)
        cleanup.callback(revoke_pairing)
        confirm_cmd = [MCP_BIN, "--project", proj_dir, "--pairing-id", pairing_id, "--confirm-pairing"]
        subprocess.run(confirm_cmd, input=grant["challenge"], capture_output=True, text=True, check=True)
        replay = subprocess.run(confirm_cmd, input=grant["challenge"], capture_output=True, text=True)
        assert replay.returncode != 0
        ast = McpClient(proj_dir, pairing_id)
        cleanup.callback(ast.kill)
        init_mcp = ast.call("initialize", {"protocolVersion": "2026-07-28", "capabilities": {}, "clientInfo": {"name": "accept-test", "version": "1"}})
        assert init_mcp["result"]["protocolVersion"] == "2026-07-28"
        tools_resp = ast.call("tools/list")
        ast_tools = {t["name"] for t in tools_resp["result"]["tools"]}
        assert "proposal_stage" in ast_tools
        assert "edit_compile" in ast_tools
        assert "proposal_decide" not in ast_tools, "Assistant must NOT see proposal_decide!"
        assert "run_revert" not in ast_tools, "Assistant must NOT see run_revert!"

        is_err, compiled = ast.tool("edit_compile", {
            "projectId": "film",
            "branchId": "main",
            "baseRevision": 3,
            "transactionId": "tx_trim_linked_1",
            "intent": {
                "kind": "trim.linked",
                "sequenceId": "main",
                "clipId": "c1",
                "edge": "tail",
                "deltaFrames": -12,
                "mode": "ripple"
            }
        })
        assert not is_err, f"edit_compile failed: {compiled}"
        is_err, staged = ast.tool("proposal_stage", {
            "proposalId": "p1",
            "runId": "r1",
            "transaction": compiled["transaction"]
        })
        assert not is_err, f"proposal_stage failed: {staged}"
        assert staged["status"] == "pending"

        # 6. Hard kill & restart MCP server — verify proposal p1 survives in SQLite WAL!
        ast.kill()
        hum = LocalReviewer(OVP_BIN, proj_dir)
        is_err, got_p1 = hum.tool("proposal_get", {"projectId": "film", "proposalId": "p1", "branchId": "main"})
        assert not is_err and got_p1["status"] == "pending"
        is_err, rev_p1 = hum.tool("proposal_review", {"projectId": "film", "branchId": "main", "proposalId": "p1"})
        assert not is_err and rev_p1["expectedRevision"] == 3
        is_err, acc_p1 = hum.tool("proposal_decide", {
            "projectId": "film",
            "branchId": "main",
            "proposalId": "p1",
            "expectedRevision": rev_p1["expectedRevision"],
            "reviewDigest": rev_p1["reviewDigest"],
            "decision": "accept",
            "reason": "Tight linked trim approved"
        })
        assert not is_err and acc_p1["status"] == "accepted" and acc_p1["receipt"]["revision"] == 4
        report["steps"].append({"step": "mcp_stage_restart_and_linked_trim_approve", "ok": True, "revision": 4})

        # 7. Assistant stages +0.75 EV grade (p2 / r2); human reviews at rev 4; human commits manual edit at rev 5;
        #    stale reviewDigest MUST fail with STALE_REVIEW; refreshed review succeeds as rebase!
        ast2 = McpClient(proj_dir, pairing_id)
        cleanup.callback(ast2.kill)
        ast2.call("initialize", {"protocolVersion": "2026-07-28", "capabilities": {}, "clientInfo": {"name": "ast2", "version": "1"}})
        grade_tx = {
            "apiVersion": init_out["schemaVersion"],
            "projectId": "film",
            "branchId": "main",
            "baseRevision": 4,
            "transactionId": "tx_grade_c2",
            "description": "Grade Shot 2 +0.75 EV",
            "operations": [
                {
                    "op": "effect.put", "sequenceId": "main", "clipId": "c2", "effectId": "fx_ev",
                    "effect": {"type": "color.exposure", "version": "1.0.0", "enabled": True, "params": {"stops": 0.75}},
                    "index": 0
                }
            ]
        }
        is_err, staged2 = ast2.tool("proposal_stage", {"proposalId": "p2", "runId": "r2", "transaction": grade_tx})
        assert not is_err, f"proposal_stage p2 failed: {staged2}"

        is_err, stale_rv = hum.tool("proposal_review", {"projectId": "film", "branchId": "main", "proposalId": "p2"})
        assert not is_err and stale_rv["expectedRevision"] == 4

        # Human manually extends c2 (trailing shot) by +6 frames via CLI (advances rev 4 -> 5, disjoint from c1)
        human_tx = {
            "apiVersion": init_out["schemaVersion"],
            "projectId": "film",
            "branchId": "main",
            "baseRevision": 4,
            "transactionId": "tx_human_extend_c2",
            "description": "Human extends Shot 2 tail +6f",
            "operations": [
                {"op": "clip.trim", "sequenceId": "main", "clipId": "c2", "edge": "tail", "delta": 6, "mode": "ripple"}
            ]
        }
        htx_file = tmp_path / "human_ext.json"
        htx_file.write_text(json.dumps(human_tx))
        hrc = run_cli("project", "commit", proj_dir, "--transaction", htx_file)
        assert hrc["revision"] == 5

        # Attempt accept with STALE reviewDigest -> MUST reject with STALE_REVIEW
        is_err, stale_err = hum.tool("proposal_decide", {
            "projectId": "film",
            "branchId": "main",
            "proposalId": "p2",
            "expectedRevision": stale_rv["expectedRevision"],
            "reviewDigest": stale_rv["reviewDigest"],
            "decision": "accept",
            "reason": "Should fail stale"
        })
        assert is_err and stale_err["code"] == "STALE_REVIEW", f"Expected STALE_REVIEW, got {stale_err}"

        # Refresh review at rev 5 -> clean rebase -> accept at rev 6!
        is_err, fresh_rv = hum.tool("proposal_review", {"projectId": "film", "branchId": "main", "proposalId": "p2"})
        assert not is_err and fresh_rv["expectedRevision"] == 5
        is_err, acc_p2 = hum.tool("proposal_decide", {
            "projectId": "film",
            "branchId": "main",
            "proposalId": "p2",
            "expectedRevision": fresh_rv["expectedRevision"],
            "reviewDigest": fresh_rv["reviewDigest"],
            "decision": "accept",
            "reason": "Rebased grade approved"
        })
        assert not is_err and acc_p2["receipt"]["revision"] == 6 and acc_p2["receipt"].get("rebasedFrom") == 4, f"acc_p2 unexpected: {acc_p2}"
        report["steps"].append({"step": "stale_review_rejected_and_rebase_accepted", "ok": True, "revision": 6})

        # 8. Real Metal GPU preview_get_frame + BS.1770-4 audio_summary over MCP
        is_err, prev_frame = ast2.tool("preview_get_frame", {
            "projectId": "film", "branchId": "main", "sequenceId": "main", "revision": 6, "frame": prelude + 160, "maxWidth": 320
        })
        assert not is_err, f"preview_get_frame failed: {prev_frame}"
        preview_png_path = proj_dir / prev_frame["uri"]
        assert preview_png_path.exists() and preview_png_path.stat().st_size > 1000
        is_err, aud_sum = ast2.tool("audio_summary", {
            "projectId": "film", "branchId": "main", "sequenceId": "main", "revision": 6, "startFrame": 0, "endFrame": 220
        })
        assert not is_err, f"audio_summary failed: {aud_sum}"
        aud_data = aud_sum["data"]
        assert aud_data["integratedLufs"] is not None and len(aud_data["silence"]) >= 1
        report["steps"].append({
            "step": "mcp_metal_preview_and_bs1770",
            "ok": True,
            "previewPngBytes": preview_png_path.stat().st_size,
            "integratedLufs": round(aud_data["integratedLufs"], 2),
            "silenceSpans": len(aud_data["silence"]),
        })

        # 9. Revert only the grade on c2 and preserve the later manual trim.
        is_err, rev_rc = hum.tool("apply-revert", {
            "projectId": "film", "branchId": "main", "runId": "r2", "expectedRevision": 6, "transactionId": "undo_r2"
        })
        assert not is_err and rev_rc["revision"] == 7
        proj_final = json.loads((proj_dir / "project.json").read_text())
        assert proj_final["revision"] == 7
        assert proj_final["sequences"]["main"]["clips"]["c2"]["length"] == 102, "Human +6f extend (96+6=102) must survive!"
        assert proj_final["sequences"]["main"]["clips"]["c2"]["effects"] == {}, "Grade run r2 must be cleanly reverted!"
        report["steps"].append({"step": "selective_run_revert_preserves_human_edit", "ok": True, "c2Length": 102, "revision": 7})

        # 10. Live grant revocation blocks assistant immediately!
        revoked = subprocess.run([OVP_BIN, "mcp", "revoke", proj_dir, pairing_id],
                                 text=True, capture_output=True, check=True)
        assert json.loads(revoked.stdout)["revoked"]
        is_err, revoked_resp = ast2.tool("project_inspect", {"projectId": "film", "branchId": "main"})
        assert is_err and revoked_resp["code"] == "PERMISSION_DENIED", f"Expected PERMISSION_DENIED after revoke, got {revoked_resp}"
        ast2.kill()
        report["steps"].append({"step": "live_grant_revocation", "ok": True})

        # Check decoded output independently of the engine's own publication checks.
        export_checks = {}
        for label, preset, pixel_format, transfer in [
            ("masterSdr", "master-sdr", "yuv420p", "bt709"),
            ("proresMezzanine", "prores-mezzanine", "yuv422p10le", "bt709"),
            ("masterHdrPq10", "master-hdr-pq10", "yuv420p10le", "smpte2084"),
            ("masterHdrHlg10", "master-hdr-hlg10", "yuv420p10le", "arib-std-b67"),
        ]:
            path = tmp_path / (label + ".mov")
            rep = run_cli("render", "export", proj_dir, "--preset", preset, "--out", path)
            probe = json.loads(subprocess.check_output([
                (BIN_DIR / "ffprobe" if APP else "ffprobe"), "-v", "error", "-show_streams", "-show_format", "-count_frames", "-of", "json", str(path)
            ], text=True))
            vstreams = [s for s in probe["streams"] if s["codec_type"] == "video"]
            astreams = [s for s in probe["streams"] if s["codec_type"] == "audio"]
            assert len(vstreams) == 1 and len(astreams) == 1
            decoded_frames = int(vstreams[0]["nb_read_frames"])
            assert decoded_frames == rep["frames"] == expected_frames, (label, decoded_frames, rep["frames"], expected_frames)
            assert int(astreams[0]["sample_rate"]) == 48000
            audio_samples = Fraction(astreams[0]["time_base"]) * int(astreams[0]["duration_ts"]) * 48000
            expected_samples = expected_frames * samples_per_frame
            assert audio_samples == expected_samples, (label, audio_samples, expected_samples)
            assert vstreams[0]["pix_fmt"] == pixel_format, (label, vstreams[0]["pix_fmt"])
            assert vstreams[0]["color_transfer"] == transfer, (label, vstreams[0].get("color_transfer"))
            hdr = transfer != "bt709"
            assert vstreams[0]["color_primaries"] == ("bt2020" if hdr else "bt709")
            assert vstreams[0]["color_space"] == ("bt2020nc" if hdr else "bt709")
            export_checks[label] = {
                "pixelFormat": pixel_format,
                "transfer": transfer,
                "primaries": vstreams[0]["color_primaries"],
                "matrix": vstreams[0]["color_space"],
                "audioDurationSamples": int(audio_samples),
                "expectedSamples": expected_samples,
                "codecVideo": vstreams[0]["codec_name"],
                "codecAudio": astreams[0]["codec_name"],
                "decodedFrames": decoded_frames,
                "audioSampleRate": int(astreams[0]["sample_rate"]),
                "fileBytes": path.stat().st_size,
                "elapsedMs": rep["elapsedMs"],
            }
        report["steps"].append({"step": "checked_master_exports_ffprobe_verified", "ok": True, "exports": export_checks})

        # 12. Validate final portable `project.json` against official V4 JSON Schema!
        import jsonschema
        schema = json.loads(PROJECT_SCHEMA.read_text())
        jsonschema.validate(instance=proj_final, schema=schema)
        report["steps"].append({"step": "v5_project_json_schema_validation", "ok": True})

    report["passed"] = True
    report["totalElapsedSec"] = round(time.time() - t_start, 2)
    out_path = ROOT / "reports/v0.1-acceptance.json"
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
