// Optional stdio MCP test server for a live editing agent. The disposable
// bundle forwards to the production bridge. Only the test controls timing
// and drops one reply. All edits and authorizations go through Studio.
import Foundation
import Darwin
import COvpEngine

private enum Trial {
    case announce, holdingOpening, replan, holdingEnding, lostReply, recovered, complete
}

private func sample(_ root: URL) throws -> URL {
    let dir = root.appendingPathComponent("Trial.ovp")
    try FileManager.default.copyItem(at: URL(fileURLWithPath: "OVP-Developer-Kit-v5/examples"), to: dir)
    let path = dir.appendingPathComponent("project.json")
    guard var project = try JSONSerialization.jsonObject(with: Data(contentsOf: path)) as? JSON,
          var sequence = (project["sequences"] as? JSON)?["main"] as? JSON,
          var clips = sequence["clips"] as? JSON, var ending = clips["opening"] as? JSON else {
        throw Failure("Missing opening in the sample project")
    }
    ending["start"] = 192
    ending["name"] = "Ending"
    clips["ending"] = ending
    sequence["clips"] = clips
    project["sequences"] = ["main": sequence]
    try JSONSerialization.data(withJSONObject: project).write(to: path)
    return dir
}

private func report(_ line: String) {
    try? FileHandle.standardError.write(contentsOf: Data((line + "\n").utf8))
}

private func send(_ id: Any, _ result: JSON) throws {
    var data = try JSONSerialization.data(withJSONObject: ["jsonrpc": "2.0", "id": id, "result": result])
    data.append(10)
    try FileHandle.standardOutput.write(contentsOf: data)
}

private func encode(_ value: JSON) throws -> String {
    String(decoding: try JSONSerialization.data(withJSONObject: value), as: UTF8.self)
}

