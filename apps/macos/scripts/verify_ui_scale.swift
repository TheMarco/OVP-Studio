import AppKit
import UniformTypeIdentifiers
import QuartzCore
import SwiftUI
import COvpEngine

// Uses the production timeline and transcript panel. No real mouse movements,
// screen capture or user project. A borderless test window lives outside the displays.
@main
struct StudioUIBench {
    static func now() -> Double { Double(DispatchTime.now().uptimeNanoseconds) / 1e6 }
    static func check<T: Decodable>(_ p: UnsafeMutablePointer<CChar>?, _ type: T.Type) throws -> T {
        guard let p else { throw StudioError(message: "Missing response") }
        defer { ovp_string_free(p) }
        let result = try JSONDecoder().decode(FfiEnvelope<T>.self, from: Data(bytes: p, count: strlen(p)))
        guard result.ok, let value = result.data else {
            throw StudioError(message: result.error?.message ?? "Missing data")
        }
        return value
    }

    @MainActor
    static func main() {
        do {
            if CommandLine.arguments.contains("--agent-import") {
                verifyAgentImport()
                print("Import dismissal, next-request handling and same-name access rows passed")
                return
            }
            if CommandLine.arguments.contains("--collaboration") {
                // A 1728 pt window leaves a 1512 pt canvas after the track headers.
                precondition(timelineContentWidth(viewport: 1512, frames: 184, pixelsPerFrame: 3.6) == 1512)
                precondition(timelineContentWidth(viewport: 984, frames: 184, pixelsPerFrame: 3.6) == 1080)
                precondition(timelineContentWidth(viewport: 1512, frames: 184, pixelsPerFrame: 10) == 2560)
                try verifyCollaboration(slip: false)
                try verifyCollaboration(slip: true)
                print("Mac move, slip, release, playback and independent agent edits passed")
                return
            }
            if CommandLine.arguments.contains("--branch-import") {
                try verifyProjectTabs()
                try verifyBranchImport()
                print("Project tabs, Match Frame, portrait, voiceover, captions, save/reopen and verified video + WAV exports passed")
                return
            }
            if CommandLine.arguments.contains("--project-replacement") {
                try verifyProjectReplacement()
                print("Project replacement passed")
                return
            }
            try run()
        }
        catch { fputs("UI scale check failed: \(error)\n", stderr); exit(1) }
    }

    @MainActor
    static func verifyAgentImport() {
        let app = NSApplication.shared
        app.setActivationPolicy(.accessory)
        app.finishLaunching()
        let store = StudioStore()
        let file = AgentRequest(id: "file", name: "Test", launcher: "app", project: "Film", files: ["a.mov"])
        let next = AgentRequest(id: "next", name: "Test", launcher: "app", project: "Film", files: ["b.mov"])
        store.updateAgentRequests([file])
        precondition(store.showPairingSheet)
        store.updateAgentRequests([next], completingImport: file.id)
        precondition(store.showPairingSheet && store.agentRequests == [next])
        store.updateAgentRequests([], completingImport: next.id)
        precondition(!store.showPairingSheet && store.agentRequests.isEmpty)
        // A manually opened setup page with no work must stay open.
        store.showPairingSheet = true
        store.updateAgentRequests([])
        precondition(store.showPairingSheet)

        func grant(_ id: String, _ actor: String) -> GrantModel {
            GrantModel(pairingId: id, pending: false, desktopClient: id, actor: actor,
                       projectId: "Film", allowedBranches: ["main"], capabilities: [],
                       expiresAt: "", revoked: false)
        }
        let a = grant("abcdef123", "agent_Test_A")
        let b = grant("abcdef987", "agent_Test_B")
        let c = grant("123456789", "agent_Other_C")
        precondition(a.connectionTag(in: [a,b,c]) == "ABCDEF1")
        precondition(b.connectionTag(in: [b,a,c]) == "ABCDEF9")
        precondition(c.connectionTag(in: [a,b,c]) == nil)
        precondition(a.connectionTag(in: [a,c]) == nil)
    }

    @MainActor
    static func verifyCollaboration(slip: Bool) throws {
        let files = FileManager.default
        let temp = files.temporaryDirectory.appendingPathComponent(UUID().uuidString + ".ovp")
        try files.copyItem(at: URL(fileURLWithPath: "OVP-Developer-Kit-v5/examples"), to: temp)
        defer { try? files.removeItem(at: temp) }
        guard let engine = ovp_engine_create() else { throw StudioError(message: "No engine") }
        let store = StudioStore(engine: engine)
        defer { store.shutdownEngine() }
        store.openProject(at: temp)
        guard let project = store.project else { throw StudioError(message: store.errorMessage ?? "Open failed") }
        struct Live: Decodable {
            struct Entry: Decodable {
                let event: String
                let gestureId: String?
                let transactionId: String?
            }
            let humanClipIds: [String]
            let participants: [Collaborator]
            let eventCursor: String
            let events: [Entry]?
        }
        func status(since: String? = nil) throws -> Live {
            var request = ["action":"collaboration", "command":"status"]
            request["sinceEvent"] = since
            let body = String(decoding: try JSONSerialization.data(withJSONObject: request), as: UTF8.self)
            return try check(ovp_studio_request_json(engine, body, "main"), Live.self)
        }
        let cursor = try status().eventCursor
        store.currentFrame = 30
        store.selectedClipId = "opening"
        store.dragPreview = TimelineDragPreview(activeClipId: "opening", moveDeltaFrames: 6)
        let live = try status()
        precondition(live.humanClipIds == ["opening"] && live.participants.isEmpty)
        let tx: [String: Any] = [
            "apiVersion": project.schemaVersion, "projectId": project.projectId, "branchId": "main",
            "baseRevision": project.revision, "transactionId": "rename", "description": "Rename",
            "operations": [["op":"project.rename", "name":"Background edit"]]
        ]
        let raw = String(decoding: try JSONSerialization.data(withJSONObject: tx), as: UTF8.self)
        _ = try check(ovp_proposal_stage_json(engine, "assistant", "pass", "naming", raw), ProposalModel.self)
        let review = try check(ovp_proposal_review_json(engine, "pass"), ReviewResultModel.self)
        _ = try check(ovp_proposal_decide_json(engine, "pass", review.expectedRevision, review.reviewDigest,
                                               "accept", "Reviewed"), ProposalModel.self)
        if slip {
            var result: [String: Any]?
            store.editAction("slip", ["clipId": "opening", "delta": Int64(2)]) { result = $0 }
            store.dragPreview = nil
            // Exercise an incoming journal refresh while the slip is queued.
            store.refreshAll()
            let until = Date().addingTimeInterval(8)
            while result == nil && Date() < until { RunLoop.main.run(until: Date().addingTimeInterval(0.02)) }
            guard result?["applied"] as? Bool == true,
                  let source = store.sequence?.clips["opening"]?.sourceIn,
                  source != project.sequences["main"]?.clips["opening"]?.sourceIn else {
                throw StudioError(message: store.errorMessage ?? "Slip was dropped")
            }
        } else {
            store.moveClip(clipId: "opening", targetTrackId: "v1", startFrame: 6)
            store.dragPreview = nil
        }
        let after = try status(since: cursor)
        let events = after.events?.map { $0.event } ?? []
        guard events == ["edit.started", "edit.committed", "timeline.changed",
                         "edit.committed", "timeline.changed", "analysis.invalidated"] else {
            throw StudioError(message: "Unexpected gesture events " + events.joined(separator: ", "))
        }
        guard let entries = after.events, let id = entries[0].gestureId,
              entries[1].gestureId == nil, entries[3].gestureId == id, entries[3].transactionId == id else {
            throw StudioError(message: "The editor attributed the drag to the wrong transaction")
        }
        guard after.humanClipIds.isEmpty, store.project?.name == "Background edit",
              store.sequence?.clips["opening"]?.start == (slip ? 0 : 6), store.currentFrame == 30,
              store.selectedClipId == "opening", store.project?.revision == 2 else {
            throw StudioError(message: store.errorMessage ?? "Gesture or agent edit lost")
        }
        if !slip { try verifyLivePlayback(store, engine, project) }
    }

    // Run the real transport on the video-only sample. An edit arriving in
    // the middle of playback must surface on pause without a manual refresh.
    @MainActor
    static func verifyLivePlayback(_ store: StudioStore, _ engine: OpaquePointer, _ project: ProjectModel) throws {
        func wait(_ condition: () -> Bool, _ message: String) throws {
            let deadline = Date().addingTimeInterval(6)
            while !condition() && Date() < deadline {
                RunLoop.main.run(until: Date().addingTimeInterval(0.02))
            }
            guard condition() else { throw StudioError(message: store.errorMessage ?? message) }
        }
        store.focusProject(from: nil, connectAgents: false)
        let tx: [String: Any] = [
            "apiVersion": project.schemaVersion, "projectId": project.projectId, "branchId": "main",
            "baseRevision": 2, "transactionId": "live_trim", "description": "Trim the end during playback",
            "operations": [["op": "clip.trim", "sequenceId": "main", "clipId": "opening",
                            "edge": "tail", "mode": "place", "to": 142]]
        ]
        let raw = String(decoding: try JSONSerialization.data(withJSONObject: tx), as: UTF8.self)
        _ = try check(ovp_proposal_stage_json(engine, "assistant", "play", "trim", raw), ProposalModel.self)
        let review = try check(ovp_proposal_review_json(engine, "play"), ReviewResultModel.self)
        store.togglePlayPause()
        try wait({ store.playing && store.currentFrame >= 32 }, "The transport did not start")
        _ = try check(ovp_proposal_decide_json(engine, "play", review.expectedRevision, review.reviewDigest,
                                               "accept", "Reviewed"), ProposalModel.self)
        let atCommit = store.currentFrame
        try wait({ store.playing && store.currentFrame >= atCommit + 3 }, "Playback stalled after an edit")
        store.stopTransport()
        let paused = store.currentFrame
        try wait({ store.project?.revision == 3 }, "The saved edit never reached the paused timeline")
        guard store.currentFrame == paused, store.selectedClipId == "opening",
              let clip = store.sequence?.clips["opening"], clip.start == 6, clip.length == 136 else {
            throw StudioError(message: "The incoming trim lost the move, selection or playhead")
        }
    }

