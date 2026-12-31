// Exercise the production editor IPC and stdio MCP client on a disposable
// project. There is no test-only transport or access bypass in either binary.
import Foundation
import COvpEngine

typealias JSON = [String: Any]
struct Failure: Error { let reason: String; init(_ reason: String) { self.reason = reason } }
func expect(_ ok: Bool, _ why: String) throws { if !ok { throw Failure(why) } }

@discardableResult
func unpack(_ raw: UnsafeMutablePointer<CChar>?) throws -> Any {
    guard let raw else { throw Failure("No engine result") }
    defer { ovp_string_free(raw) }
    let result = try JSONSerialization.jsonObject(with: Data(bytes: raw, count: strlen(raw))) as? JSON
    guard result?["ok"] as? Bool == true, let data = result?["data"] else {
        throw Failure((result?["error"] as? JSON)?["message"] as? String ?? "Engine error")
    }
    return data
}

final class Relay {
    private let child = Process(), input = Pipe(), output = Pipe()
    private var buffer = Data()
    private var serial = 0
    let uri = "ovp://studio/timeline/film/main"

    init() throws {
        child.executableURL = Bundle.main.executableURL!.deletingLastPathComponent().appendingPathComponent("ovp-mcp")
        child.arguments = ["--stdio"]
        child.standardInput = input
        child.standardOutput = output
        try child.run()
    }

    func close() {
        guard child.isRunning else { return }
        try? input.fileHandleForWriting.close()
        if child.isRunning { child.terminate() }
        child.waitUntilExit()
    }

    func message(timeout: TimeInterval = 5) throws -> JSON? {
        let file = output.fileHandleForReading
        let deadline = ProcessInfo.processInfo.systemUptime + timeout
        while buffer.firstIndex(of: 10) == nil {
            let remaining = deadline - ProcessInfo.processInfo.systemUptime
            var descriptor = pollfd(fd: file.fileDescriptor, events: Int16(POLLIN), revents: 0)
            if remaining <= 0 || poll(&descriptor, 1, Int32(remaining * 1000)) == 0 { return nil }
            let bytes = file.availableData
            guard !bytes.isEmpty else { throw Failure("Relay closed") }
            buffer.append(bytes)
        }
        let end = buffer.firstIndex(of: 10)!
        let line = buffer[..<end]
        buffer.removeSubrange(...end)
        return try JSONSerialization.jsonObject(with: line) as? JSON
    }

    @discardableResult
    func rpc(_ method: String, _ params: JSON, allowError: Bool = false) throws -> JSON {
        serial += 1
        let request: JSON = ["jsonrpc":"2.0", "id":serial, "method":method, "params":params]
        var line = try JSONSerialization.data(withJSONObject: request)
        line.append(10)
        try input.fileHandleForWriting.write(contentsOf: line)
        guard let reply = try message(), reply["id"] as? Int == serial,
              let result = reply["result"] as? JSON, allowError || result["isError"] as? Bool != true
        else { throw Failure("Expected a successful response to " + method) }
        return result
    }

    func tool(_ name: String, _ extra: JSON = [:]) throws -> JSON {
        var args = extra
        args["branchId"] = args["branchId"] ?? "main"
        args["projectId"] = "film"
        let result = try rpc("tools/call", ["name":name, "arguments":args])
        guard let content = result["structuredContent"] as? JSON else { throw Failure("Missing " + name) }
        return content
    }

    func update() throws {
        let notification = try message()
        try expect(notification?["method"] as? String == "notifications/resources/updated"
                   && (notification?["params"] as? JSON)?["uri"] as? String == uri, "Missing live notification")
    }
}