private func checkFinal(_ engine: OpaquePointer, _ original: JSON, _ run: String, _ tx: String) throws {
    guard let actual = try unpack(ovp_snapshot_json(engine, "main")) as? JSON,
          var sequence = (original["sequences"] as? JSON)?["main"] as? JSON,
          var clips = sequence["clips"] as? [String: JSON],
          let history = try unpack(ovp_history_list_json(engine, "main", 10)) as? [JSON],
          let live = try unpack(ovp_studio_request_json(engine,
            #"{"command":"status","action":"collaboration"}"#, "main")) as? JSON else {
        throw Failure("Missing verification data")
    }
    var expected = original
    clips["opening"]?["start"] = 4
    clips["opening"]?["length"] = 142
    clips["ending"]?["start"] = 205
    sequence["clips"] = clips
    expected["sequences"] = ["main": sequence]
    expected["revision"] = 3
    try expect(NSDictionary(dictionary: expected).isEqual(to: actual),
               "The final project differs from two human moves and one two-frame trim")
    try expect(history.compactMap { $0["revision"] as? Int } == [1, 2, 3] && history.count == 3 &&
               history[0]["actor"] as? String == "human" && history[2]["actor"] as? String == "human" &&
               history[1]["actor"] as? String != "human" && history[1]["runId"] as? String == run &&
               history[1]["transactionId"] as? String == tx, "Unexpected author, task or transaction")
    try expect((live["participants"] as? [JSON])?.isEmpty == true &&
               (live["humanClipIds"] as? [String])?.isEmpty == true, "Unreleased gesture or agent")
}

// Optional browser input. Only requests matching the scripted fixture
// exactly can reach the engine, including their press-time base revision.
private final class BrowserTimeline {
    private let child = Process(), input = Pipe(), output = Pipe()

    init?(_ root: URL) throws {
        guard ProcessInfo.processInfo.environment["OVP_TEST_CHROME"]?.isEmpty == false else { return nil }
        child.executableURL = URL(fileURLWithPath: "/usr/bin/env")
        child.arguments = ["node", "apps/desktop/tests/agent_gestures.mjs",
                           root.appendingPathComponent("browser").path]
        child.standardInput = input
        child.standardOutput = output
        try child.run()
        do {
            let ready = try receive()
            try expect(ready["ready"] as? Bool == true, "Timeline did not load")
        } catch {
            close()
            throw error
        }
    }

    func close() {
        try? input.fileHandleForWriting.close()
        let deadline = ProcessInfo.processInfo.systemUptime + 6
        while child.isRunning && ProcessInfo.processInfo.systemUptime < deadline {
            Thread.sleep(forTimeInterval: 0.02)
        }
        if child.isRunning { child.terminate() }
        child.waitUntilExit()
    }

    func event(_ command: String, _ clip: String, _ project: Any, _ expected: JSON) throws -> JSON {
        let request = try encode(["command": command, "clip": clip, "project": project])
        try input.fileHandleForWriting.write(contentsOf: Data((request + "\n").utf8))
        let actual = try receive()
        try expect(NSDictionary(dictionary: expected).isEqual(to: actual), "Unexpected browser \(command) for \(clip)")
        return actual
    }

    private func receive() throws -> JSON {
        let stream = output.fileHandleForReading
        var data = Data()
        while data.last != 10 {
            var fd = pollfd(fd: stream.fileDescriptor, events: Int16(POLLIN), revents: 0)
            let ready = poll(&fd, 1, 15000)
            if ready < 0 && errno == EINTR { continue }
            guard ready > 0 else { throw Failure("Timeline input timed out") }
            let bytes = stream.availableData
            guard !bytes.isEmpty else { throw Failure("Timeline driver closed") }
            data.append(bytes)
        }
        guard let object = try JSONSerialization.jsonObject(with: data) as? JSON
        else { throw Failure("Invalid timeline event") }
        return object
    }
}

func verifyAgentTrial() throws {
    // Broken client and driver pipes must unwind through pairing cleanup.
    signal(SIGPIPE, SIG_IGN)
    guard let binary = Bundle.main.executableURL, let home = ProcessInfo.processInfo.environment["HOME"]
    else { throw Failure("Missing test bundle or login home") }
    let root = binary.deletingLastPathComponent().deletingLastPathComponent()
    let dir = try sample(root)
    guard let engine = ovp_engine_create() else { throw Failure("No engine") }
    defer { ovp_engine_destroy(engine) }
    do {
        setenv("HOME", root.appendingPathComponent("home").path, 1)
        defer { setenv("HOME", home, 1) }
        try unpack(ovp_open_project_json(engine, dir.path))
    }
    guard let original = try unpack(ovp_snapshot_json(engine, "main")) as? JSON else {
        throw Failure("Missing starting snapshot")
    }
    let browser = try BrowserTimeline(root)
    defer { browser?.close() }
    try unpack(ovp_mcp_start_json(engine))
    var relay = try Relay()
    defer { relay.close() }
    let hello: JSON = ["protocolVersion": "2025-06-18", "clientInfo": ["name": "Collaboration trial", "version": "1"]]
    let introduction = try relay.rpc("initialize", hello)
    try relay.rpc("resources/read", ["uri": "ovp://studio/guide"])
    guard let requests = try unpack(ovp_mcp_requests_json(engine)) as? [JSON],
          requests.count == 1, let id = requests.first?["id"] as? String else { throw Failure("Missing local request") }
    try unpack(ovp_mcp_allow_json(engine, id, 15, "autonomous", dir.path))
    guard let grants = try unpack(ovp_pairing_list_json(engine)) as? [JSON],
          grants.count == 1, let pairing = grants.first?["pairingId"] as? String else { throw Failure("Missing pairing") }
    var stage = Trial.announce
    defer { if stage != .complete { _ = try? unpack(ovp_pairing_revoke_json(engine, pairing)) } }

    func editorInput(_ command: String, _ clip: String, _ request: JSON) throws -> String {
        guard let browser else { return try encode(request) }
        let project = try unpack(ovp_snapshot_json(engine, "main"))
        return try encode(browser.event(command, clip, project, request))
    }
    func gesture(_ command: String, _ clip: String, renewal: Bool = false) throws {
        let request: JSON = ["action": "collaboration", "command": command, "clipIds": [clip],
                             "gestureId": "move_" + clip, "transactionId": "move_" + clip]
        let raw = try renewal ? encode(request) : editorInput(command, clip, request)
        try unpack(ovp_studio_request_json(engine, raw, "main"))
        if !renewal { report("Human \(command) \(clip)") }
    }
    func drop(_ clip: String, _ start: Int, _ base: Int, _ revision: Int) throws {
        let raw = try editorInput("drop", clip, [
            "apiVersion": "5.0.0-draft.1", "projectId": "film", "branchId": "main",
            "baseRevision": base, "transactionId": "move_" + clip, "description": "Human drag",
            "operations": [["op": "clip.move", "sequenceId": "main", "clipId": clip, "trackId": "v1", "start": start] as JSON]])
        let receipt = try unpack(ovp_commit_tx_json(engine, raw)) as? JSON
        try expect(receipt?["revision"] as? Int == revision, "Lost human move")
        try gesture("end", clip)
        report("Human moved \(clip) to \(start) at r\(revision) from r\(base)")
    }
    let allowed: Set<String> = ["project_inspect", "history_list", "timeline_query", "activity_update",
        "timeline_changes", "collaboration_status", "edit_replan", "conflict_inspect", "edit_release",
        "edit_reserve", "schema_get", "project_validate", "project_commit", "run_revert_preview"]
    var run = "", saved = ""
    report("Ready for a two-frame tail trim")
    // Keep the scripted editor alive while the client thinks. Read complete
    // lines on this thread so a heartbeat can never race a drop or teardown.
    let input = FileHandle.standardInput
    var buffer = Data()
    var lastPulse = ProcessInfo.processInfo.systemUptime
    while true {
        let now = ProcessInfo.processInfo.systemUptime
        if now - lastPulse >= 2 {
            if stage == .holdingOpening { try gesture("begin", "opening", renewal: true) }
            if stage == .holdingEnding { try gesture("begin", "ending", renewal: true) }
            lastPulse = now
        }
        guard let newline = buffer.firstIndex(of: 10) else {
            var fd = pollfd(fd: input.fileDescriptor, events: Int16(POLLIN), revents: 0)
            let ready = poll(&fd, 1, 2000)
            if ready == 0 || (ready < 0 && errno == EINTR) { continue }
            guard ready > 0 else { throw Failure("Could not read agent request") }
            let data = input.availableData
            if data.isEmpty { break }
            buffer.append(data)
            continue
        }
        let line = buffer[..<newline]
        buffer.removeSubrange(...newline)
        guard let request = try JSONSerialization.jsonObject(with: line) as? JSON,
              let id = request["id"], let method = request["method"] as? String else { continue }
        let params = request["params"] as? JSON ?? [:]
        switch method {
        case "initialize":
            var result = introduction
            result["capabilities"] = ["tools": JSON()]
            try send(id, result)
        case "tools/list":
            if stage == .complete { try send(id, ["tools": [] as [JSON]]); continue }
            let reply = try relay.rpc(method, params)
            guard let tools = reply["tools"] as? [JSON] else { throw Failure("No tools") }
            try send(id, ["tools": tools.filter { allowed.contains($0["name"] as? String ?? "") }])
        case "tools/call":
            // A final poll after release must not request a fresh pairing.
            if stage == .complete {
                try send(id, ["isError": true, "content": [["type": "text",
                    "text": "Trial complete. The test pairing has been revoked."]]])
                continue
            }
            guard let name = params["name"] as? String, allowed.contains(name) else { throw Failure("Unexpected tool") }
            let args = params["arguments"] as? JSON
            let tx = args?["transaction"] as? JSON
            let txId = tx?["transactionId"] as? String
            if name == "project_commit" {
                guard let ops = tx?["operations"] as? [JSON], ops.count == 1, let op = ops.first,
                      tx?["projectId"] as? String == "film", tx?["branchId"] as? String == "main",
                      op["op"] as? String == "clip.trim", op["clipId"] as? String == "opening",
                      op["sequenceId"] as? String == "main", op["edge"] as? String == "tail",
                      op["mode"] as? String == "place", op["delta"] as? Int == -2,
                      args?["runId"] as? String == run, let txId, stage == .holdingEnding ||
                      (stage == .lostReply && saved == txId) else {
                    throw Failure("Only the coordinated two-frame trim and its exact retry are allowed")
                }
            }
            let reply = try relay.rpc(method, params, allowError: true)
            let body = reply["structuredContent"] as? JSON ?? [:]
            let action = body["action"] as? String ?? ""
            report("\(name) \(action) \(body["code"] ?? "") r\(body["revision"] ?? "-")")
            if stage == .announce && name == "activity_update", let announced = body["runId"] as? String {
                run = announced
                try gesture("begin", "opening")
                stage = .holdingOpening
            } else if stage == .holdingOpening && action == "wait" {
                try drop("opening", 4, 0, 1)
                stage = .replan
            } else if stage == .replan && action == "commit" {
                try gesture("begin", "ending")
                stage = .holdingEnding
            } else if stage == .holdingEnding && name == "project_commit" && body["revision"] as? Int == 2, let txId {
                saved = txId
                try drop("ending", 205, 1, 3)
                relay.close()
                relay = try Relay()
                try relay.rpc("initialize", hello)
                report("Lost reply and restarted relay")
                stage = .lostReply
                try send(id, ["isError": true, "content": [["type": "text", "text": "Connection lost before response. Save status unknown."]]])
                continue
            } else if stage == .lostReply && txId == saved &&
                        ((action == "alreadyCommitted" && body["committedRevision"] as? Int == 2) ||
                         (name == "project_commit" && body["revision"] as? Int == 2)) {
                stage = .recovered
            } else if stage == .recovered && name == "edit_release" && reply["isError"] as? Bool != true {
                try checkFinal(engine, original, run, saved)
                try unpack(ovp_pairing_revoke_json(engine, pairing))
                stage = .complete
                report("PASS. Opening 4/142, ending 205/144, exactly three commits. Pairing revoked.")
            }
            try send(id, reply)
        default: try send(id, [:])
        }
    }
    try expect(stage == .complete, "Incomplete trial")
}