    @MainActor
    static func verifyProjectTabs() throws {
        let files = FileManager.default
        let root = files.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try files.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? files.removeItem(at: root) }
        let name = "OVP-test-\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: name)!
        defer { defaults.removePersistentDomain(forName: name) }
        defaults.set(["b": "x"], forKey: "studio.editKeys")
        let keys = EditShortcuts.load(defaults)
        precondition(EditShortcuts.action(for: "x", mappings: keys) == "t")
        precondition(EditShortcuts.action(for: "b", mappings: keys) == "b")
        defaults.set(["b": "v", "v": "b"], forKey: EditShortcuts.storageKey)
        precondition(EditShortcuts.action(for: "v", mappings: EditShortcuts.load(defaults)) == "b")
        defaults.removeObject(forKey: EditShortcuts.storageKey)
        defaults.set(["b": "v", "v": "b"], forKey: "studio.editKeys")
        let swapped = EditShortcuts.load(defaults)
        precondition(EditShortcuts.action(for: "v", mappings: swapped) == "t")
        precondition(EditShortcuts.action(for: "b", mappings: swapped) == "v")
        precondition(EditShortcuts.action(for: "t", mappings: swapped) == "b")
        let workspace = StudioWorkspace(defaults: defaults, connectAgents: false)
        defer { workspace.shutdown() }
        workspace.start()
        precondition(workspace.active == nil && workspace.recent.isEmpty)
        let fixture = URL(fileURLWithPath: "OVP-Developer-Kit-v4/fixture")
        let first = root.appendingPathComponent("First.ovp")
        try files.copyItem(at: fixture, to: first)
        let file = first.appendingPathComponent("project.json")
        var data = try JSONSerialization.jsonObject(with: Data(contentsOf: file)) as! [String: Any]
        data["schemaVersion"] = "5.0.0-draft.1"
        try JSONSerialization.data(withJSONObject: data).write(to: file)
        workspace.open(first)
        guard let a = workspace.active else { throw StudioError(message: workspace.message ?? "Missing tab") }
        let sampled = [KeyframeEntry(at: 4, value: 0.2, toNext: "linear", generated: true),
                       KeyframeEntry(at: 5, value: 0.3, toNext: "linear", generated: true)]
        let edited = settingKeyframe(sampled, at: 5, value: 0.4)["keys"]!
        precondition(edited[0]["generated"] as? Bool == true && edited[1]["generated"] == nil)
        let remaining = shaderKeyframes(keyframeWire(Array(sampled.dropLast())))
        precondition(remaining.count == 1 && remaining[0].generated)
        let shader = shaderKeyframes(["keys": edited])
        precondition(shader.count == 2 && shader[0].generated && !shader[1].generated)
        precondition(slipDelta(15, pixelsPerFrame: 3) == -5 && slipDelta(-15, pixelsPerFrame: 3) == 5)
        let recording = first.appendingPathComponent("interrupted.wav")
        let recorded = Data("preserve my take".utf8)
        try recorded.write(to: recording)
        let take = VoiceoverTake(url: recording, directory: a.projectDir, branch: a.activeBranch,
                                 start: 42, revision: a.project!.revision)
        take.finish(.leavePanel, in: a)
        take.finish(.leavePanel, in: a)
        let kept = try Data(contentsOf: recording)
        precondition(kept == recorded && a.voiceoverTakes.count == 1 && a.voiceoverTakes[0].start == 42)
        precondition(a.project!.revision == take.revision && take.belongs(to: a))
        let cut = CutName.id("Director’s Cut")
        precondition(cut == "cut__Director_e2_80_99s-Cut" && CutName.display(cut) == "Director’s Cut")
        precondition(CutName.problem("Original Cut", existing: ["main"]) != nil)
        guard a.createBranch(cut) else { throw StudioError(message: a.errorMessage ?? "Create cut failed") }
        precondition(!take.belongs(to: a) && a.voiceoverTakes.first?.url == recording)
        let lateURL = first.appendingPathComponent("switched.wav")
        try recorded.write(to: lateURL)
        let late = VoiceoverTake(url: lateURL, directory: a.projectDir, branch: "main", start: 17, revision: 0)
        late.finish(.leavePanel, in: a)
        precondition(files.fileExists(atPath: lateURL.path) && a.voiceoverTakes.count == 2)
        precondition(!late.belongs(to: a) && a.project?.revision == 0)
        a.currentFrame = 48
        a.selectedClipId = "opening"
        var portrait = ProjectFormat()
        portrait.width = 1080
        portrait.height = 1920
        portrait.fps = WireRational(n: 30000, d: 1001)
        guard a.applyProjectFormat(portrait, revision: 0) else { throw StudioError(message: a.errorMessage ?? "Format failed") }
        precondition(a.currentFrame == 60 && a.sequence?.clips["opening"]?.length == 180)
        let other = root.appendingPathComponent("Other.ovp")
        workspace.create(at: other)
        guard let b = workspace.active, b !== a else { throw StudioError(message: workspace.message ?? "Missing second tab") }
        precondition(b.activeBranch == "main" && b.currentFrame == 0 && b.project?.revision == 0)
        precondition(b.applyProjectFormat(portrait, revision: 0))
        precondition(b.sequence?.height == 1920 && b.sequence?.fps == portrait.fps)
        b.undoLast()
        precondition(b.sequence?.height == 1080)
        let link = root.appendingPathComponent("Alias.ovp")
        try files.createSymbolicLink(at: link, withDestinationURL: first)
        workspace.open(link)
        precondition(workspace.tabs.count == 2 && workspace.active === a && workspace.recent.count == 2)
        precondition(a.activeBranch == cut && a.selectedClipId == "opening" && a.currentFrame == 60)
        workspace.open(root.appendingPathComponent("Missing.ovp"))
        precondition(workspace.active === a && workspace.message != nil && workspace.tabs.count == 2)
        // Replacing a project that is open in a background tab must reuse
        // its owner, back up the old document and leave the foreground cut intact.
        let priorID = b.project?.projectId
        let replacement = try ProjectReplacement(existingAt: other)
        workspace.create(at: other, replacing: replacement, format: portrait)
        guard workspace.active === b, workspace.tabs.count == 2, b.project?.projectId != priorID,
              b.sequence?.width == portrait.width, b.sequence?.fps == portrait.fps else {
            throw StudioError(message: b.errorMessage ?? "Replacing the background project failed")
        }
        let backup = root.appendingPathComponent("Other (Previous).ovp/project.json")
        let previous = try JSONDecoder().decode(ProjectModel.self, from: Data(contentsOf: backup))
        precondition(previous.projectId == priorID && previous.sequences["main"]?.height == 1080)
        workspace.select(a)
        precondition(a.activeBranch == cut && a.sequence?.fps == portrait.fps)
        a.inFrame=12
        a.outFrame=35
        a.runExport(preset:"review-720",outPath:root.appendingPathComponent("review.mov").path,marked:true,queueOnly:true)
        precondition(a.deliveries.count==1 && b.deliveries.isEmpty)
        let pinned=a.deliveries[0]
        a.deliveries.append(StudioStore.Delivery(audioKind:"mix",audioTarget:"",revision:pinned.revision,branch:cut,sequence:pinned.sequence,path:root.appendingPathComponent("mix.wav").path,preset:"wav",start:-1,end:-1,status:"Rendering"))
        workspace.close(a)
        precondition(workspace.active === b)
        workspace.close(b)
        precondition(workspace.active == nil && workspace.tabs.isEmpty)
        let restarted = StudioWorkspace(defaults: defaults, connectAgents: false)
        defer { restarted.shutdown() }
        precondition(restarted.recent.count == 2)
        restarted.open(first)
        guard let reopened = restarted.active else { throw StudioError(message: restarted.message ?? "Reopen failed") }
        precondition(reopened.activeBranch == cut && reopened.sequence?.height == 1920)
        precondition(reopened.deliveries.count==2 && reopened.deliveries[0].id==pinned.id)
        let restored=reopened.deliveries[0]
        precondition(restored.start==12 && restored.end==36 && restored.branch==cut && restored.revision==pinned.revision)
        precondition(restored.restored && restored.status=="Queued" && !reopened.isExporting)
        precondition(reopened.deliveries[1].audioKind=="mix" && reopened.deliveries[1].status.hasPrefix("Interrupted"))
        let failed = reopened.deliveries[1]
        let newer = Data("newer completed export".utf8)
        let direct = root.appendingPathComponent("existing.mov")
        try newer.write(to: direct)
        let existingIDs = reopened.deliveries.map(\.id)
        var prompts = 0
        for _ in 0..<2 {
            reopened.runExport(preset: "review-720", outPath: direct.path) { item, exists in
                precondition(exists && item.path == direct.path)
                precondition(reopened.deliveries.map(\.id) == existingIDs)
                prompts += 1
                return false
            }
        }
        precondition(prompts == 2 && !reopened.isExporting && reopened.deliveries.map(\.id) == existingIDs)
        reopened.deliveries = []
        reopened.startDeliveries { _, _ in preconditionFailure("Declined direct exports must not run later") }
        reopened.runExport(preset: "review-720", outPath: direct.path, queueOnly: true)
        reopened.startDeliveries { _, _ in false }
        precondition(reopened.deliveries.first?.status == "Cancelled")
        reopened.startDeliveries { _, _ in preconditionFailure("Cancelled queue item started again") }
        let existingBytes = try Data(contentsOf: direct)
        precondition(existingBytes == newer)
        let destination = root.appendingPathComponent("already-rendered.wav")
        try newer.write(to: destination)
        var retry = StudioStore.Delivery(audioKind: "mix", revision: failed.revision, branch: failed.branch,
            sequence: failed.sequence, path: destination.path, preset: "wav", start: -1, end: -1)
        retry.status = "Failed"
        reopened.deliveries = [retry]
        var asked = false
        reopened.startDeliveries(only: retry.id, retry: true) { item, exists in
            asked = item.id == retry.id && exists
            return false
        }
        let unchanged = try Data(contentsOf: destination)
        precondition(asked && unchanged == newer && !reopened.isExporting && reopened.deliveries[0].status == "Failed")
        var waiting = retry
        waiting.id = UUID()
        waiting.status = "Queued"
        reopened.deliveries.append(waiting)
        reopened.startDeliveries(only: retry.id, retry: true) { _, _ in preconditionFailure("Queue conflict must block first") }
        precondition(!reopened.isExporting && reopened.deliveries[0].status == "Failed")
        reopened.deliveries=[]
        precondition(reopened.switchBranch("main") && reopened.sequence?.height == 180)
        reopened.compareBranch(cut)
        precondition((reopened.branchCompare?.pathCount ?? 0) > 0)
        precondition(reopened.branchCompare?.summary.contains("Canvas · 320 × 180 → 1080 × 1920") == true)
        precondition(reopened.branchCompare?.summary.contains("Frame rate · 23.976 → 29.970 fps") == true)
        reopened.stageBranchSquashMerge(cut)
        precondition(reopened.activeReview != nil && reopened.project?.revision == 0)
        guard let merge = reopened.selectedProposalId else { throw StudioError(message: "No merge to approve") }
        reopened.currentFrame = 48
        reopened.inFrame = 12
        reopened.outFrame = 72
        reopened.decideProposal(pid: merge, decision: "accept", reason: "Approve format")
        precondition(reopened.sequence?.fps == portrait.fps && reopened.currentFrame == 60)
        precondition(reopened.inFrame == 15 && reopened.outFrame == 90)
        reopened.undoLast()
        precondition(reopened.currentFrame == 48 && reopened.inFrame == 12 && reopened.outFrame == 72)
        reopened.undoLast(redo: true)
        precondition(reopened.currentFrame == 60 && reopened.sequence?.width == 1080)
        for count in [2, 4] {
            let ids = reopened.sequence!.clips.keys.sorted()
            reopened.selectedClipId = ids.first
            reopened.otherSelectedClips = Set(ids.dropFirst())
            reopened.duplicateSelection()
            let deadline = Date().addingTimeInterval(5)
            while reopened.sequence?.clips.count != count && Date() < deadline {
                RunLoop.main.run(until: Date().addingTimeInterval(0.02))
            }
            guard reopened.sequence?.clips.count == count else {
                throw StudioError(message: reopened.errorMessage ?? "Duplicate missed selected clips")
            }
        }
        restarted.clearRecent()
        precondition(restarted.recent.isEmpty && files.fileExists(atPath: file.path))
    }

    @MainActor
    static func verifyMediaDrop(_ take: URL, root: URL) throws {
        guard let engine = ovp_engine_create() else { throw StudioError(message: "No engine") }
        let store = StudioStore(engine: engine)
        defer { store.shutdownEngine() }
        store.createProject(at: root.appendingPathComponent("Drop.ovp"))
        store.importMediaURL(take, autoAppend: false)
        let deadline = Date().addingTimeInterval(20)
        while store.project?.assets.isEmpty == true && Date() < deadline {
            RunLoop.main.run(until: Date().addingTimeInterval(0.02))
        }
        guard let project = store.project, let asset = project.assets.keys.first,
              let sequence = store.sequence, sequence.clips.isEmpty else {
            throw StudioError(message: store.errorMessage ?? "Expected unplaced take")
        }
        let ui = MediaPoolDrop(store: store, preview: .constant(nil))
        func at(_ frame: Int64, row: Int = 0, snap: Bool = false) -> MediaDropPreview? {
            ui.proposed(at: CGPoint(x: CGFloat(frame) * store.pixelsPerFrame, y: CGFloat(row) * (store.trackHeight + 1) + 18), bypassSnap: !snap)
        }
        let provider = store.poolItemProvider(asset)
        guard let drag = store.mediaDrag, provider.hasItemConformingToTypeIdentifier(UTType.studioPoolItem.identifier),
              let zero = at(0)?.destination, let later = at(240, row: 1)?.destination else {
            throw StudioError(message: store.errorMessage ?? "No compatible media drag")
        }
        precondition(zero.inserts.map { $0.clip.trackId } == ["v1","a1"])
        precondition(zero.inserts.allSatisfy { $0.clip.start == 0 })
        precondition(later.inserts.map { $0.clip.trackId } == ["v2","a2"])
        precondition(later.inserts.map { $0.clip.start } == [240,frameSample(240, fps: sequence.fps)])
        // Sound starts 1,008 samples before the picture. Delay the picture
        // only at the origin, and keep a later drop on its exact frame.
        var early = drag.template.operations
        early[0].clip.start = 1
        early[1].clip.start = frameSample(1, fps: sequence.fps) - 1_008
        let leading = MediaPlacement(assetId: asset, asset: drag.asset, fps: sequence.fps,
                                     template: .init(projectId: project.projectId, branchId: store.activeBranch, operations: early))
        store.mediaDrag = leading
        precondition(at(0)?.frame == 1 && at(0)?.destination?.inserts == early)
        precondition(at(240)?.destination?.inserts.map { $0.clip.start } == [240,frameSample(240, fps: sequence.fps) - 1_008])
        store.mediaDrag = drag
        precondition(store.project == project && !store.completeMediaDrop(token: "external", destination: zero))
        ui.load(provider, expected: drag.token, destination: zero)
        let finish = Date().addingTimeInterval(5)
        while store.project?.revision == project.revision && Date() < finish {
            RunLoop.main.run(until: Date().addingTimeInterval(0.01))
        }
        guard let placed = store.project, let pair = store.sequence?.clips, let first = store.selectedClipId,
              placed.revision == project.revision + 1, pair.count == 2, pair[first]?.trackId == "v1",
              pair.values.allSatisfy({ $0.linkGroup != nil && $0.linkGroup == pair[first]?.linkGroup }) else {
            throw StudioError(message: store.errorMessage ?? "Expected one linked edit")
        }
        precondition(!store.completeMediaDrop(token: drag.token, destination: later))
        guard let second = store.beginMediaDrag(asset), let free = at(240)?.destination else {
            throw StudioError(message: store.errorMessage ?? "Expected empty space")
        }
        precondition(at(0)?.destination == nil && at(1)?.message.contains("No room") == true)
        precondition(at(0, row: 2)?.destination == nil && store.project == placed)
        // The picture edge is a snap target. A one-sample overhang on
        // the companion lane must not prevent using the next free frame.
        let edge = pair[first]!.length
        let sound = pair.first { $0.value.trackId == "a1" }!.key
        var overhang = placed
        overhang.sequences[project.mainSequenceId]!.clips[sound]!.length = frameSample(edge, fps: sequence.fps) + 1
        store.project = overhang
        precondition(store.snapFrame(edge + 1).frame == edge)
        precondition(at(edge, snap: true)?.destination == nil)
        precondition(at(edge + 1, snap: true)?.destination?.frame == edge + 1)
        overhang.sequences[project.mainSequenceId]!.clips[sound]!.length = frameSample(edge, fps: sequence.fps) - 1_008
        store.project = overhang
        store.mediaDrag = leading
        precondition(at(edge + 1, snap: true)?.destination?.frame == edge)
        store.mediaDrag = second
        store.project = placed
        // A drop proposed before the target became occupied must fail as a whole.
        store.moveClip(clipId: first, targetTrackId: "v1", startFrame: 240)
        guard let moved = store.project, store.sequence?.clips[first]?.start == 240 else {
            throw StudioError(message: store.errorMessage ?? "Move failed")
        }
        precondition(!store.completeMediaDrop(token: second.token, destination: free) && store.project == moved)
        store.moveClip(clipId: first, targetTrackId: "v1", startFrame: 0)
        precondition(store.sequence?.clips == pair)
        guard let third = store.beginMediaDrag(asset), let next = at(240)?.destination,
              store.completeMediaDrop(token: third.token, destination: next) else {
            throw StudioError(message: store.errorMessage ?? "Second drop failed")
        }
        precondition(store.sequence?.clips.count == 4 && pair.allSatisfy { store.sequence?.clips[$0.key] == $0.value })
        store.undoLast()
        precondition(store.sequence?.clips == pair)
        store.toggleTrack(trackId: "a2", field: "locked")
        guard store.beginMediaDrag(asset) != nil else { throw StudioError(message: "Drag missing") }
        let locked = store.project
        precondition(at(0, row: 1)?.message.contains("locked") == true)
        precondition(at(0, row: 1)?.destination == nil && store.project == locked)
        store.toggleTrack(trackId: "a2", field: "locked")
        guard let last = store.beginMediaDrag(asset), let valid = at(240)?.destination else {
            throw StudioError(message: store.errorMessage ?? "Expected a valid pending drag")
        }
        store.createBranch("drop-check")
        precondition(store.activeBranch == "drop-check" && !store.completeMediaDrop(token: last.token, destination: valid))
        precondition(store.sequence?.clips == pair)
        print("Media Pool drop, linked alignment, return to zero, overlap, Undo and cut switch passed")
    }

    @MainActor
    static func verifyBranchImport() throws {
        let files = FileManager.default
        let root = files.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try files.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? files.removeItem(at: root) }
        let take = root.appendingPathComponent("Take #2.mov")
        let ffmpeg = Process()
        ffmpeg.executableURL = URL(fileURLWithPath: "/usr/bin/env")
        ffmpeg.arguments = ["ffmpeg", "-nostdin", "-v", "error", "-i",
            "OVP-Developer-Kit-v4/fixture/media/numbered.mov", "-f", "lavfi", "-i",
            "anoisesrc=r=48000:d=2:seed=42", "-t", "2", "-ac", "2", "-c:a", "pcm_s16le",
            "-c:v", "copy", take.path]
        try ffmpeg.run()
        ffmpeg.waitUntilExit()
        guard ffmpeg.terminationStatus == 0, let eng = ovp_engine_create() else {
            throw StudioError(message: "Could not prepare the test take")
        }
        try verifyMediaDrop(take, root: root)
        let proxies = DispatchQueue(label: "test.proxies")
        let portraits = DispatchQueue(label: "test.portraits")
        let store = StudioStore(engine: eng, proxyQueue: proxies, portraitQueue: portraits)
        defer { store.shutdownEngine() }
        let doc = root.appendingPathComponent("Review.ovp")
        store.createProject(at: doc)
        guard let main = store.project else { throw StudioError(message: store.errorMessage ?? "Create failed") }
        store.createBranch("draft")
        guard store.activeBranch == "draft" else { throw StudioError(message: "No private branch") }

        // Neither queued appends nor delayed previews may follow a UI branch switch.
        store.importMediaURL(take, autoAppend: true)
        store.importMediaURL(take, autoAppend: true)
        store.switchBranch("main")
        let deadline = Date().addingTimeInterval(30)
        var draft = try check(ovp_snapshot_json(eng, "draft"), ProjectModel.self)
        while draft.revision < 4, store.errorMessage == nil, Date() < deadline {
            RunLoop.main.run(until: Date().addingTimeInterval(0.05))
            draft = try check(ovp_snapshot_json(eng, "draft"), ProjectModel.self)
        }
        let after = try check(ovp_snapshot_json(eng, "main"), ProjectModel.self)
        guard after == main, store.project == main, store.errorMessage == nil, draft.assets.count == 2,
              let clips = draft.sequences[draft.mainSequenceId]?.clips.values, clips.count == 4,
              Set(clips.compactMap(\.linkGroup)).count == 2 else {
            throw StudioError(message: store.errorMessage ?? "A queued take was lost or crossed into main")
        }
        store.switchBranch("draft")
        while (store.filmstrips.count < 2 || store.waveforms.count < 2), Date() < deadline {
            RunLoop.main.run(until: Date().addingTimeInterval(0.05))
        }
        guard store.thumbnails.count == 2, store.filmstrips.count == 2, store.waveforms.count == 2,
              Set(store.proxyReadyByAsset.keys) == Set(draft.assets.keys) else {
            throw StudioError(message: "Draft media previews unavailable")
        }
        // Match the same source frame twice through the real edit command.
        guard let seq = store.sequence,
              let picture = seq.clips.first(where: { seq.tracks[$0.value.trackId]?.kind == "video" && $0.value.start == 0 }) else {
            throw StudioError(message: "No imported picture to match")
        }
        store.currentFrame = 7
        store.selectedClipId = picture.key
        let source = store.sourceViewer
        func matchFrame() throws {
            var completed = false
            store.editAction("matchFrame") { _ in completed = true }
            let limit = Date().addingTimeInterval(10)
            while (!completed || source.pending) && Date() < limit {
                RunLoop.main.run(until: Date().addingTimeInterval(0.02))
            }
            guard completed, !source.pending, source.image != nil, source.length > 20 else {
                throw StudioError(message: store.errorMessage ?? "Match Frame did not load the source")
            }
        }
        try matchFrame()
        let matched = source.frame
        source.lower = 3
        source.upper = 20
        source.media = "audio"
        source.videoTrack = seq.trackOrder.last { seq.tracks[$0]?.kind == "video" } ?? ""
        source.audioTrack = seq.trackOrder.last { seq.tracks[$0]?.kind == "audio" } ?? ""
        let targetVideo = source.videoTrack, targetAudio = source.audioTrack
        source.tags = "unsaved tag"
        source.bin = "pending bin"
        source.favorite = "select"
        try matchFrame()
        guard source.frame == matched, source.lower == 3, source.upper == 20,
              source.media == "audio", source.videoTrack == targetVideo, source.audioTrack == targetAudio,
              source.tags == "unsaved tag", source.bin == "pending bin", source.favorite == "select" else {
            throw StudioError(message: "Repeated Match Frame discarded source edits")
        }
        source.seek(matched + 3, store)
        try matchFrame()
        guard source.frame == matched, source.lower == 3, source.upper == 20,
              source.media == "audio", source.videoTrack == targetVideo, source.audioTrack == targetAudio,
              source.tags == "unsaved tag", source.bin == "pending bin", source.favorite == "select",
              let asset = source.asset else {
            throw StudioError(message: "Match Frame after a seek discarded source edits")
        }
        source.close()
        // The first preview cannot call back on the main actor until this
        // block yields. Arrow keys must seek relative to the matched frame.
        source.open(asset, at: matched, store: store)
        guard source.pending, source.key("arrowright", store: store), source.frame == matched + 1 else {
            throw StudioError(message: "Nudging while loading lost the matched frame")
        }
        let seekDeadline = Date().addingTimeInterval(5)
        while source.pending && Date() < seekDeadline {
            RunLoop.main.run(until: Date().addingTimeInterval(0.02))
        }
        guard !source.pending, source.frame == matched + 1, source.image != nil else {
            throw StudioError(message: "First preview replaced the latest requested frame")
        }
        source.close()
        // No panel is mounted. Cancelling leaves the current job intact,
        // and a new pending job starts from the store's completion callback.
        let ids = draft.assets.keys.sorted()
        // Hold the encoder queue to prove an editor request never waits for it.
        proxies.suspend()
        store.enqueueProxies(ids + ids)
        var response: [String: Any]?
        store.motionRequest(["action": "captions"]) { response = $0 }
        let editDeadline = Date().addingTimeInterval(5)
        while response == nil, Date() < editDeadline {
            RunLoop.main.run(until: Date().addingTimeInterval(0.05))
        }
        let independent = response?["tracks"] != nil && store.generatingProxyAssets == [ids[0]]
        proxies.resume()
        guard independent else { throw StudioError(message: "Editor request blocked by proxy generation") }
        precondition(store.pendingProxies.map(\.id) == [ids[1]])
        store.cancelPendingProxies()
        precondition(store.pendingProxies.isEmpty && store.generatingProxyAssets == [ids[0]])
        store.enqueueProxies(ids)
        let proxyDeadline = Date().addingTimeInterval(30)
        while !store.generatingProxyAssets.isEmpty, Date() < proxyDeadline {
            RunLoop.main.run(until: Date().addingTimeInterval(0.05))
        }
        guard store.pendingProxies.isEmpty, ids.allSatisfy({store.proxyReadyByAsset[$0] == true}) else {
            throw StudioError(message: store.errorMessage ?? "Batch did not finish away from Tools")
        }
        // Reproduce a long scan without depending on machine speed or a face model.
        portraits.suspend()
        store.createPortraitAlternate(follow: false)
        response = nil
        store.motionRequest(["action": "captions"]) { response = $0 }
        let portraitEditDeadline = Date().addingTimeInterval(5)
        while response == nil && Date() < portraitEditDeadline {
            RunLoop.main.run(until: Date().addingTimeInterval(0.02))
        }
        let editingDuringPortrait = response?["tracks"] != nil && store.creatingPortrait
        portraits.resume()
        guard editingDuringPortrait else { throw StudioError(message: "Portrait analysis blocked editor tools") }
        let portraitDeadline = Date().addingTimeInterval(15)
        while store.creatingPortrait && Date() < portraitDeadline {
            RunLoop.main.run(until: Date().addingTimeInterval(0.04))
        }
        guard store.activeBranch.hasPrefix("vertical_"), store.sequence?.width == 1080,
              store.sequence?.height == 1920, store.sequence?.clips.count == 4,
              store.switchBranch("draft"), store.project == draft else {
            throw StudioError(message: store.errorMessage ?? "Portrait alternate changed its source or failed to open")
        }
        // Use the real export queue while a different cut is selected. Both
        // jobs must resolve the pinned draft and its private media.
        let mix=root.appendingPathComponent("location.wav")
        let review=root.appendingPathComponent("review.mov")
        store.inFrame=4
        store.outFrame=9
        store.runExport(preset:"review-720",outPath:review.path,marked:true,queueOnly:true)
        store.deliveries.append(StudioStore.Delivery(audioKind:"mix",audioTarget:"",revision:draft.revision,branch:"draft",sequence:draft.mainSequenceId,path:mix.path,preset:"wav",start:-1,end:-1))
        defer {store.deliveries=[]}
        guard store.switchBranch("main") else {throw StudioError(message:"Unable to test queued draft")}
        store.startDeliveries()
        let deliveryDeadline=Date().addingTimeInterval(45)
        while store.isExporting && Date()<deliveryDeadline {
            RunLoop.main.run(until: Date().addingTimeInterval(0.05))
        }
        guard store.deliveries.map(\.status)==["Verified","Saved"],
              store.exportReport?.verifiedDecodedFrames==6,
              files.fileExists(atPath:review.path),files.fileExists(atPath:mix.path),
              (try Data(contentsOf:mix)).count>48_000*4,
              store.activeBranch=="main",store.project==main else {
            throw StudioError(message:store.errorMessage ?? "Mixed queue failed: \(store.deliveries.map(\.status))")
        }
        guard store.switchBranch("draft") else {throw StudioError(message:"Unable to resume draft")}
        store.seek(to: 36)
        store.inFrame = 15
        store.outFrame = 45
        store.jog(direction: 2)
        guard store.playing else { throw StudioError(message: "Could not start draft playback") }
        store.stageBranchSquashMerge("draft")
        guard store.activeBranch == "main", store.project == main, !store.playing,
              store.currentFrame == 0, store.inFrame == nil, store.outFrame == nil,
              let pid = store.selectedProposalId, store.activeReview?.proposalId == pid else {
            throw StudioError(message: store.errorMessage ?? "Merge did not open a clean review on main")
        }
        guard store.thumbnails.isEmpty, store.filmstrips.isEmpty,
              store.waveforms.isEmpty, store.proxyReadyByAsset.isEmpty else {
            throw StudioError(message: "Draft previews leaked into main")
        }
        store.compareProposalId = pid
        store.switchBranch("draft")
        guard store.activeReview == nil, store.compareProposalId == nil, store.selectedProposalId == nil else {
            throw StudioError(message: "Main review followed us back to the draft")
        }
        store.decideProposal(pid: pid, decision: "accept", reason: "Wrong cut")
        let untouched = try check(ovp_snapshot_json(eng, "main"), ProjectModel.self)
        guard untouched == main else { throw StudioError(message: "Approved a merge while viewing a private cut") }
        store.switchBranch("main")
        store.selectAndReviewProposal(pid)
        store.decideProposal(pid: pid, decision: "accept", reason: "Reviewed on main")
        guard store.project?.assets == draft.assets, store.project?.sequences == draft.sequences else {
            throw StudioError(message: store.errorMessage ?? "Approved cut differs from the draft")
        }
        store.undoLast()
        guard store.project?.assets == main.assets, store.project?.sequences == main.sequences else {
            throw StudioError(message: "Undo failed to restore the original main cut")
        }
        store.undoLast(redo: true)
        guard store.project?.assets == draft.assets, store.project?.sequences == draft.sequences else {
            throw StudioError(message: "Redo lost a take")
        }
        store.createBranch("narration")
        precondition(store.activeBranch == "narration")
        let interrupted = VoiceoverTake(url: mix, directory: store.projectDir, branch: store.activeBranch,
                                        start: 12, revision: store.project!.revision)
        interrupted.finish(.stopAndPlace, in: store)
        store.switchBranch("main")
        let voiceDeadline = Date().addingTimeInterval(10)
        while store.errorMessage?.contains("not placed") != true && Date() < voiceDeadline {
            RunLoop.main.run(until: Date().addingTimeInterval(0.05))
        }
        let withTake = try check(ovp_snapshot_json(eng, "narration"), ProjectModel.self)
        guard store.errorMessage?.contains("Media") == true, withTake.assets.count == draft.assets.count + 1,
              withTake.sequences == draft.sequences, store.project?.sequences == draft.sequences else {
            throw StudioError(message: store.errorMessage ?? "Missing voiceover placement warning")
        }
        guard store.switchBranch("narration") else { throw StudioError(message: "Missing narration") }
        store.acceptVoiceover(mix)
        try waitFor("voiceover retry") { store.voiceoverTakes.first?.placement != .placing }
        guard store.voiceoverTakes.first?.placement == .placed,
              store.project?.assets == withTake.assets, store.sequence?.clips.count == clips.count + 1 else {
            throw StudioError(message: store.errorMessage ?? "Retry imported or placed the same take twice")
        }
        guard store.switchBranch("main") else { throw StudioError(message: "Could not return to main") }
        try verifyFinish(store, doc: doc, mix: mix)
    }

    @MainActor
    static func waitFor(_ label: String, timeout: TimeInterval = 10, until done: () -> Bool) throws {
        let limit = Date().addingTimeInterval(timeout)
        while !done() && Date() < limit { RunLoop.main.run(until: Date().addingTimeInterval(0.02)) }
        if !done() { throw StudioError(message: "Timed out waiting for \(label)") }
    }

    // Continue the same imported edit through a voice take, caption round trip,
    // Save, a new engine session and a decoded picture + sound export.
    @MainActor
    static func verifyFinish(_ store: StudioStore, doc: URL, mix: URL) throws {
        let files = FileManager.default
        let folder = doc.appendingPathComponent("Voiceover")
        try files.createDirectory(at: folder, withIntermediateDirectories: true)
        let recording = folder.appendingPathComponent("take.wav")
        try files.copyItem(at: mix, to: recording)
        let before = store.project!
        let voice = VoiceoverTake(url: recording, directory: store.projectDir, branch: store.activeBranch,
                                  start: 4, revision: before.revision)
        voice.finish(.stopAndPlace, in: store)
        store.acceptVoiceover(recording)
        try store.discardVoiceover(recording)
        guard files.fileExists(atPath: recording.path) else { throw StudioError(message: "Discarded a pending take") }
        try waitFor("voice placement") { store.voiceoverTakes.last?.placement != .placing }
        store.acceptVoiceover(recording)
        guard store.voiceoverTakes.last?.placement == .placed,
              store.project?.assets.count == before.assets.count + 1,
              let sequence = store.sequence, let asset = store.voiceoverTakes.last?.importedAsset,
              sequence.clips.count == before.sequences[before.mainSequenceId]!.clips.count + 1,
              sequence.clips.values.filter({ $0.source.assetId == asset }).map({ clipFrameBounds($0, in: sequence).start }) == [4] else {
            throw StudioError(message: store.errorMessage ?? "Stop and Use take did not place exactly once")
        }
        try store.discardVoiceover(recording)

        func request(_ body: [String: Any]) throws -> [String: Any] {
            var response: [String: Any]?
            store.motionRequest(body) { response = $0 }
            try waitFor(body["action"] as! String) { response != nil }
            if let error = response?["error"] as? String { throw StudioError(message: error) }
            return response!
        }
        func captions() throws -> [[String: Any]] {
            let tracks = try request(["action": "captions"])["tracks"] as? [[String: Any]]
            guard let cues = tracks?.first?["cues"] as? [[String: Any]] else {
                throw StudioError(message: "No captions returned")
            }
            return cues
        }
        let srt = "1\n00:00:00,000 --> 00:00:01,000\nHello\n2\n00:00:01,000 --> 00:00:02,000\nworld"
        _ = try request(["action": "importCaptions", "text": srt])
        let original = try captions()
        guard original.count == 2 else { throw StudioError(message: "Merged adjacent SRT cues during import") }
        var draft = CaptionDraft()
        draft.select(original[0])
        let id = draft.id!
        _ = try request(["action": "mergeCaption", "clipId": id])
        draft.refresh(try captions())
        guard draft.text == "Hello\nworld", draft.end == (original[1]["end"] as! NSNumber).stringValue else {
            throw StudioError(message: "Stale correction fields after merge")
        }
        draft.text += "!"
        draft.refresh(try captions())
        _ = try request(draft.correction!)
        _ = try request(["action": "splitCaption", "clipId": id, "at": 12])
        draft.refresh(try captions())
        guard draft.end == "12", draft.text == "Hello\nworld!" else {
            throw StudioError(message: "Lost text or timing after split")
        }
        draft.text += "!"
        _ = try request(draft.correction!)
        let edited = try captions()
        guard edited.count == 2, edited[0]["text"] as? String == "Hello\nworld!!",
              edited[1]["text"] as? String == "Hello\nworld!" else {
            throw StudioError(message: "Corrections damaged the neighbouring cue")
        }
        draft.refresh([edited[1]])
        guard draft.correction == nil else { throw StudioError(message: "Correcting a deleted cue") }

        let expected = store.project!
        store.saveProject()
        try waitFor("Save") { store.statusMessage == "Project file saved" || store.errorMessage != nil }
        let saved = try JSONDecoder().decode(ProjectModel.self, from: Data(contentsOf: doc.appendingPathComponent("project.json")))
        guard saved == expected else { throw StudioError(message: "Saved edit differs from the timeline") }
        store.shutdownEngine()
        let reopened = StudioStore(engine: ovp_engine_create())
        defer { reopened.shutdownEngine() }
        reopened.openProject(at: doc)
        guard reopened.project == expected else { throw StudioError(message: "Reopening changed the cut") }
        let output = doc.deletingLastPathComponent().appendingPathComponent("proof.mov")
        reopened.inFrame = 4
        reopened.outFrame = 15
        reopened.runExport(preset: "review-720", outPath: output.path, marked: true)
        try waitFor("reopened movie export", timeout: 45) { !reopened.isExporting }
        guard reopened.exportReport?.verifiedDecodedFrames == 12, files.fileExists(atPath: output.path) else {
            throw StudioError(message: reopened.errorMessage ?? "Could not export the reopened edit")
        }
    }

    @MainActor
    static func verifyProjectReplacement() throws {
        let files = FileManager.default
        let root = files.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try files.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? files.removeItem(at: root) }
        let doc = root.appendingPathComponent("Test.ovp")
        let backup = root.appendingPathComponent("Test (Previous).ovp")
        let destination = NewProjectDestination()
        precondition(destination.responds(to: NSSelectorFromString("panel:validateURL:error:")))
        guard let eng = ovp_engine_create() else { throw StudioError(message: "No engine") }
        let store = StudioStore(engine: eng)
        defer { store.shutdownEngine() }
        try destination.panel(destination, validate: doc)
        precondition(destination.replacement == nil)
        store.createProject(at: doc)
        guard let oldID = store.project?.projectId else { throw StudioError(message: store.errorMessage ?? "Create failed") }
        let media = Data("keep this footage".utf8)
        try media.write(to: doc.appendingPathComponent("media/shot.mov"))
        // A plain create must still refuse a collision without confirmation.
        store.createProject(at: doc)
        precondition(store.errorMessage != nil && store.project?.projectId == oldID)
        try destination.panel(destination, validate: doc)
        guard let existing = destination.replacement else { throw StudioError(message: "Replace not recognized") }
        let edit = store.commitOperations(description: "Rename", operations: [["op":"project.rename", "name":"Old cut"]])
        precondition(edit)
        store.currentFrame = 72
        store.createProject(at: doc, replacing: existing)
        guard store.errorMessage == nil, let fresh = store.project else {
            throw StudioError(message: store.errorMessage ?? "Replace failed")
        }
        precondition(fresh.projectId != oldID && fresh.revision == 0 && fresh.name == "Test")
        precondition(store.currentFrame == 0 && store.history.isEmpty && store.grants.isEmpty)
        let saved = try Data(contentsOf: backup.appendingPathComponent("media/shot.mov"))
        precondition(saved == media && !files.fileExists(atPath: doc.appendingPathComponent("media/shot.mov").path))
        store.openProject(at: backup)
        precondition(store.project?.projectId == oldID && store.project?.name == "Old cut" && store.project?.revision == 1)
        store.openProject(at: doc)
        precondition(store.project?.projectId == fresh.projectId)
        // A stale approval must not replace the new occupant of the same path.
        store.createProject(at: doc, replacing: existing)
        precondition(store.errorMessage != nil && store.project?.projectId == fresh.projectId)

        let current = try ProjectReplacement(existingAt: doc)!
        enum Failure: Error { case open }
        do {
            _ = try current.replace(at: doc) { staged in
                try files.createDirectory(at: staged, withIntermediateDirectories: false)
            } open: { _ -> Void in throw Failure.open }
            preconditionFailure("Expected open failure")
        } catch Failure.open {}
        precondition(current.matches(doc) && existing.matches(backup))
        store.createProject(at: doc, replacing: current)
        precondition(store.errorMessage == nil && existing.matches(backup))
        precondition(current.matches(root.appendingPathComponent("Test (Previous 2).ovp")))
        let link = root.appendingPathComponent("Alias.ovp")
        try files.createSymbolicLink(at: link, withDestinationURL: doc)
        let folder = root.appendingPathComponent("Other.ovp")
        try files.createDirectory(at: folder, withIntermediateDirectories: false)
        for unsafeTarget in [link, folder] {
            do {
                try destination.panel(destination, validate: unsafeTarget)
                preconditionFailure("Offered to replace a link or ordinary folder")
            } catch { precondition(destination.replacement == nil) }
        }
    }

    /// Exercise the actual store actions with a locked paired sound track.
    @MainActor
    static func verifyEditing() throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let file = URL(fileURLWithPath: "OVP-Developer-Kit-v4/fixture/project.json")
        var doc = try JSONSerialization.jsonObject(with: Data(contentsOf: file)) as! [String: Any]
        var sequence = (doc["sequences"] as! [String: [String: Any]])["main"]!
        var video = (sequence["clips"] as! [String: [String: Any]])["opening"]!
        video["linkGroup"] = "paired"
        var sound = video
        sound["trackId"] = "a1"
        sound["length"] = 144 * 2002
        sound["source"] = ["kind":"asset", "assetId":"roll", "streamId":"audio"]
        sequence["clips"] = ["opening":video, "voice":sound]
        var tracks = sequence["tracks"] as! [String: Any]
        tracks["a1"] = ["name":"Sound", "kind":"audio","locked":true,"enabled":true,
                        "mix":["gainDb":0,"pan":0]] as [String: Any]
        sequence["tracks"] = tracks
        sequence["trackOrder"] = ["v1","a1"]
        doc["sequences"] = ["main":sequence]
        var asset = (doc["assets"] as! [String: [String: Any]])["roll"]!
        var streams = asset["streams"] as! [String: Any]
        streams["audio"] = ["kind":"audio","index":1,"sampleRate":48000,"channels":2,
                            "layout":"stereo","timeBase":["n":1,"d":48000],
                            "duration":["n":10,"d":1]] as [String: Any]
        asset["streams"] = streams
        doc["assets"] = ["roll":asset]
        try JSONSerialization.data(withJSONObject: doc).write(to: dir.appendingPathComponent("project.json"))
        guard let eng = ovp_engine_create() else { throw StudioError(message: "No engine") }
        let store = StudioStore(engine: eng)
        defer { store.shutdownEngine() }
        let initial = try check(ovp_open_project_json(eng, dir.path), OpenProjectPayload.self)
        store.project = initial.project
        store.projectDir = dir.path
        store.rippleMode = false
        let actions: [() -> Void] = [
            { store.moveClip(clipId:"opening", targetTrackId:"v1", startFrame:8) },
            { store.trimClip(clipId:"opening", edge:"tail", deltaFrames:-8) },
            { store.splitClip(clipId:"opening", atFrame:48) },
            { store.removeClip(clipId:"opening") }
        ]
        for action in actions {
            store.errorMessage = nil
            action()
            let full = try check(ovp_snapshot_json(eng, "main"), ProjectModel.self)
            guard store.errorMessage != nil, full == initial.project else {
                throw StudioError(message:"A blocked linked edit changed the project or failed silently")
            }
        }
        store.selectClip("opening", extending: false)
        store.selectClip("voice", extending: true)
        store.errorMessage = nil
        store.removeSelection()
        let unchanged = try check(ovp_snapshot_json(eng, "main"), ProjectModel.self)
        guard unchanged == initial.project, store.errorMessage != nil,
              store.isClipSelected("opening"), store.isClipSelected("voice") else {
            throw StudioError(message: "Blocked multi-selection must retain both clips and selection")
        }
        store.selectClip("opening", extending: false)
        for i in 1...4 {
            guard store.commitOperations(description:"Rename", operations:[[
                "op":"clip.rename", "sequenceId":"main","clipId":"opening","name":"Cut \(i)"
            ]]) else { throw StudioError(message: store.errorMessage ?? "Rename failed") }
        }
        for (redo, index) in [(false,3), (false,2), (true,3), (true,4)] {
            store.undoLast(redo: redo)
            guard store.sequence?.clips["opening"]?.name == "Cut \(index)" else {
                throw StudioError(message: store.errorMessage ?? "Unexpected Undo/Redo target")
            }
        }
        guard store.commitOperations(description:"Unlock sound", operations:[[
            "op":"track.lock", "sequenceId":"main","trackId":"a1","locked":false
        ]]) else { throw StudioError(message: store.errorMessage ?? "Unlock failed") }
        store.selectClip("opening", extending: false)
        store.selectClip("voice", extending: true)
        let rev = store.project!.revision
        store.removeSelection()
        guard store.sequence?.clips.isEmpty == true, store.project!.revision == rev + 1 else {
            throw StudioError(message: "Selection removal must be one transaction")
        }
        store.undoLast()
        guard store.sequence?.clips.count == 2 else {
            throw StudioError(message: "One Undo must restore the full selection")
        }
        // Exercise the same four intents on tracks that can be edited.
        for (index, action) in actions.enumerated() {
            store.errorMessage = nil
            let before = store.project!.revision
            action()
            let full = try check(ovp_snapshot_json(eng, "main"), ProjectModel.self)
            guard full.revision == before + 1, let clips = store.sequence?.clips,
                  full == store.project, store.errorMessage == nil else {
                throw StudioError(message: store.errorMessage ?? "Linked intent \(index) failed")
            }
            if index <= 2 {
                let length = [144, 136, 40][index]
                guard clips["opening"]?.start == 8, clips["voice"]?.start == 8 * 2002,
                      clips["opening"]?.length == Int64(length),
                      clips["voice"]?.length == Int64(length * 2002),
                      clips.count == (index == 2 ? 4 : 2) else {
                    throw StudioError(message: "Linked intent \(index) changed sync")
                }
            } else {
                guard clips.count == 2, clips["opening"] == nil, clips["voice"] == nil,
                      let video = clips.values.first(where: { $0.trackId == "v1" }),
                      let audio = clips.values.first(where: { $0.trackId == "a1" }),
                      video.start == 48, audio.start == 48 * 2002,
                      video.linkGroup != nil, video.linkGroup == audio.linkGroup else {
                    throw StudioError(message: "Linked removal crossed a split")
                }
            }
        }
        store.undoLast()
        let beforeSplice = store.sequence!.clips
        guard beforeSplice.count == 4 else { throw StudioError(message: "Undo lost a linked pair") }
        store.stageRemoveTranscriptRange(startFrame: 44, endFrame: 51, label: "Crosses a cut")
        guard store.errorMessage != nil, store.proposals.isEmpty else {
            throw StudioError(message: "A transcript range across a cut must not stage a partial word")
        }
        store.stageRemoveTranscriptRange(startFrame: 20, endFrame: 24, label: "Remove filler")
        guard let pending = store.selectedProposalId, store.sequence?.clips == beforeSplice else {
            throw StudioError(message: store.errorMessage ?? "Transcript review did not stage")
        }
        store.decideProposal(pid: pending, decision: "accept", reason: "QA")
        let spliced = store.sequence!.clips
        let pairs = Dictionary(grouping: spliced.values, by: { $0.linkGroup })
        guard spliced.count == 6, pairs.count == 3, pairs[nil] == nil,
              pairs.values.allSatisfy({ $0.count == 2 }),
              spliced.values.contains(where: { $0.trackId == "v1" && $0.start == 20 && $0.length == 24 }),
              spliced.values.contains(where: { $0.trackId == "a1" && $0.start == 20 * 2002 && $0.length == 24 * 2002 }) else {
            throw StudioError(message: store.errorMessage ?? "Transcript ripple lost picture/sound pairing")
        }
        store.undoLast()
        guard store.sequence?.clips == beforeSplice else {
            throw StudioError(message: "Undo did not restore transcript cut")
        }
    }

    /// Focused grouped-selection checks: one-transaction move/trim with link sync,
    /// sample-exact audio edges, lock refusal, single-undo restore, mixed-value flow.
    @MainActor
    static func verifyGroupedSelection() throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let file = URL(fileURLWithPath: "OVP-Developer-Kit-v5/examples/project.json")
        var doc = try JSONSerialization.jsonObject(with: Data(contentsOf: file)) as! [String: Any]
        var sequence = (doc["sequences"] as! [String: [String: Any]])["main"]!
        var video = (sequence["clips"] as! [String: [String: Any]])["opening"]!
        video["linkGroup"] = "paired"
        var sound = video
        sound["trackId"] = "a1"
        // A lav mic can be offset between video frame boundaries.
        sound["start"] = 337
        sound["length"] = 144 * 2002
        sound["source"] = ["kind":"asset", "assetId":"roll", "streamId":"audio"]
        sequence["clips"] = ["opening":video, "voice":sound]
        var tracks = sequence["tracks"] as! [String: Any]
        tracks["a1"] = ["name":"Sound", "kind":"audio","locked":false,"enabled":true,
                        "mix":["gainDb":0,"pan":0]] as [String: Any]
        sequence["tracks"] = tracks
        sequence["trackOrder"] = ["v1","a1"]
        doc["sequences"] = ["main":sequence]
        var asset = (doc["assets"] as! [String: [String: Any]])["roll"]!
        var streams = asset["streams"] as! [String: Any]
        streams["audio"] = ["kind":"audio","index":1,"sampleRate":48000,"channels":2,
                            "layout":"stereo","timeBase":["n":1,"d":48000],
                            "duration":["n":10,"d":1]] as [String: Any]
        asset["streams"] = streams
        doc["assets"] = ["roll":asset]
        try JSONSerialization.data(withJSONObject: doc).write(to: dir.appendingPathComponent("project.json"))
        guard let eng = ovp_engine_create() else { throw StudioError(message: "No engine") }
        let store = StudioStore(engine: eng)
        defer { store.shutdownEngine() }
        let initial = try check(ovp_open_project_json(eng, dir.path), OpenProjectPayload.self)
        store.project = initial.project
        store.projectDir = dir.path
        store.rippleMode = false

        func snapshot() throws -> ProjectModel {
            try check(ovp_snapshot_json(eng, "main"), ProjectModel.self)
        }
        func frameSeq(_ full: ProjectModel) -> SequenceModel { full.sequences["main"]! }
        let source = frameSeq(initial.project).clips["opening"]!
        store.setClipPlayback("opening", freeze: false)
        let reversed = try snapshot()
        guard frameSeq(reversed).clips["opening"]?.speed.n == -1 else {
            throw StudioError(message: store.errorMessage ?? "Reverse direction failed")
        }
        store.setClipPlayback("opening", freeze: false)
        store.currentFrame = 12
        store.setClipPlayback("opening", freeze: true)
        let frozen = try snapshot()
        guard frameSeq(frozen).clips["opening"]?.speed.n == 0 else {
            throw StudioError(message: store.errorMessage ?? "Freeze failed")
        }
        _ = store.commitOperations(description:"Restore source timing", operations:[[
            "op":"clip.playback", "sequenceId":"main", "clipId":"opening",
            "sourceIn":["n":source.sourceIn.n,"d":source.sourceIn.d], "speed":["n":1,"d":1]
        ]])
        store.routeAudio("a1", bus: "dialogue")
        store.routeAudio("a1", layout: "mono")
        let routed = try snapshot()
        guard case .object(let graph) = frameSeq(routed).extensions?["ovp.routing"],
              case .object(let routes) = graph["tracks"], case .object(let a1) = routes["a1"],
              a1["output"] == .string("dialogue"), a1["layout"] == .string("mono") else {
            throw StudioError(message: store.errorMessage ?? "V5 routing failed")
        }
        fputs("Verified V5 reverse, freeze and audio routing through the native store.\n", stderr)
        // Multi-select picture + linked sound, then one grouped move.
        store.selectClip("opening", extending: false)
        store.selectClip("voice", extending: true)
        var rev = store.project!.revision
        store.moveSelectedClips(primaryClipId: "opening", targetTrackId: "v1", newStartFrame: 8)
        var full = try snapshot()
        guard full.revision == rev + 1, store.errorMessage == nil,
              full == store.project else {
            throw StudioError(message: store.errorMessage ?? "Grouped move was not one transaction")
        }
        guard let v = frameSeq(full).clips["opening"], let a = frameSeq(full).clips["voice"],
              clipFrameBounds(v, in: frameSeq(full)).start == 8,
              a.start == 337 + frameSample(8, fps: frameSeq(full).fps) else {
            throw StudioError(message: "Grouped move lost picture/sound sync")
        }
        store.undoLast()
        full = try snapshot()
        guard frameSeq(full).clips.count == 2,
              clipFrameBounds(frameSeq(full).clips["opening"]!, in: frameSeq(full)).start == 0 else {
            throw StudioError(message: "One Undo must restore the full grouped move")
        }
        store.linkSelectionEnabled = false
        store.selectClip("voice", extending: false)
        store.moveClip(clipId: "voice", targetTrackId: "a1", startFrame: 1)
        guard store.sequence?.clips["voice"]?.start == 337 + 2002 else {
            throw StudioError(message: "Direct audio move quantized the microphone offset")
        }
        store.undoLast()
        store.linkSelectionEnabled = true
        // One grouped tail trim keeps both sides in sync at sample-exact edges.
        store.selectClip("opening", extending: false)
        store.selectClip("voice", extending: true)
        rev = store.project!.revision
        store.trimSelectedClips(primaryClipId: "opening", edge: "tail", deltaFrames: -8)
        full = try snapshot()
        guard full.revision == rev + 1, store.errorMessage == nil else {
            throw StudioError(message: store.errorMessage ?? "Grouped trim was not one transaction")
        }
        guard let v2 = frameSeq(full).clips["opening"], let a2 = frameSeq(full).clips["voice"],
              v2.length == 136, a2.length == 136 * 2002 else {
            throw StudioError(message: "Grouped trim broke sound sync")
        }
        store.undoLast()
        full = try snapshot()
        guard frameSeq(full).clips["voice"]?.length == 144 * 2002 else {
            throw StudioError(message: "One Undo must restore the full grouped trim")
        }
        // A locked partner blocks the whole grouped edit: no rev change, selection kept.
        guard store.commitOperations(description: "Lock sound", operations: [[
            "op": "track.lock", "sequenceId": "main", "trackId": "a1", "locked": true
        ]]) else { throw StudioError(message: store.errorMessage ?? "Lock failed") }
        store.selectClip("opening", extending: false)
        store.selectClip("voice", extending: true)
        rev = store.project!.revision
        store.errorMessage = nil
        store.moveSelectedClips(primaryClipId: "opening", targetTrackId: "v1", newStartFrame: 16)
        full = try snapshot()
        guard full.revision == rev, store.errorMessage != nil,
              store.isClipSelected("opening"), store.isClipSelected("voice") else {
            throw StudioError(message: "Locked grouped move must refuse atomically and keep selection")
        }
        guard store.commitOperations(description: "Unlock sound", operations: [[
            "op": "track.lock", "sequenceId": "main", "trackId": "a1", "locked": false
        ]]) else { throw StudioError(message: store.errorMessage ?? "Unlock failed") }
        // Mixed-value inspector: split picture into two video halves, diverge one
        // param, see Mixed, apply once across both (engine rejects video FX on audio).
        let beforeSplit = Set(store.sequence!.clips.keys)
        store.selectClip("opening", extending: false)
        store.splitClip(clipId: "opening", atFrame: 48)
        guard store.errorMessage == nil,
              let rightId = store.sequence?.clips.first(where: { !beforeSplit.contains($0.key) && $0.value.trackId == "v1" })?.key else {
            throw StudioError(message: store.errorMessage ?? "Split for mixed test failed")
        }
        func putExposure(_ clipId: String, stops: Double) throws {
            guard store.commitOperations(description: "Grade \(clipId)", operations: [[
                "op": "effect.put", "sequenceId": "main", "clipId": clipId, "effectId": "fx_\(clipId)",
                "effect": ["type": "color.exposure", "version": "1.0.0", "enabled": true, "params": ["stops": stops]],
                "index": 0
            ]]) else { throw StudioError(message: store.errorMessage ?? "effect.put failed for \(clipId)") }
        }
        try putExposure("opening", stops: 0.5)
        try putExposure(rightId, stops: 1.5)
        store.selectClip("opening", extending: false)
        store.selectClip(rightId, extending: true)
        var state = store.selectionEffectParamState(effectType: "color.exposure", param: "stops")
        guard state.uniform == nil, state.carriers == 2 else {
            throw StudioError(message: "Diverged stops must read Mixed across 2 carriers")
        }
        rev = store.project!.revision
        store.applyEffectParamAcrossSelection(effectType: "color.exposure", param: "stops", value: 0.75)
        state = store.selectionEffectParamState(effectType: "color.exposure", param: "stops")
        full = try snapshot()
        guard full.revision == rev + 1, state.uniform == 0.75, store.errorMessage == nil else {
            throw StudioError(message: store.errorMessage ?? "Across-selection apply was not one atomic edit")
        }
        fputs("Grouped selection checks passed (move/trim/lock/mixed each one transaction).\n", stderr)
    }

    /// Scale probe for the new selection helpers: 3000 linked clips, half selected,
    /// expansion + shared-effect scan over the real store code must stay interactive.
    @MainActor
    static func verifyGroupedSelectionScale() throws {
        let fps = WireRational(n: 48000, d: 2002)
        let order = ["v0", "v1", "a0", "a1"]
        var tracks: [String: TrackModel] = [:]
        for tid in order {
            tracks[tid] = TrackModel(name: tid, kind: tid.hasPrefix("a") ? "audio" : "video",
                                     locked: false, enabled: true, mix: nil)
        }
        var clips: [String: ClipModel] = [:]
        for i in 0..<3000 {
            let tid = order[i % 4]
            let isAudio = tid.hasPrefix("a")
            clips["c\(i)"] = ClipModel(
                name: "c\(i)", trackId: tid,
                source: ClipSourceModel(kind: "asset", assetId: "roll",
                                        streamId: isAudio ? "audio" : "video",
                                        brief: nil, text: nil, styleId: nil),
                start: isAudio ? Int64(i) * 2002 : Int64(i), length: isAudio ? 2002 : 1,
                sourceIn: WireRational(n: 0, d: 1), speed: WireRational(n: 1, d: 1),
                enabled: true, effects: [:], effectOrder: [],
                linkGroup: "g\(i / 2)", fades: nil)
        }
        let store = StudioStore()
        store.project = ProjectModel(
            format: "ovp.project", schemaVersion: "4", projectId: "scale", revision: 0,
            name: "scale", blendSpace: "linear", audioRate: 48000, mainSequenceId: "main",
            assets: [:],
            sequences: ["main": SequenceModel(name: "main", fps: fps, width: 1920, height: 1080,
                                              trackOrder: order, tracks: tracks, clips: clips,
                                              transitions: [:])],
            styles: nil)
        store.selectedClipId = "c0"
        store.otherSelectedClips = Set((0..<3000).filter { $0 % 2 == 0 }.map { "c\($0)" })
        let t0 = now()
        let expanded = store.expandedSelectionIds(store.allSelectedClipIds())
        let shared = store.selectionEffectTypes()
        let ms = now() - t0
        guard expanded.count == 3000 else {
            throw StudioError(message: "Link expansion covered \(expanded.count)/3000 clips")
        }
        guard shared.isEmpty else {
            throw StudioError(message: "Effect scan found phantom carriers")
        }
        guard ms < 500 else {
            throw StudioError(message: "Selection helpers too slow at scale (\(ms)ms)")
        }
        fputs("Grouped selection scale probe passed (3000 clips, \(String(format: "%.2f", ms))ms).\n", stderr)
    }

    @MainActor
    static func run() throws {
        try verifyProjectReplacement()
        try verifyBranchImport()
        try verifyEditing()
        try verifyGroupedSelection()
        try verifyGroupedSelectionScale()
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let file = URL(fileURLWithPath: "OVP-Developer-Kit-v5/examples/project.json")
        var doc = try JSONSerialization.jsonObject(with: Data(contentsOf: file)) as! [String: Any]
        var seq = (doc["sequences"] as! [String: [String: Any]])["main"]!
        var clip = (seq["clips"] as! [String: [String: Any]])["opening"]!
        var clips: [String: Any] = [:]
        let frames = 86314
        for i in 0..<10000 {
            let start = i == 0 ? 0 : 144 + (i-1) * (frames-144) / 9999
            let end = 144 + i * (frames-144) / 9999
            clip["start"] = start
            clip["length"] = end - start
            clips["c\(i)"] = clip
        }
        seq["clips"] = clips
        doc["sequences"] = ["main": seq]
        try JSONSerialization.data(withJSONObject: doc).write(to: root.appendingPathComponent("project.json"))
        guard let eng = ovp_engine_create() else { throw StudioError(message: "No engine") }
        defer { ovp_engine_destroy(eng) }
        let initial = try check(ovp_open_project_json(eng, root.path), OpenProjectPayload.self)
        struct CreatedBranch: Decodable { let branchId: String }
        let branch = try check(ovp_branch_create_json(eng, "alternate", "main"), CreatedBranch.self)
        let app = NSApplication.shared
        app.setActivationPolicy(.accessory)
        app.finishLaunching()
        let store = StudioStore()
        store.project = initial.project
        store.selectedClipId = "c0"
        store.activeSidebarTab = .transcript
        var words = [TranscriptWord]()
        for i in Int64(0)..<100000 {
            let first = i * 1728, last = first + 1728
            words.append(TranscriptWord(id: "w\(i)", text: i % 30 == 0 ? "um" : "label",
                startSec: Double(first)/48000, endSec: Double(last)/48000,
                startSample: first, endSample: last, startFrame: i*86314/100000,
                endFrame: (i+1)*86314/100000, confidence: 1))
        }
        store.transcriptWords = words
        let size = NSRect(x: 0, y: 0, width: 1440, height: 640)
        let window = NSWindow(contentRect: size, styleMask: [.borderless], backing: .buffered, defer: false)
        let host = NSHostingView(rootView: HStack(spacing: 0) {
            SidebarPanelsView(store: store).frame(width: 320)
            MultitrackTimelineView(store: store)
        }.frame(width: 1440, height: 640))
        host.frame = size
        window.contentView = host
        window.setFrameOrigin(NSPoint(x: (NSScreen.screens.map { $0.frame.minX }.min() ?? 0) - 2000, y: 0))
        window.orderBack(nil)
        defer { window.orderOut(nil) }
        RunLoop.main.run(until: Date().addingTimeInterval(0.08))
        guard let bitmap = host.bitmapImageRepForCachingDisplay(in: size) else {
            throw StudioError(message: "AppKit offscreen rendering unavailable")
        }
        @discardableResult
        func draw() -> Double {
            RunLoop.main.run(until: Date().addingTimeInterval(0.001))
            host.layoutSubtreeIfNeeded()
            window.displayIfNeeded()
            CATransaction.flush()
            let submitted = now()
            // Preserve the full bitmap timing as well as the cost before readback.
            host.cacheDisplay(in: size, to: bitmap)
            return submitted
        }
        draw()
        let before = bitmap.tiffRepresentation
        var clicks = [Double](), commits = [Double]()
        var clickFlush = [Double](), receiptFlush = [Double](), capture = [Double]()
        for i in 0..<21 {
            try autoreleasepool {
                let candidate = Int64(42 + (i * 47) % 163)
                let expected = store.snapFrame(candidate).frame
                let point = NSPoint(x: 320+216+CGFloat(candidate)*store.pixelsPerFrame, y: size.height-14)
                let t = now()
                for event in [NSEvent.EventType.leftMouseDown, .leftMouseDragged, .leftMouseUp] {
                    guard let mouse = NSEvent.mouseEvent(with: event, location: point, modifierFlags: [],
                        timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
                        context: nil, eventNumber: i+1, clickCount: 1, pressure: 1) else {
                        throw StudioError(message: "Could not create mouse event")
                    }
                    window.sendEvent(mouse)
                }
                let submitted = draw()
                clickFlush.append(submitted - t)
                capture.append(now() - submitted)
                guard store.currentFrame == expected else {
                    throw StudioError(message: "Ruler expected frame \(expected), received \(store.currentFrame)")
                }
                clicks.append(now()-t)
                if i == 0 && before == bitmap.tiffRepresentation {
                    throw StudioError(message: "Playhead did not redraw")
                }
                let name = "Updated \(i)"
                let op = ["op":"clip.rename","clipId":"c0","sequenceId":"main","name":name]
                let tx: [String: Any] = ["apiVersion":initial.project.schemaVersion,"projectId":"film",
                    "branchId":"main","baseRevision":i,"transactionId":"uibench\(i)",
                    "description":name,"operations":[op]]
                let json = String(decoding: try JSONSerialization.data(withJSONObject:tx), as:UTF8.self)
                let receipt = try check(ovp_commit_tx_json(eng, json), ReceiptModel.self)
                if i == 0 || i == 20 {
                    let history = try check(ovp_history_list_json(eng, "main", 50), [ReceiptModel].self)
                    guard history.last == receipt else { throw StudioError(message: "Receipt missing from history") }
                }
                let t2 = now()
                guard store.updateClips(receipt, engine: eng) else {
                    throw StudioError(message: "Missing change set for adjacent clip rename")
                }
                receiptFlush.append(draw() - t2)
                commits.append(now()-t2)
                guard store.project?.revision == receipt.revision, store.selectedClip?.name == name else {
                    throw StudioError(message: "Stale linked model")
                }
            }
        }
        let full = try check(ovp_snapshot_json(eng, "main"), ProjectModel.self)
        guard full == store.project else { throw StudioError(message: "Incremental view diverged from snapshot") }
        let comparison = try check(ovp_branch_compare_json(eng, branch.branchId, "main"), BranchCompareModel.self)
        guard comparison.pathCount == 1, comparison.branchHeadRevision == 0,
              comparison.changes.first?.path == "/sequences/main/clips/c0/name",
              comparison.targetHeadRevision == 21 else { throw StudioError(message: "Branch model mismatch") }
        let report: [String: Any] = ["clips":10000,"transcriptLabels":words.count,"frames":frames,
            "input":"NSWindow local ruler events",
            "scope":"AppKit offscreen timeline and transcript panel. Receipt to verified clip update and redraw. Excludes media, other inspectors and display scanout.",
            "firstClickMs":clicks[0],"warmClickP95Ms":clicks.dropFirst().sorted()[18],
            "firstReceiptToDrawMs":commits[0],"warmReceiptToDrawP95Ms":commits.dropFirst().sorted()[18],
            "warmClickToFlushP95Ms":clickFlush.dropFirst().sorted()[18],
            "warmReceiptToFlushP95Ms":receiptFlush.dropFirst().sorted()[18],
            "firstClickToFlushMs":clickFlush[0],"firstReceiptToFlushMs":receiptFlush[0],
            "warmClickBitmapCaptureP95Ms":capture.dropFirst().sorted()[18],
            "warmIterations":20]
        print(String(decoding: try JSONSerialization.data(withJSONObject: report, options: [.prettyPrinted, .sortedKeys]), as: UTF8.self))
    }
}