func verify() throws {
    let dir = Bundle.main.executableURL!.deletingLastPathComponent().deletingLastPathComponent().appendingPathComponent("Trial.ovp")
    try FileManager.default.copyItem(at: URL(fileURLWithPath: "OVP-Developer-Kit-v5/examples"), to: dir)
    guard let engine = ovp_engine_create() else { throw Failure("Missing editor") }
    defer { ovp_engine_destroy(engine) }
    // Store the disposable journal under this test's private directory.
    // Keychain needs the login home when pairing, as in the real editor.
    do {
        guard let home = ProcessInfo.processInfo.environment["HOME"] else { throw Failure("No home") }
        setenv("HOME", dir.deletingLastPathComponent().appendingPathComponent("home").path, 1)
        defer { setenv("HOME", home, 1) }
        try unpack(ovp_open_project_json(engine, dir.path))
    }
    try unpack(ovp_mcp_start_json(engine))
    let relay = try Relay()
    defer { relay.close() }
    let introduction: JSON = ["protocolVersion":"2025-06-18","clientInfo":["name":"Studio event test","version":"1"]]
    let hello = try relay.rpc("initialize", introduction)
    let resources = (hello["capabilities"] as? JSON)?["resources"] as? JSON
    try expect(resources?["subscribe"] as? Bool == true, "Subscriptions not advertised")
    let guide = try relay.rpc("resources/read", ["uri":"ovp://studio/guide"])
    let instructions = (guide["contents"] as? [JSON])?.first?["text"] as? String
    try expect(instructions?.contains("sinceEvent") == true, "Missing recovery guide")
    guard let requests = try unpack(ovp_mcp_requests_json(engine)) as? [JSON],
          requests.count == 1, let id = requests.first?["id"] as? String else { throw Failure("Missing local approval") }
    try unpack(ovp_mcp_decide_json(engine, id, true, 5))
    guard let grants = try unpack(ovp_pairing_list_json(engine)) as? [JSON],
          let pairing = grants.first?["pairingId"] as? String else { throw Failure("Missing test pairing") }
    defer { _ = try? unpack(ovp_pairing_revoke_json(engine, pairing)) }
    let initial = try relay.tool("collaboration_status")
    guard let cursor = initial["eventCursor"] as? String else { throw Failure("Missing event cursor") }
    try relay.rpc("resources/subscribe", ["uri":relay.uri])
    try expect(ovp_agent_original_access(engine, false), "Suspend access")
    try unpack(ovp_studio_request_json(engine, #"{"command":"begin","action":"collaboration","gestureId":"mouse","clipIds":["opening"]}"#, "main"))
    try unpack(ovp_studio_request_json(engine, #"{"command":"end","action":"collaboration","gestureId":"mouse"}"#, "main"))
    let suspended = try relay.message(timeout: 1.3)
    try expect(suspended == nil, "Notification escaped while access was suspended")
    try expect(ovp_agent_original_access(engine, true), "Resume access")
    try relay.update()
    let recovered = try relay.tool("timeline_changes", ["sinceRevision":0,"sinceEvent":cursor])
    let events = (recovered["events"] as? [JSON])?.compactMap { $0["event"] as? String }
    try expect(events == ["edit.started","edit.cancelled"], "Missed a short gesture across suspension")
    try unpack(ovp_commit_tx_json(engine, #"{"apiVersion":"5.0.0-draft.1","projectId":"film","branchId":"main","baseRevision":0,"transactionId":"human_move","description":"Move","operations":[{"op":"clip.move","sequenceId":"main","trackId":"v1","clipId":"opening","start":3}]}"#))
    try relay.update()
    try relay.rpc("resources/read", ["uri":relay.uri])
    guard let afterGesture = recovered["eventCursor"] as? String else { throw Failure("Missing gesture cursor") }
    let changes = try relay.tool("timeline_changes", ["sinceRevision":0, "sinceEvent":afterGesture])
    let saved = (changes["events"] as? [JSON])?.compactMap { $0["event"] as? String }
    try expect(saved == ["edit.committed","timeline.changed","analysis.invalidated"]
               && changes["revision"] as? Int == 1, "Commit events disagree with the journal")
    try relay.rpc("resources/unsubscribe", ["uri":relay.uri])
    relay.close()
    // While no relay is running, undo the change in the editor. A new
    // stdio process can recover from both cursors with polling alone.
    try unpack(ovp_history_step_on_branch_json(engine, "main", false, 1))
    let next = try Relay()
    defer { next.close() }
    try next.rpc("initialize", introduction)
    guard let resume = changes["eventCursor"] as? String else { throw Failure("Missing recovery cursor") }
    let replay = try next.tool("timeline_changes", ["sinceRevision":1, "sinceEvent":resume])
    let replayed = (replay["events"] as? [JSON])?.compactMap { $0["event"] as? String }
    try expect(replayed == saved && replay["resyncRequired"] as? Bool == false &&
               replay["revision"] as? Int == 2 && (replay["changes"] as? [JSON])?.count == 1,
               "Reconnected client missed Undo")
    // Watching an agent-built cut must not stop the agent or grant Original access.
    _ = try next.tool("branch_create", ["branchId":"rough", "fromBranchId":"main"])
    let started = try next.tool("activity_update", ["branchId":"rough","task":"Trim opening"])
    try expect(ovp_agent_watch_draft(engine, "rough"), "Watch alternate")
    let progress = try next.tool("activity_update", ["branchId":"rough", "progress":0.5])
    let head = try next.tool("project_inspect", ["branchId":"rough"])
    try expect(progress["runId"] as? String == started["runId"] as? String &&
               head["revision"] as? Int == 2, "Watching a draft interrupted the task")
    let tx: JSON = ["apiVersion":"5.0.0-draft.1","projectId":"film","branchId":"rough",
        "baseRevision":2,"transactionId":"trim_draft","description":"Trim the draft",
        "operations":[["op":"clip.trim","sequenceId":"main","clipId":"opening","edge":"tail",
                       "mode":"place","delta":-12] as JSON]]
    guard let run = started["runId"] as? String else { throw Failure("No task for the draft") }
    let claim = try next.tool("edit_reserve", ["branchId":"rough", "runId":run,
        "clipIds":["opening"], "expectedRevision":2])
    try expect((claim["participants"] as? [JSON])?.first?["reserved"] as? Bool == true,
               "Draft reservation failed")
    let request: JSON = ["transaction":tx, "runId":run]
    func plan() throws -> JSON {
        let reply = try next.rpc("tools/call", ["name":"edit_replan", "arguments":request])
        guard let result = reply["structuredContent"] as? JSON else { throw Failure("Missing plan") }
        return result
    }
    try unpack(ovp_studio_request_json(engine, #"{"action":"collaboration","command":"begin","gestureId":"watch","clipIds":["opening"]}"#, "rough"))
    let wait = try plan()
    try expect(wait["action"] as? String == "wait" && wait["transaction"] == nil &&
               (wait["blockers"] as? [JSON])?.first?["gestureId"] as? String == "watch" &&
               (wait["participants"] as? [JSON])?.first?["reserved"] as? Bool == false,
               "Human gesture did not preempt the reservation")
    try unpack(ovp_studio_request_json(engine, #"{"action":"collaboration","command":"end","gestureId":"watch"}"#, "rough"))
    let ready = try plan()
    try expect(ready["action"] as? String == "commit" &&
               (ready["transaction"] as? JSON)?["baseRevision"] as? Int == 2,
               "A cancelled gesture invalidated an independent draft")
    let savedDraft = try next.rpc("tools/call", ["name":"project_commit","arguments":request])
    let completed = try plan()
    try expect(completed["action"] as? String == "alreadyCommitted" &&
               completed["committedRevision"] as? Int == 3 && completed["transaction"] == nil &&
               (completed["receipt"] as? JSON)?["transactionId"] as? String == "trim_draft",
               "Replanning a saved draft should recover the original receipt")
    let original = try unpack(ovp_snapshot_json(engine, "main")) as? JSON
    try expect((savedDraft["structuredContent"] as? JSON)?["revision"] as? Int == 3 &&
               original?["revision"] as? Int == 2, "Agent draft did not save independently")
    try expect(ovp_agent_original_access(engine, true), "Return to Original")
    let pending: JSON = ["clipId":"opening", "trackId":"v1", "startFrame":12, "endFrame":120]
    let update = try next.tool("activity_update", ["task":"Trim the opening", "clipIds":["opening"],
        "progress":0.5, "preview":[pending], "previewRevision":2])
    let peer = (update["participants"] as? [JSON])?.first
    let local = try unpack(ovp_studio_request_json(engine, #"{"command":"status","action":"collaboration"}"#, "main")) as? JSON
    let visible = (local?["participants"] as? [JSON])?.first
    try expect(peer?["pairingId"] == nil && visible?["pairingId"] as? String == pairing &&
        visible?["colorIndex"] as? Int != nil && visible?["previewRevision"] as? Int == 2 &&
        (visible?["preview"] as? [JSON])?.first?["endFrame"] as? Int == 120 &&
        local?["revision"] as? Int == 2, "Editor presence disagrees with the paired task")
    try unpack(ovp_pairing_revoke_json(engine, pairing))
    let cleared = try unpack(ovp_studio_request_json(engine, #"{"command":"status","action":"collaboration"}"#,"main")) as? JSON
    try expect((cleared?["participants"] as? [JSON])?.isEmpty == true, "Disconnected task remained visible")
    print("Live subscription, suspension, gesture, relay restart with Undo, watched draft coordination, preview and disconnect passed")
}

do {
    if CommandLine.arguments.contains("--agent-trial") {
        try verifyAgentTrial()
    } else {
        try verify()
    }
}
catch { fputs("Live event check failed: \(error)\n", stderr); exit(1) }
