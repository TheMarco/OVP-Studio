import SwiftUI
import AppKit
import QuartzCore
import Metal
import UniformTypeIdentifiers
import COvpEngine

struct StudioError: Error {
    let message: String
}

/// Thread-safe generation coalescer so rapid scrubbing/dragging only decodes & presents the latest frame!
final class RenderTicketCoalescer: @unchecked Sendable {
    private let lock = NSLock()
    private var latestTicket: UInt64 = 0

    func issue() -> UInt64 {
        lock.lock()
        latestTicket &+= 1
        let t = latestTicket
        lock.unlock()
        return t
    }

    func isCurrent(_ ticket: UInt64) -> Bool {
        lock.lock()
        let cur = (ticket == latestTicket)
        lock.unlock()
        return cur
    }
}

private final class LayerLease: @unchecked Sendable {
    let layer: CAMetalLayer
    init(_ layer: CAMetalLayer) { self.layer = layer }
}

private final class SummaryRequest: Sendable {
    let tickets: RenderTicketCoalescer
    let ticket: UInt64
    init(_ tickets: RenderTicketCoalescer, _ ticket: UInt64) {
        self.tickets = tickets
        self.ticket = ticket
    }
    var current: Bool { tickets.isCurrent(ticket) }
}

private struct MixInputs: Equatable {
    let branch: String
    let sequence: String
    let end: Int64
    let sequences: [String: SequenceModel]
    let assets: [String: AssetModel]

    init(_ project: ProjectModel, _ branch: String, _ end: Int64) {
        self.branch = branch
        self.sequence = project.mainSequenceId
        self.end = end
        var sources = Set<String>()
        self.sequences = project.sequences.mapValues { source in
            var seq = source
            seq.markers = nil
            seq.tracks = source.tracks.filter { $0.value.kind == "audio" }
            seq.trackOrder = source.trackOrder.filter { seq.tracks[$0] != nil }
            seq.clips = source.clips.filter { seq.tracks[$0.value.trackId] != nil }
            seq.transitions = source.transitions.filter { seq.clips[$0.value.left] != nil }
            sources.formUnion(seq.clips.values.compactMap { $0.source.assetId })
            return seq
        }
        self.assets = project.assets.filter { sources.contains($0.key) }
    }
}

@Observable
@MainActor
final class StudioStore {
    // Engine opaque handle
    private var engine: OpaquePointer?
    init(engine: OpaquePointer? = nil,
         proxyQueue: DispatchQueue = DispatchQueue(label: "org.ovp.studio.media.proxies", qos: .utility),
         portraitQueue: DispatchQueue = DispatchQueue(label: "org.ovp.studio.media.portrait", qos: .utility)) {
        self.engine = engine
        self.proxyQueue = proxyQueue
        self.portraitQueue = portraitQueue
    }
    private var loadingAudio = Set<String>()
    private var mediaSources: [String: AssetModel] = [:]
    private let mediaTickets = RenderTicketCoalescer()
    private var mediaTicket: UInt64 = 0
    private let summaryQueue = DispatchQueue(label: "org.ovp.studio.audio.summary", qos: .utility)
    private var requestedMix: MixInputs?
    private var completedMix: MixInputs?
    private let audioSummaryTicket = RenderTicketCoalescer()
    weak var activeMetalLayer: CAMetalLayer?

    // Dedicated high-priority background Metal render queue (never stalls SwiftUI MainActor!)
    private let metalRenderQueue = DispatchQueue(label: "org.ovp.studio.metal.render", qos: .userInteractive)
    private let proxyQueue: DispatchQueue
    private let portraitQueue: DispatchQueue
    private let derivativeQueue = DispatchQueue(label: "org.ovp.studio.media.derivatives", qos: .utility)
    private let fileQueue = DispatchQueue(label: "org.ovp.studio.files", qos: .userInitiated)
    private let exportQueue = DispatchQueue(label: "org.ovp.studio.export", qos: .userInitiated)
    private let audioQueue = DispatchQueue(label: "org.ovp.studio.audio", qos: .userInteractive)
    private var transportGeneration = 0
    private var fileTasks = 0
    var dragCancelled = false
    var exportProgress = 0
    private var exportTimer: Timer?
    private let coalescer = RenderTicketCoalescer()

    // Core OVP State
    var projectDir: String = "" {
        didSet {
            if projectDir != oldValue { transcriptWords = []; transcriptSearch = ""; selectedClipId = nil; agentRequests = []; lastRequestPairingId = nil; grants = []; agentFeedback = nil; agentError = nil }
        }
    }
    @ObservationIgnored var mediaDrag: MediaPlacement?
    private(set) var timelineIndex = TimelineIndex(nil)
    var project: ProjectModel? {
        didSet { timelineIndex = TimelineIndex(sequence) }
    }
    var inspect: InspectModel?
    private(set) var activeBranch = "main"
    private(set) var originalAgentAccess = true

    @discardableResult
    func setOriginalAgentAccess(_ enabled: Bool, viewing branch: String? = nil) -> Bool {
        guard let eng = engine else { return false }
        let updated = enabled ? ovp_agent_original_access(eng, true) : ovp_agent_watch_draft(eng, branch ?? activeBranch)
        guard updated else {
            errorMessage = "Could not change agent access for this cut."
            return false
        }
        originalAgentAccess = enabled
        return true
    }
    var registry: [String: InspectorEffectSpec] = [:]
    var history: [ReceiptModel] = []
    var proposals: [ProposalModel] = []
    var grants: [GrantModel] = []
    var agentRequests: [AgentRequest] = []
    private(set) var lastRequestPairingId: String?
    private(set) var reviewingImport: String?
    var agentFeedback: String?
    var agentError: String?
    var bridgeError: String?
    var installedAgents: Set<AgentClient> = []
    var agentProjectName: String {
        let folder = URL(fileURLWithPath: projectDir).lastPathComponent
        return folder.hasSuffix(".ovp") ? folder : project?.name ?? "this project"
    }
    var waveforms: [String: WaveformTileModel] = [:]
    var thumbnails: [String: NSImage] = [:]
    var filmstrips: [String: [NSImage]] = [:]
    var audioAnalysis: AudioAnalysisModel?
    var branchCompare: BranchCompareModel?

    // Selection, Drag Preview & Review State
    var selectedClipId: String? = "c1" {
        didSet { otherSelectedClips.removeAll() }
    }
    var otherSelectedClips: Set<String> = []
    func isClipSelected(_ id: String) -> Bool { selectedClipId == id || otherSelectedClips.contains(id) }

    func selectClip(_ id: String, extending: Bool) {
        guard extending, let primary = selectedClipId, sequence?.clips[primary] != nil else {
            selectedClipId = id
            return
        }
        var selected = otherSelectedClips
        selected.insert(primary)
        if selected.remove(id) == nil { selected.insert(id) }
        selectedClipId = selected.contains(id) ? id : selected.sorted().first
        if let primary = selectedClipId { selected.remove(primary) }
        otherSelectedClips = selected
    }

    func removeSelection() {
        guard let primary = selectedClipId, let project, let seq = sequence else { return }
        guard !otherSelectedClips.isEmpty else { removeClip(clipId: primary); return }
        var ids = otherSelectedClips.union([primary])
        if linkSelectionEnabled {
            let groups = Set(ids.compactMap { seq.clips[$0]?.linkGroup })
            for (id, clip) in seq.clips {
                if let group = clip.linkGroup, groups.contains(group) { ids.insert(id) }
            }
        }
        // A single writer transaction keeps locks and ripple edits atomic.
        let ordered = ids.filter { seq.clips[$0] != nil }.sorted {
            let a = seq.clips[$0]!, b = seq.clips[$1]!
            if a.trackId != b.trackId { return a.trackId < b.trackId }
            if a.start != b.start { return a.start > b.start }
            return $0 < $1
        }
        let ops: [[String: Any]] = ordered.map { id in
            ["op":"clip.remove", "sequenceId":project.mainSequenceId, "clipId":id, "mode":rippleMode ? "ripple" : "lift"]
        }
        if commitOperations(description:"Remove \(ops.count) selected clips", operations:ops) { selectedClipId = nil }
    }

    // MARK: - Grouped Multi-Selection Edits (one atomic transaction/undo)

    /// Primary + explicitly multi-selected ids that still exist in the sequence.
    func allSelectedClipIds() -> [String] {
        guard let seq = sequence else { return [] }
        var ids: [String] = []
        if let p = selectedClipId, seq.clips[p] != nil { ids.append(p) }
        for id in otherSelectedClips.sorted() where seq.clips[id] != nil && id != selectedClipId {
            ids.append(id)
        }
        return ids
    }

    /// Explicit selection plus linked partners when Link Selection is on.
    func expandedSelectionIds(_ ids: [String]) -> [String] {
        guard let seq = sequence else { return [] }
        var set = Set(ids.filter { seq.clips[$0] != nil })
        if linkSelectionEnabled {
            let groups = Set(set.compactMap { seq.clips[$0]?.linkGroup })
            if !groups.isEmpty {
                for (id, clip) in seq.clips {
                    if let g = clip.linkGroup, groups.contains(g) { set.insert(id) }
                }
            }
        }
        return set.sorted()
    }

    private func linkedAudioPrimaryBlocked(seq: SequenceModel, primaryClipId: String) -> Bool {
        guard linkSelectionEnabled,
              let clip = seq.clips[primaryClipId],
              seq.tracks[clip.trackId]?.kind != "video",
              clip.linkGroup != nil else { return false }
        errorMessage = "Edit the linked picture, or turn off Link Selection to edit sound alone."
        return true
    }

    private func lockedTrackForGroupedEdit(seq: SequenceModel, ids: [String], targetTrackId: String? = nil) -> String? {
        for id in ids {
            if let clip = seq.clips[id], seq.tracks[clip.trackId]?.locked == true { return clip.trackId }
        }
        if let t = targetTrackId, seq.tracks[t]?.locked == true { return t }
        return nil
    }

    // Use the same picture edge as the single linked intent. Audio can be
    // offset by a fraction of a frame (or several frames) from that edge.
    private func linkedPictures(_ seq: SequenceModel, ids: [String], primary: String) -> [String: ClipModel] {
        guard linkSelectionEnabled else { return [:] }
        var pictures: [String: ClipModel] = [:]
        for id in ids {
            if let clip = seq.clips[id], let group = clip.linkGroup,
               seq.tracks[clip.trackId]?.kind == "video", pictures[group] == nil || id == primary {
                pictures[group] = clip
            }
        }
        return pictures
    }

    /// Move every selected clip (plus linked partners) by the primary's frame delta in one transaction.
    /// Audio destinations use sample-exact frame mapping; others keep their own tracks.
    func moveSelectedClips(primaryClipId: String, targetTrackId: String, newStartFrame: Int64) {
        guard let proj = project, let seq = sequence, let primary = seq.clips[primaryClipId] else { return }
        guard !linkedAudioPrimaryBlocked(seq: seq, primaryClipId: primaryClipId) else { return }
        var ids = Set(allSelectedClipIds())
        ids.insert(primaryClipId)
        let expanded = expandedSelectionIds(Array(ids))
        guard !expanded.isEmpty else { return }
        if let locked = lockedTrackForGroupedEdit(seq: seq, ids: expanded, targetTrackId: targetTrackId) {
            errorMessage = "Track \(locked) is locked — unlock it to move the selection."
            return
        }
        let primaryKind = seq.tracks[primary.trackId]?.kind
        if seq.tracks[targetTrackId]?.kind != primaryKind {
            errorMessage = "Move stays on the same track kind (video→video, audio→audio)."
            return
        }
        let pBounds = clipFrameBounds(primary, in: seq)
        var delta = max(0, newStartFrame) - pBounds.start
        let anchors = linkedPictures(seq, ids: expanded, primary: primaryClipId)
        func origin(_ clip: ClipModel) -> Int64 {
            if seq.tracks[clip.trackId]?.kind != "audio" { return clip.start }
            return clip.linkGroup.flatMap { anchors[$0]?.start } ?? sampleToFrame(clip.start, fps: seq.fps)
        }
        for id in expanded {
            guard let clip = seq.clips[id] else { continue }
            let from = origin(clip)
            let earliest = seq.tracks[clip.trackId]?.kind == "audio"
                ? audioEndFrame(frameSample(from, fps: seq.fps) - clip.start, fps: seq.fps) : 0
            delta = max(delta, earliest - from)
        }
        if delta == 0 && targetTrackId == primary.trackId { return }
        // Apply in travel order: the leading edge moves first in the direction of travel.
        let ordered = expanded.sorted {
            let a = clipFrameBounds(seq.clips[$0]!, in: seq).start
            let b = clipFrameBounds(seq.clips[$1]!, in: seq).start
            if a != b { return delta >= 0 ? a > b : a < b }
            return $0 < $1
        }
        var ops: [[String: Any]] = []
        for id in ordered {
            guard let c = seq.clips[id] else { continue }
            let from = origin(c)
            let destTrack = (id == primaryClipId) ? targetTrackId : c.trackId
            let destNative: Int64 = seq.tracks[destTrack]?.kind == "audio"
                ? c.start + frameSample(from + delta, fps: seq.fps) - frameSample(from, fps: seq.fps) : c.start + delta
            ops.append(["op": "clip.move", "sequenceId": proj.mainSequenceId,
                        "clipId": id, "trackId": destTrack, "start": destNative])
        }
        _ = commitOperations(description: "Move \(ops.count) selected clips \(delta >= 0 ? "+" : "")\(delta)f",
                             operations: ops, gestureID: dragAnchor?.id)
    }

    /// Trim every selected clip (plus linked partners) by the same frame delta in one transaction.
    /// Audio deltas convert at sample-exact frame boundaries; the edit aborts when any clip would collapse.
    func trimSelectedClips(primaryClipId: String, edge: String, deltaFrames: Int64) {
        guard let proj = project, let seq = sequence, seq.clips[primaryClipId] != nil else { return }
        guard deltaFrames != 0 else { return }
        guard !linkedAudioPrimaryBlocked(seq: seq, primaryClipId: primaryClipId) else { return }
        var ids = Set(allSelectedClipIds())
        ids.insert(primaryClipId)
        let expanded = expandedSelectionIds(Array(ids))
        guard !expanded.isEmpty else { return }
        if let locked = lockedTrackForGroupedEdit(seq: seq, ids: expanded) {
            errorMessage = "Track \(locked) is locked — unlock it to trim the selection."
            return
        }
        for id in expanded.sorted() {
            guard let c = seq.clips[id] else { continue }
            let b = clipFrameBounds(c, in: seq)
            let newLen = edge == "head" ? b.end - (b.start + deltaFrames) : (b.end + deltaFrames) - b.start
            if newLen <= 0 {
                errorMessage = "Trim would collapse \(id) — shorten the drag."
                return
            }
        }
        var ops: [[String: Any]] = []
        let anchors = linkedPictures(seq, ids: expanded, primary: primaryClipId)
        for id in expanded.sorted() {
            guard let c = seq.clips[id] else { continue }
            let reference = c.linkGroup.flatMap { anchors[$0] } ?? c
            let b = clipFrameBounds(reference, in: seq)
            let isAudio = seq.tracks[c.trackId]?.kind == "audio"
            let deltaNative: Int64
            if isAudio {
                let from = edge == "head" ? b.start : b.end
                deltaNative = frameSample(from + deltaFrames, fps: seq.fps) - frameSample(from, fps: seq.fps)
            } else {
                deltaNative = deltaFrames
            }
            ops.append(["op": "clip.trim", "sequenceId": proj.mainSequenceId, "clipId": id,
                        "edge": edge, "delta": deltaNative, "mode": rippleMode ? "ripple" : "place"])
        }
        _ = commitOperations(description: "Trim \(ops.count) selected clips \(edge) \(deltaFrames > 0 ? "+" : "")\(deltaFrames)f",
                             operations: ops, gestureID: dragAnchor?.id)
    }

    /// Effect types across the expanded selection with carrier counts, primary's order first.
    func selectionEffectTypes() -> [(type: String, carriers: Int)] {
        guard let seq = sequence else { return [] }
        let ids = expandedSelectionIds(allSelectedClipIds())
        var counts: [String: Int] = [:]
        var order: [String] = []
        if let p = selectedClipId, let clip = seq.clips[p] {
            for fxId in clip.effectOrder {
                if let t = clip.effects[fxId]?.type, !order.contains(t) { order.append(t) }
            }
        }
        for id in ids {
            guard let clip = seq.clips[id] else { continue }
            for t in Set(clip.effects.values.map { $0.type }) {
                counts[t, default: 0] += 1
                if !order.contains(t) { order.append(t) }
            }
        }
        return order.map { ($0, counts[$0, default: 0]) }
    }

    /// Uniform value of an effect param across the selection, or nil while values are mixed.
    /// Returns how many selected clips carry that effect type.
    func selectionEffectParamState(effectType: String, param: String, localFrame: Int64? = nil) -> (uniform: Double?, carriers: Int) {
        guard let seq = sequence else { return (nil, 0) }
        let ids = expandedSelectionIds(allSelectedClipIds())
        var values: [Double] = []
        var carriers = 0
        for id in ids {
            guard let clip = seq.clips[id],
                  let fxId = clip.effectOrder.first(where: { clip.effects[$0]?.type == effectType }),
                  let raw = clip.effects[fxId]?.params[param] else { continue }
            carriers += 1
            let at = localFrame ?? localEffectTime(clip)
            let keys = extractKeyframes(from: raw)
            values.append(keys.isEmpty ? (raw.doubleValue ?? 0) : evaluateParamValue(raw, at: at, default: raw.doubleValue ?? 0))
        }
        guard carriers > 0 else { return (nil, 0) }
        let first = values[0]
        return (values.allSatisfy { abs($0 - first) < 1e-9 } ? first : nil, carriers)
    }

    /// Apply one edited inspector parameter across selected clips carrying that effect type, atomically.
    func applyEffectParamAcrossSelection(effectType: String, param: String, value: Double) {
        guard let proj = project, let seq = sequence else { return }
        let ids = expandedSelectionIds(allSelectedClipIds())
        if let locked = lockedTrackForGroupedEdit(seq: seq, ids: ids) {
            errorMessage = "Track \(locked) is locked — unlock it to grade the selection."
            return
        }
        var ops: [[String: Any]] = []
        for id in ids.sorted() {
            guard let clip = seq.clips[id],
                  let fxId = clip.effectOrder.first(where: { clip.effects[$0]?.type == effectType }) else { continue }
            let localF = localEffectTime(clip)
            let keys = extractKeyframes(from: clip.effects[fxId]?.params[param])
            let wireVal: Any
            if !keys.isEmpty {
                wireVal = settingKeyframe(keys, at: localF, value: value)
            } else {
                wireVal = value
            }
            ops.append(["op": "effect.param", "sequenceId": proj.mainSequenceId, "clipId": id,
                        "effectId": fxId, "param": param, "value": wireVal])
        }
        guard !ops.isEmpty else {
            errorMessage = "No selected clip carries \(effectType) — add it to the selection first."
            return
        }
        _ = commitOperations(description: "Set \(param) on \(ops.count) selected clips", operations: ops)
    }
    private(set) var participants: [Collaborator] = []
    var showAgentPreviews = true
    private var dragAnchor: (id: String, revision: Int64)?
    private var pendingSlipIds = Set<String>()
    private var eventCursors: [String: String] = [:]
    private var needsTimelineSync = false
    var dragPreview: TimelineDragPreview? = nil {
        didSet {
            if let drag = dragPreview, oldValue == nil, let project {
                let id = "drag_" + UUID().uuidString
                dragAnchor = (id, project.revision)
                var ids = Set(isClipSelected(drag.activeClipId) ? allSelectedClipIds() : [])
                ids.insert(drag.activeClipId)
                if let group = drag.linkGroup, let sequence {
                    for (key, clip) in sequence.clips where clip.linkGroup == group { ids.insert(key) }
                }
                collaboration("begin", ["gestureId": id, "transactionId": id, "clipIds": ids.sorted()])
            } else if dragPreview == nil, let anchor = dragAnchor {
                dragAnchor = nil
                if !pendingSlipIds.contains(anchor.id) { collaboration("end", ["gestureId": anchor.id]) }
            }
        }
    }

    private struct LiveStatus: Decodable {
        struct Event: Decodable { let event: String; let actor: String }
        let participants: [Collaborator]
        let revision: Int64
        let events: [Event]?
        let eventCursor: String
        let eventsResyncRequired: Bool?
    }
    private func collaboration(_ command: String, _ fields: [String: Any] = [:]) {
        guard let engine, let project else { return }
        var request = fields
        request["action"] = "collaboration"
        request["command"] = command
        request["projectId"] = project.projectId
        if command == "status" {
            request["gestureId"] = dragAnchor?.id
            request["sinceEvent"] = eventCursors[activeBranch]
        }
        guard let data = try? JSONSerialization.data(withJSONObject: request),
              let input = String(data: data, encoding: .utf8) else { return }
        let raw = callFfiRaw { ovp_studio_request_json(engine, input, activeBranch) }
        switch decodeFfi(raw, as: LiveStatus.self) {
        case .success(let result):
            if participants != result.participants { participants = result.participants }
            if command == "status" {
                eventCursors[activeBranch] = result.eventCursor
                // The regular refresh loop waits for playback and gestures.
                if result.eventsResyncRequired == true || result.revision != project.revision {
                    needsTimelineSync = true
                }
                if result.events?.contains(where: { $0.event == "conflict.detected" && $0.actor != "human" }) == true {
                    statusMessage = "An agent edit conflicted with the current cut."
                }
            }
        case .failure(let error):
            if command == "status" {
                if !participants.isEmpty { participants = [] }
            } else { errorMessage = error.message }
        }
    }

    func controlParticipant(_ agent: Collaborator, _ command: String) {
        if command == "disconnect" {
            guard let id = agent.pairingId else { return }
            let alert = NSAlert()
            alert.messageText = "Disconnect \(agent.label)?"
            alert.informativeText = "This revokes access to every cut in this project. Saved edits stay in place. Reconnecting requires approval."
            alert.addButton(withTitle: "Keep connected")
            alert.addButton(withTitle: "Disconnect")
            guard alert.runModal() == .alertSecondButtonReturn,
                  participants.contains(where: { $0.pairingId == id }) else { return }
            revokeAgentGrant(pairingId: id)
            if let agentError { errorMessage = agentError }
            collaboration("status")
            return
        }
        collaboration(command, ["actor": agent.actor, "runId": agent.runId])
    }
    var selectedProposalId: String?
    var activeReview: ReviewResultModel?
    var activeDraftOverlays: [ProposalDraftOverlay] = []
    var compareProposalId: String?
    var compareWipeFraction: Float = 0.50

    // Transport & Live Meters
    var currentFrame: Int64 = 24
    var playing: Bool = false
    var playbackRate: Double = 1.0
    var loopEnabled: Bool = false
    var inFrame: Int64?
    var outFrame: Int64?
    var markedFrameCount: Int64? {
        guard let start = inFrame, let end = outFrame, start <= end else { return nil }
        return end - start + 1
    }
    var peakL: Float = -96
    var peakR: Float = -96
    var holdL: Float = -96
    var holdR: Float = -96
    var masterClipped: Bool = false

    // GPU Telemetry
    var gpuTelemetry: MetalPresentTelemetry?

    // UI Workspace Controls
    var workspaceMode: WorkspaceMode = .edit
    var activeTool: EditTool = .select
    let sourceViewer = SourceViewer()
    var activeSidebarTab: SidebarTab = .media {
        didSet { if activeSidebarTab != .media { sourceViewer.stop() } }
    }
    var activeRightTab: RightPanelTab = .review
    var monitorOverlayMode: MonitorOverlayMode = .none
    var timeFormat: TimeDisplayFormat = .smpte
    var rippleMode: Bool = true
    var linkSelectionEnabled: Bool = true
    var snapEnabled: Bool = true
    var beatSnap = "Beats"
    var musicMarkers: [TimelineMarker] {
        (sequence?.markers ?? [:]).filter { $0.key.hasPrefix("music_beat_") }.map(\.value)
    }

    func motionRequest(_ body: [String: Any], done: @escaping ([String: Any]) -> Void) {
        let slip = (body["action"] as? String) == "slip" ? dragAnchor : nil
        let slipRevision = slip?.revision
        var request = body
        if let slipRevision { request["gestureRevision"] = slipRevision }
        guard let ptr = engine, let proj = project,
              let data = try? JSONSerialization.data(withJSONObject: request),
              let input = String(data: data, encoding: .utf8) else { done([:]); return }
        let address = Int(bitPattern: ptr)
        let branch = activeBranch, directory = projectDir, revision = slipRevision ?? proj.revision
        let projectID = proj.projectId
        if let slip { pendingSlipIds.insert(slip.id) }
        derivativeQueue.async { [weak self] in
            let raw = Self.takeCString(ovp_studio_request_json(OpaquePointer(bitPattern: address), input, branch))
            Task { @MainActor [weak self] in
                guard let self else { return }
                // A slip finishes asynchronously, after pointer-up. Release
                // protection once its commit or cancellation is known.
                defer {
                    if let slip, self.pendingSlipIds.remove(slip.id) != nil,
                       self.dragAnchor?.id != slip.id, self.activeBranch == branch,
                       self.projectDir == directory, self.project?.projectId == projectID {
                        self.collaboration("end", ["gestureId": slip.id])
                    }
                }
                // For a slip the reducer checks the original revision and all
                // linked dependencies. A refresh may already show a later head.
                @MainActor func stillApplicable() -> Bool {
                    self.activeBranch == branch && self.projectDir == directory &&
                    self.project?.projectId == projectID && (slipRevision != nil || self.project?.revision == revision)
                }
                guard stillApplicable() else {
                    done(["error":"Project changed. Run again on the current edit."]); return
                }
                guard let envelope = try? JSONSerialization.jsonObject(with: Data(raw.utf8)) as? [String: Any],
                      let result = envelope["data"] as? [String: Any] else {
                    if case .failure(let err) = self.decodeFfi(raw, as: AnyCodable.self) {
                        done(["error":err.message])
                    } else { done(["error":"Could not read analysis."]) }
                    return
                }
                var report = result["report"] as? [String: Any] ?? [:]
                if let tx = result["transaction"] as? [String: Any],
                   let ops = tx["operations"] as? [[String: Any]] {
                    guard (tx["baseRevision"] as? Int64) == revision else {
                        done(["error":"The timeline changed during analysis. Inspect it and try again."]); return
                    }
                    if let preview=result["preview"] as? [String:Any] {
                        guard self.confirmEdit(preview) else {done(["cancelled":true]);return}
                        guard stillApplicable() else {
                            done(["error":"The cut changed while previewing. Try again."]);return
                        }
                    }
                    if !self.commitOperations(description:tx["description"] as? String ?? "Motion", operations:ops, baseRevision: revision, gestureID: slip?.id) {
                        done(["error":self.errorMessage ?? "Unable to apply changes."]); return
                    }
                    if let id = report["clipId"] as? String { self.selectedClipId = id }
                    report["applied"] = true
                }
                done(report)
            }
        }
    }
    var showDraftOverlay: Bool = true
    var showSafeGuides: Bool = true
    var showTimecodeHud: Bool = true
    var showLeftSidebar: Bool = true
    var showRightSidebar: Bool = true
    var pixelsPerFrame: CGFloat = 3.6
    var trackHeight: CGFloat = 72

    // Sheets & Feedback
    struct ShaderReview: Identifiable {
        let id = UUID()
        let url: URL
    }
    var shaderToReview: ShaderReview?
    var showSettingsSheet = false
    var showExportSheet: Bool = false
    var showShaderSheet = false
    var showPairingSheet: Bool = false
    var showNewBranchSheet: Bool = false
    var rejectTargetProposalId: String?
    var preflight: PreflightModel?
    private(set) var exportCheckFailure: String?
    var exportReport: ExportReportModel?
    var isExporting: Bool = false
    var statusMessage: String = "Ready"
    var errorMessage: String?

    // Track #2: Live SQLite WAL Watcher & On-Device Transcript Editing
    private(set) var transcriptIndex = TranscriptIndex([])
    private(set) var filteredWords: [TranscriptWord] = []
    var transcriptWords: [TranscriptWord] = [] {
        didSet {
            transcriptIndex = TranscriptIndex(transcriptWords)
            filteredWords = transcriptIndex.filter(transcriptWords, query: transcriptSearch)
        }
    }
    var isTranscribing: Bool = false
    var transcriptSearch: String = "" {
        didSet { filteredWords = transcriptIndex.filter(transcriptWords, query: transcriptSearch) }
    }
    var externalWalSyncActive: Bool = false

    // Track #3: Live Metal GPU Video Scopes, CoreText Titles & VideoToolbox ProRes Proxies
    var videoScopes: VideoScopesData?
    var activeScopeMode: ScopeMode = .parade
    var useProxies: Bool = false
    var proxyReadyByAsset: [String: Bool] = [:]
    private(set) var generatingProxyAssets: Set<String> = []
    private(set) var pendingProxies: [(id: String, source: String)] = []
    private(set) var proxyFailures: [String: String] = [:]
    private(set) var proxyMessage = ""
    var showAddTitleSheet: Bool = false
    var lastLossReport: LossReportModel?
    var showLossReportSheet: Bool = false
    var showSuiteSheet: Bool = false
    var jobRecords: [JobRecordModel] = []
    var ocioInfo: OcioLoadedModel?
    var verifiedPlugins: [VerifiedPluginModel] = []

    private var playbackTimer: Timer?
    private var walWatchTimer: Timer?
    private var lastExternalFingerprint: ExternalChangesModel?
    private var loadingFilmstrips: Set<String> = []
    private let scopeCoalescer = RenderTicketCoalescer()

    var sequence: SequenceModel? {
        guard let p = project else { return nil }
        return p.sequences[p.mainSequenceId]
    }

    var totalFrames: Int64 {
        project == nil ? 360 : timelineIndex.duration
    }

    var selectedClip: ClipModel? {
        guard let seq = sequence, let cid = selectedClipId else { return nil }
        return seq.clips[cid]
    }

    var activeVideoClipAtPlayhead: (id: String, clip: ClipModel)? {
        guard let seq = sequence else { return nil }
        if let cid = selectedClipId, let c = seq.clips[cid], seq.tracks[c.trackId]?.kind == "video" {
            return (cid, c)
        }
        return visibleVideoClipAtPlayhead
    }

    // A frame handoff targets the visible picture even if an off-screen
    // clip is still selected in the inspector.
    var visibleVideoClipAtPlayhead: (id: String, clip: ClipModel)? {
        guard let seq = sequence else { return nil }
        for tid in seq.trackOrder.reversed() {
            guard seq.tracks[tid]?.kind == "video", seq.tracks[tid]?.enabled == true else { continue }
            for span in timelineIndex.visible(tid, in: currentFrame..<(currentFrame + 1)) {
                if let clip = seq.clips[span.id], clip.enabled { return (span.id, clip) }
            }
        }
        return nil
    }

    var pendingProposalCount: Int {
        proposals.filter { $0.status == "pending" }.count
    }

    // MARK: - Lifecycle

    var canLeaveProject: Bool {
        fileTasks == 0 && !isExporting && !isTranscribing && reviewingImport == nil && dragPreview == nil
    }

    private(set) var isDemo = false

    func bootEngine() {
        guard engine == nil else { return }
        engine = ovp_engine_create()
        guard engine != nil else { errorMessage = "Studio couldn’t start the editing engine."; return }
        loadRegistry()
    }

    func parkProject() {
        stopTransport()
        walWatchTimer?.invalidate()
        walWatchTimer = nil
        externalWalSyncActive = false
        agentRequests = []
        activeMetalLayer = nil
        _ = coalescer.issue()
        _ = scopeCoalescer.issue()
        _ = audioSummaryTicket.issue()
        requestedMix = nil
        metalRenderQueue.sync {}
        audioQueue.sync {}
    }

    func focusProject(from previous: StudioStore?, connectAgents: Bool) {
        guard let engine else { return }
        if connectAgents {
            let raw = callFfiRaw { ovp_mcp_focus_json(engine, previous?.engine) }
            switch decodeFfi(raw, as: Bool.self) {
            case .success: bridgeError = nil
            case .failure(let error): bridgeError = agentSetupMessage(error)
            }
        }
        guard project != nil else { return }  // The Projects screen owns the idle listener.
        refreshAll()
        currentFrame = min(currentFrame, max(0, totalFrames - 1))
        startExternalWalWatcher()
        presentCurrentFrame()
    }

    func shutdownEngine() {
        mediaDrag = nil
        _ = audioSummaryTicket.issue()
        importTimer?.invalidate()
        importTimer = nil
        playbackTimer?.invalidate()
        playbackTimer = nil
        walWatchTimer?.invalidate()
        walWatchTimer = nil
        externalWalSyncActive = false
        _ = coalescer.issue()
        if let eng = engine {
            _ = callFfiRaw { ovp_transport_set_json(eng, false, currentFrame, "main", activeBranch) }
            metalRenderQueue.sync {
                // Drain in-flight GPU work before destroying engine handle
            }
            exportTimer?.invalidate()
            _ = ovp_export_progress(eng, true)
            audioQueue.sync {}
            fileQueue.sync {}
            exportQueue.sync {}
            _ = mediaTickets.issue()
            derivativeQueue.sync {}
            proxyQueue.sync {}
            portraitQueue.sync {}
            summaryQueue.sync {}
            ovp_engine_destroy(eng)
            engine = nil
        }
    }

    /// Watches the app-data journal via SQLite WAL every 600ms so proposals staged by external
    /// Claude/Cursor ovp-mcp agents pop into OVP Studio immediately with zero manual refresh!
    private func startExternalWalWatcher() {
        walWatchTimer?.invalidate()
        externalWalSyncActive = true
        walWatchTimer = Timer.scheduledTimer(withTimeInterval: 0.6, repeats: true) { [weak self] _ in
            Task { @MainActor [weak self] in
                guard let self, self.externalWalSyncActive, let eng = self.engine else { return }
                self.collaboration("status")
                self.pollAgentRequests()
                guard !self.playing, self.dragPreview == nil else { return }
                if self.needsTimelineSync {
                    self.needsTimelineSync = false
                    self.refreshAll()
                    self.presentCurrentFrame()
                }
                let engAddr = UInt(bitPattern: eng)
                let br = self.activeBranch, directory = self.projectDir
                self.derivativeQueue.async { [weak self] in
                    let engPtr = OpaquePointer(bitPattern: engAddr)
                    let raw = Self.takeCString(ovp_poll_external_changes_json(engPtr, br))
                    guard case .success(let fp) = Self.decodeFfiStatic(raw, as: ExternalChangesModel.self) else { return }
                    Task { @MainActor [weak self] in
                        guard let self, self.externalWalSyncActive, self.projectDir == directory, self.activeBranch == br, self.dragPreview == nil, !self.playing else { return }
                        if let edit = fp.external, let digest = edit.digest,
                           digest != self.lastExternalFingerprint?.external?.digest {
                            self.statusMessage = edit.status == "pending"
                                ? "Saved in local history. Updating project.json…"
                                : "External edits detected. Use File → Review Project File…"
                        }
                        if fp.external?.status == "current", self.lastExternalFingerprint?.external?.status == "pending" {
                            self.statusMessage = "Project file saved"
                        }
                        guard let prev = self.lastExternalFingerprint else {
                            self.lastExternalFingerprint = fp
                            if self.project?.revision != fp.revision {
                                self.refreshAll()
                                self.presentCurrentFrame()
                            }
                            return
                        }
                        var current = fp
                        current.external = prev.external
                        if current != prev {
                            let newPending = fp.pendingIds.filter { !prev.pendingIds.contains($0) }
                            self.lastExternalFingerprint = fp
                            self.refreshAll()
                            self.presentCurrentFrame()
                            if let firstNew = newPending.first {
                                // Announce the proposal without replacing the editor's selection, panel or viewer.
                                self.statusMessage = "External MCP agent staged \(firstNew) — ready for review"
                            } else if fp.revision != prev.revision {
                                self.statusMessage = "Project updated · r\(fp.revision)"
                            } else if fp.branchCount != prev.branchCount {
                                self.statusMessage = "Project updated · \(fp.branchCount) cuts"
                            }
                        }
                        self.lastExternalFingerprint = fp
                    }
                }
            }
        }
    }

    func reviewProjectFile() {
        guard let eng = engine else { return }
        let raw = callFfiRaw { ovp_poll_external_changes_json(eng, "main") }
        guard case .success(let fp) = decodeFfi(raw, as: ExternalChangesModel.self),
              let edit = fp.external else { return }
        guard let digest = edit.digest, let revision = edit.expectedRevision else {
            statusMessage = "Project file matches the journal"
            return
        }
        let alert = NSAlert()
        alert.messageText = edit.status == "pending" ? "Project file pending" : "Review changes to project.json"
        alert.informativeText = edit.diagnostic ?? "Journal revision \(revision). The original file is preserved in history."
        var actions = [""]
        alert.addButton(withTitle: "Cancel")
        func add(_ title: String, _ action: String) {
            alert.addButton(withTitle: title)
            actions.append(action)
        }
        if edit.status == "pending" {
            add("Retry Save", "retry")
        } else {
            if edit.status == "review" {
                let scroll = NSScrollView(frame: NSRect(x: 0, y: 0, width: 480, height: 180))
                scroll.hasVerticalScroller = true
                let text = NSTextView(frame: scroll.bounds)
                text.isEditable = false
                if let data = raw.data(using: .utf8),
                   let env = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                   let payload = env["data"] as? [String: Any],
                   let external = payload["external"] as? [String: Any],
                   let diff = external["changes"],
                   let formatted = try? JSONSerialization.data(withJSONObject: diff, options: [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes]) {
                    text.string = String(decoding: formatted, as: UTF8.self)
                }
                scroll.documentView = text
                alert.accessoryView = scroll
                if edit.fileRevision == revision { add("Apply to Original Cut", "import") }
                add("Import as Alternate Cut", "branch")
            }
            add("Restore Journal Copy", "restore")
        }
        let index = alert.runModal().rawValue - NSApplication.ModalResponse.alertFirstButtonReturn.rawValue
        guard index > 0, actions.indices.contains(index) else { return }
        let response = callFfiRaw { ovp_resolve_external_json(eng, actions[index], digest, revision) }
        if case .success(let result) = decodeFfi(response, as: ExternalResolution.self) {
            refreshAll()
            presentCurrentFrame()
            statusMessage = result.pending ?? "Saved \(result.branchId ?? "main") at revision \(result.revision)"
        }
    }

    // MARK: - FFI Decoding Helpers

    private nonisolated static func takeCString(_ ptr: UnsafeMutablePointer<CChar>?) -> String {
        guard let ptr else { return #"{"ok":false,"error":{"code":"IO_FAILURE","message":"null pointer"}}"# }
        let s = String(cString: ptr)
        ovp_string_free(ptr)
        return s
    }

    private func callFfiRaw(_ body: () -> UnsafeMutablePointer<CChar>?) -> String {
        Self.takeCString(body())
    }

    private nonisolated static func decodeFfiStatic<T: Decodable>(_ raw: String, as type: T.Type) -> Result<T, StudioError> {
        guard let data = raw.data(using: .utf8) else { return .failure(StudioError(message: "invalid utf8")) }
        do {
            let env = try JSONDecoder().decode(FfiEnvelope<T>.self, from: data)
            if env.ok, let d = env.data {
                return .success(d)
            }
            let code = env.error?.code ?? "ERROR"
            let msg = env.error?.message ?? "Unknown engine error"
            return .failure(StudioError(message: "[\(code)] \(msg)"))
        } catch {
            return .failure(StudioError(message: "Decode error: \(error.localizedDescription)"))
        }
    }

    private func decodeFfi<T: Decodable>(_ raw: String, as type: T.Type) -> Result<T, StudioError> {
        Self.decodeFfiStatic(raw, as: type)
    }

    private func loadRegistry() {
        let raw = callFfiRaw { ovp_inspector_registry_json() }
        if case .success(let reg) = decodeFfi(raw, as: [String: InspectorEffectSpec].self) {
            registry = reg
        }
    }

    // MARK: - Project Open / Refresh

    func openDemo(reset: Bool = false) {
        guard fileTasks == 0 && !isExporting else { errorMessage = "Finish the current media operation before switching projects."; return }
        guard let eng = engine else { return }
        if reset {
            let alert = NSAlert()
            alert.messageText = "Start a fresh demo?"
            alert.informativeText = "Studio keeps the previous demo in the temporary folder. To keep a permanent copy of your work, cancel and choose File → Collect Project and Media."
            alert.addButton(withTitle: "Cancel")
            alert.addButton(withTitle: "Reset Demo")
            guard alert.runModal() == .alertSecondButtonReturn else { return }
        }
        stopTransport()
        let raw = callFfiRaw { ovp_open_demo_json(eng, reset) }
        switch decodeFfi(raw, as: OpenProjectPayload.self) {
        case .success(let payload):
            switchProject(to: payload.projectDir, snapshot: payload.project, details: payload.inspect, demo: true)
            selectedClipId = payload.project.sequences[payload.project.mainSequenceId]?.clips.keys.sorted().first
            refreshAll()
            presentCurrentFrame()
            statusMessage = "Loaded \(payload.project.name) (rev r\(payload.project.revision))"
        case .failure(let err):
            errorMessage = err.message
        }
    }

    var projectFormatRestriction: String? {
        guard let project, let sequence else { return "Open a project first." }
        guard project.schemaVersion.hasPrefix("5.") else { return "Changing project settings requires a V5 project." }
        if sequence.tracks.values.contains(where: { $0.locked }) { return "Unlock all tracks before changing settings." }
        if project.sequences.values.contains(where: { $0.clips.values.contains { $0.source.sequenceId == project.mainSequenceId } }) {
            return "This timeline is used inside another sequence. Remove those references before changing settings."
        }
        return nil
    }

    func openProjectSettings() {
        guard project != nil else { return }
        guard canLeaveProject else { errorMessage = "Finish the current edit, import or export first."; return }
        stopTransport()
        showSettingsSheet = true
    }

    @discardableResult
    func applyProjectFormat(_ format: ProjectFormat, revision: Int64) -> Bool {
        guard let project, let sequence, project.revision == revision else {
            errorMessage = "This cut changed. Reopen Project Settings to use the latest edit."
            return false
        }
        guard format.valid else { errorMessage = ProjectFormat.invalidMessage; return false }
        if let message = projectFormatRestriction { errorMessage = message; return false }
        let op = format.operation(sequenceId: project.mainSequenceId, populated: sequence.containsEdits)
        guard commitOperations(description: "Change project settings", operations: [op]) else { return false }
        branchCompare = nil
        compareProposalId = nil
        return true
    }

    func saveProject() {
        guard let eng = engine, project != nil else { return }
        let address = UInt(bitPattern: eng)
        fileTasks += 1
        statusMessage = "Saving project file…"
        fileQueue.async { [weak self] in
            let raw = Self.takeCString(ovp_save_project_json(OpaquePointer(bitPattern: address)))
            Task { @MainActor [weak self] in
                guard let self else { return }
                self.fileTasks -= 1
                switch self.decodeFfi(raw, as: String.self) {
                case .success: self.statusMessage = "Project file saved"
                case .failure(let err): self.errorMessage = err.message
                }
            }
        }
    }

    static func chooseProject() -> URL? {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = true
        panel.allowedContentTypes = [UTType(filenameExtension: "ovp") ?? .package, .folder]
        panel.prompt = "Open Project"
        return panel.runModal() == .OK ? panel.url : nil
    }

    func collectProject() {
        guard let project, let engine, activeBranch == "main", fileTasks == 0, !isExporting else { return }
        let panel = NSSavePanel()
        panel.allowedContentTypes = [UTType(filenameExtension: "ovp") ?? .package]
        panel.title = "Collect Project and Media"
        panel.nameFieldStringValue = project.name + " Copy.ovp"
        panel.prompt = "Collect"
        panel.message = "Copy the project and its media for sharing or backup. The current project stays open."
        let history = NSButton(checkboxWithTitle: "Include edit history and all alternate cuts", target: nil, action: nil)
        history.sizeToFit()
        panel.accessoryView = history
        guard panel.runModal() == .OK, let url = panel.url else { return }
        let include = history.state == .on
        let address = UInt(bitPattern: engine)
        fileTasks += 1
        statusMessage = "Collecting project media…"
        fileQueue.async { [weak self] in
            let raw = Self.takeCString(ovp_collect_project_json(OpaquePointer(bitPattern: address), url.path, include))
            Task { @MainActor [weak self] in
                guard let self else { return }
                self.fileTasks -= 1
                switch self.decodeFfi(raw, as: Bool.self) {
                case .success: self.statusMessage = "Collected project and media in \(url.lastPathComponent)"
                case .failure(let err): self.errorMessage = err.message
                }
            }
        }
    }

    private func switchProject(to directory: String, snapshot: ProjectModel, details: InspectModel, demo: Bool = false) {
        mediaDrag = nil
        isDemo = demo
        projectDir = directory
        project = snapshot
        inspect = details
        restoreDeliveries(for: snapshot.projectId, directory: directory)
        originalAgentAccess = true
        sourceViewer.close()
        sourceViewer.copied = []
        activeBranch = "main"
        clearMediaPreviews()
        _ = audioSummaryTicket.issue()
        selectedClipId = nil
        audioAnalysis = nil
        requestedMix = nil
        completedMix = nil
        proposals = []
        history = []
        rejectTargetProposalId = nil
        reviewingImport = nil
        lastLossReport = nil
        showLossReportSheet = false
        selectedProposalId = nil
        activeReview = nil
        activeDraftOverlays = []
        compareProposalId = nil
        branchCompare = nil
        currentFrame = 0
        inFrame = nil
        outFrame = nil
        transcriptWords = []
        transcriptSearch = ""
        agentRequests = []
        lastRequestPairingId = nil
        grants = []
        agentFeedback = nil
        agentError = nil
        lastExternalFingerprint = nil
        eventCursors.removeAll()
        pendingSlipIds.removeAll()
        needsTimelineSync = false
        errorMessage = nil
    }

    func openProject(at url: URL) {
        guard let eng = engine, fileTasks == 0, !isExporting else {
            errorMessage = "Wait for the current import or export to finish before opening a project."
            return
        }
        if case .success(true) = decodeFfi(callFfiRaw { ovp_has_history_json(url.path) }, as: Bool.self) {
            let choice = NSAlert()
            choice.messageText = "Restore this project’s edit history?"
            choice.informativeText = "Restore revisions and alternate cuts, or start fresh from the Original Cut. Pairings and approvals stay on the original device."
            choice.addButton(withTitle: "Restore History")
            choice.addButton(withTitle: "Original Cut Only")
            choice.addButton(withTitle: "Cancel")
            switch choice.runModal() {
            case .alertFirstButtonReturn:
                if case .failure(let err) = decodeFfi(callFfiRaw { ovp_import_history_json(url.path) }, as: Bool.self) {
                    errorMessage = err.message
                    return
                }
            case .alertSecondButtonReturn: break
            default: return
            }
        }
        stopTransport()
        let raw = callFfiRaw { ovp_open_project_json(eng, url.path) }
        switch decodeFfi(raw, as: OpenProjectPayload.self) {
        case .success(let payload):
            switchProject(to: payload.projectDir, snapshot: payload.project, details: payload.inspect)
            refreshAll()
            presentCurrentFrame()
            statusMessage = "Opened \(payload.project.name)"
        case .failure(let err):
            errorMessage = err.message
        }
    }

    static func chooseNewProject() -> (URL, ProjectReplacement?, ProjectFormat)? {
        let panel = NSSavePanel()
        let destination = NewProjectDestination()
        panel.delegate = destination
        let fields = NSHostingView(rootView: VStack(alignment: .leading, spacing: 10) {
            ProjectFormatFields(draft: destination.format)
            Text("For H.264 export, use even numbers for width and height.")
                .font(.caption).foregroundStyle(.secondary)
        }.frame(width: 372).padding(12))
        fields.frame.size = fields.fittingSize
        panel.accessoryView = fields
        panel.title = "New Project"
        panel.message = "If you replace a project, Studio keeps the original beside it with “Previous” in the name."
        panel.allowedContentTypes = [UTType(filenameExtension: "ovp") ?? .package]
        panel.nameFieldStringValue = "Untitled.ovp"
        panel.canCreateDirectories = true
        panel.prompt = "Create"
        guard panel.runModal() == .OK, let url = panel.url else { return nil }
        return (url, destination.replacement, destination.format.value)
    }

    func createProject(at url: URL, replacing replacement: ProjectReplacement? = nil, format: ProjectFormat = ProjectFormat()) {
        guard format.valid else { errorMessage = ProjectFormat.invalidMessage; return }
        guard let eng = engine, fileTasks == 0, !isExporting else { return }
        stopTransport()
        let name = url.deletingPathExtension().lastPathComponent
        func create(_ target: URL, with handle: OpaquePointer) throws -> OpenProjectPayload {
            let raw = callFfiRaw { ovp_create_project_json(handle, target.path, name, format.fps.n, format.fps.d, Int64(format.width), Int64(format.height)) }
            return try decodeFfi(raw, as: OpenProjectPayload.self).get()
        }

        do {
            let payload: OpenProjectPayload
            var backup: URL?
            if let replacement {
                // Finish any queued autosave before its old path changes owners.
                if !projectDir.isEmpty && replacement.matches(URL(fileURLWithPath: projectDir)) {
                    let save = callFfiRaw { ovp_save_project_json(eng) }
                    _ = try decodeFfi(save, as: String.self).get()
                }
                (payload, backup) = try replacement.replace(at: url) { staged in
                    // Leave the active project and its agent connection alone until
                    // a complete replacement exists and can be opened at its final URL.
                    guard let scratch = ovp_engine_create() else {
                        throw StudioError(message: "Studio couldn’t prepare a new project.")
                    }
                    defer { ovp_engine_destroy(scratch) }
                    _ = try create(staged, with: scratch)
                } open: { final in
                    let raw = callFfiRaw { ovp_open_project_json(eng, final.path) }
                    return try decodeFfi(raw, as: OpenProjectPayload.self).get()
                }
            } else {
                payload = try create(url, with: eng)
            }
            switchProject(to: payload.projectDir, snapshot: payload.project, details: payload.inspect)
            refreshAll()
            presentCurrentFrame()
            statusMessage = backup.map { "Created \(name). Original kept as \($0.lastPathComponent)." }
                ?? "Created project \(name)"
        } catch let error as StudioError {
            errorMessage = error.message
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    // The engine only offers complete updates for a single adjacent commit.
    // Structural edits and intervening changes use the full snapshot path.
    @discardableResult
    func updateClips(_ receipt: ReceiptModel, engine eng: OpaquePointer) -> Bool {
        guard var current = project,
              current.revision == receipt.previousRevision,
              (receipt.branchId ?? "main") == activeBranch else { return false }
        let raw = callFfiRaw { ovp_clip_updates_json(eng, activeBranch, current.revision, receipt.revision) }
        guard case .success(let delta) = decodeFfi(raw, as: ClipUpdates.self),
              delta.projectId == current.projectId, delta.sequenceId == current.mainSequenceId,
              delta.transactionId == receipt.transactionId, delta.revision == receipt.revision,
              var seq = current.sequences[delta.sequenceId] else { return false }
        for (id, clip) in delta.changes { seq.clips[id] = clip }
        current.sequences[delta.sequenceId] = seq
        current.revision = delta.revision
        project = current
        return true
    }

    // Handle direct edits, approval, undo and redo on the same clock. Keep the
    // playhead at the same moment when comparing cuts with different rates.
    private func restorePlayhead(from previous: WireRational?) {
        guard let old = previous, let new = sequence?.fps, old != new else { return }
        func remap(_ value: Int64) -> Int64 {
            let numerator = Decimal(value) * Decimal(new.n) * Decimal(old.d)
            var position = numerator / (Decimal(new.d) * Decimal(old.n))
            var rounded = Decimal()
            NSDecimalRound(&rounded, &position, 0, .plain)
            return NSDecimalNumber(decimal: min(rounded, Decimal(9_007_199_254_740_991 as Int64))).int64Value
        }
        currentFrame = min(remap(currentFrame), max(0, totalFrames - 1))
        inFrame = inFrame.map(remap)
        outFrame = outFrame.map(remap)
    }

    func refreshAll(after receipt: ReceiptModel? = nil) {
        guard let eng = engine else { return }
        let previous = sequence?.fps
        if receipt.map({ updateClips($0, engine: eng) }) != true,
           case .success(let p) = decodeFfi(callFfiRaw { ovp_snapshot_json(eng, activeBranch) }, as: ProjectModel.self) {
            project = p
            restorePlayhead(from: previous)
        }
        if let comparison = branchCompare,
           (activeBranch == comparison.branchId && comparison.branchHeadRevision != project?.revision) ||
           (activeBranch == comparison.targetBranchId && comparison.targetHeadRevision != project?.revision) {
            branchCompare = nil
        }
        refreshPanels(eng)
    }

    private func refreshPanels(_ eng: OpaquePointer) {
        if case .success(let i) = decodeFfi(callFfiRaw { ovp_inspect_json(eng, activeBranch) }, as: InspectModel.self) {
            inspect = i
            if let warning = i.warning { statusMessage = warning }
        }
        if case .success(let h) = decodeFfi(callFfiRaw { ovp_history_list_json(eng, activeBranch, 50) }, as: [ReceiptModel].self) {
            history = h
        }
        if case .success(let ps) = decodeFfi(callFfiRaw { ovp_proposal_list_json(eng, "main") }, as: [ProposalModel].self) {
            proposals = ps
        }
        if case .success(let gs) = decodeFfi(callFfiRaw { ovp_pairing_list_json(eng) }, as: [GrantModel].self) {
            grants = gs
        }
        // Sync our WAL fingerprint to current state so local commits don't re-trigger external alerts
        if let insp = inspect {
            let pending = proposals.filter { $0.status == "pending" }.map(\.proposalId)
            let acc = proposals.filter { $0.status == "accepted" }.count
            let rej = proposals.filter { $0.status == "rejected" }.count
            lastExternalFingerprint = ExternalChangesModel(
                revision: insp.revision,
                branchCount: insp.branches.count,
                proposalCount: proposals.count,
                pendingIds: pending,
                acceptedCount: acc,
                rejectedCount: rej
            )
        }
        loadMediaDerivativesAsync()
        refreshProxyStatus()
    }

    private func clearMediaPreviews() {
        mediaTicket = mediaTickets.issue()
        mediaSources.removeAll()
        waveforms.removeAll()
        thumbnails.removeAll()
        filmstrips.removeAll()
        loadingFilmstrips.removeAll()
        loadingAudio.removeAll()
        proxyMessage = pendingProxies.isEmpty ? "" : "The cut changed. Remaining proxies were cancelled."
        pendingProxies.removeAll()
        proxyFailures.removeAll()
        generatingProxyAssets.removeAll()
        proxyReadyByAsset.removeAll()
    }

    private func loadMediaDerivativesAsync() {
        guard let eng = engine, let proj = project else { return }
        let engAddr = UInt(bitPattern: eng)

        let branch = activeBranch, tickets = mediaTickets, ticket = mediaTicket
        // A relink or history change can reuse the same asset and stream IDs.
        // Retain previews only while they still describe the same source.
        for (aid, previous) in mediaSources where proj.assets[aid] != previous {
            for sid in previous.streams.keys {
                let key = "\(aid):\(sid)"
                waveforms[key] = nil
                thumbnails[key] = nil
                filmstrips[key] = nil
                loadingAudio.remove(key)
                loadingFilmstrips.remove(key)
            }
            proxyFailures[aid] = nil
        }
        mediaSources = proj.assets
        for (aid, asset) in proj.assets {
            let source = asset.sha256
            for (sid, stream) in asset.streams {
                let key = "\(aid):\(sid)"
                if stream.kind == "audio" && waveforms[key] == nil && loadingAudio.insert(key).inserted {
                    derivativeQueue.async { [weak self] in
                        guard tickets.isCurrent(ticket) else { return }
                        let raw = Self.takeCString(ovp_waveform_tiles_on_branch_json(OpaquePointer(bitPattern: engAddr), branch, aid, sid, 180))
                        let waveform = Self.decodeFfiStatic(raw, as: WaveformTileModel.self)
                        Task { @MainActor [weak self] in
                            guard let self, tickets.isCurrent(ticket), self.project?.assets[aid]?.sha256 == source,
                                  self.project?.assets[aid]?.streams[sid] == stream else { return }
                            self.loadingAudio.remove(key)
                            if case .success(let wf) = waveform {
                                self.waveforms[key] = wf
                            }
                        }
                    }
                } else if (stream.kind == "video" || stream.kind == "still") && !loadingFilmstrips.contains(key) && filmstrips[key] == nil {
                    loadingFilmstrips.insert(key)
                    let isStill = stream.kind == "still"
                    derivativeQueue.async { [weak self] in
                        guard tickets.isCurrent(ticket) else { return }
                        let engPtr = OpaquePointer(bitPattern: engAddr)
                        let thRaw = Self.takeCString(ovp_render_thumbnail_base64_on_branch_json(engPtr, branch, aid, sid))
                        let fsRaw = isStill ? nil : Self.takeCString(ovp_render_filmstrip_on_branch_json(engPtr, branch, aid, sid, 8))

                        var thumbImg: NSImage? = nil
                        if case .success(let th) = Self.decodeFfiStatic(thRaw, as: ThumbnailPayload.self),
                           let data = Data(base64Encoded: th.pngBase64) {
                            thumbImg = NSImage(data: data)
                        }
                        var stripImgs: [NSImage] = []
                        if isStill, let thumbImg {
                            stripImgs = [thumbImg]
                        } else if let fsRaw, case .success(let fs) = Self.decodeFfiStatic(fsRaw, as: FilmstripPayload.self) {
                            stripImgs = fs.frames.compactMap { b64 in
                                guard let d = Data(base64Encoded: b64) else { return nil }
                                return NSImage(data: d)
                            }
                        }
                        Task { @MainActor [weak self] in
                            guard let self, tickets.isCurrent(ticket), self.project?.assets[aid]?.sha256 == source,
                                  self.project?.assets[aid]?.streams[sid] == stream else { return }
                            self.loadingFilmstrips.remove(key)
                            if let thumbImg { self.thumbnails[key] = thumbImg }
                            if !stripImgs.isEmpty { self.filmstrips[key] = stripImgs }
                        }
                    }
                }
            }
        }
        if let seq = sequence {
            let endF = sequenceTotalFrames(seq)
            let inputs = MixInputs(proj, activeBranch, endF)
            guard inputs != requestedMix else { return }
            requestedMix = inputs
            let tickets = audioSummaryTicket, ticket = tickets.issue()
            let branch = activeBranch, sid = proj.mainSequenceId, directory = projectDir
            guard endF > 0 else { completedMix = nil; audioAnalysis = nil; return }
            if completedMix == inputs { return }
            let request = SummaryRequest(tickets, ticket)
            summaryQueue.async { [weak self] in
                guard tickets.isCurrent(ticket) else { return }
                let raw = withExtendedLifetime(request) {
                    Self.takeCString(ovp_audio_summary_controlled_json(
                        OpaquePointer(bitPattern: engAddr), sid, 0, endF, branch, { ptr in
                            guard let ptr else { return false }
                            return Unmanaged<SummaryRequest>.fromOpaque(ptr).takeUnretainedValue().current
                        }, Unmanaged.passUnretained(request).toOpaque()))
                }
                let result = Self.decodeFfiStatic(raw, as: AudioAnalysisModel.self)
                Task { @MainActor [weak self] in
                    guard let self, tickets.isCurrent(ticket), self.projectDir == directory, self.activeBranch == branch else { return }
                    switch result {
                    case .success(let analysis):
                        self.audioAnalysis = analysis
                        self.completedMix = self.requestedMix
                    case .failure(let error):
                        self.requestedMix = nil
                        self.statusMessage = error.message
                    }
                }
            }
        }
    }

    // MARK: - Async Non-Blocking 60 fps Zero-Copy Metal Presentation

    func presentCurrentFrame(liveOverrideJson: String? = nil) {
        guard let eng = engine, let proj = project, let ml = activeMetalLayer else { return }
        let ticket = coalescer.issue()
        let engAddr = UInt(bitPattern: eng)
        let lease = LayerLease(ml)
        let seqId = proj.mainSequenceId
        let frame = currentFrame
        let branch = activeBranch
        let cmp = compareProposalId ?? ""
        let wipe = compareWipeFraction
        let ovr = liveOverrideJson ?? ""
        let isPlaying = playing
        let coalescerRef = coalescer

        metalRenderQueue.async { [weak self] in
            // Drop stale scrub/drag frames instantly without touching FFmpeg or Metal!
            guard coalescerRef.isCurrent(ticket) else { return }
            let engPtr = OpaquePointer(bitPattern: engAddr)
            defer { withExtendedLifetime(lease) {} }
            let layerPtr = Unmanaged.passUnretained(lease.layer).toOpaque()
            let raw = Self.takeCString(
                ovp_present_metal_viewer_json(engPtr, seqId, frame, branch, cmp, wipe, ovr, isPlaying, layerPtr)
            )
            guard coalescerRef.isCurrent(ticket) else { return }
            if case .success(let tel) = Self.decodeFfiStatic(raw, as: MetalPresentTelemetry.self) {
                Task { @MainActor [weak self] in
                    guard coalescerRef.isCurrent(ticket) else { return }
                    self?.gpuTelemetry = tel
                    if let warning = tel.warnings.first { self?.statusMessage = warning }
                }
            } else if case .failure(let err) = Self.decodeFfiStatic(raw, as: MetalPresentTelemetry.self) {
                Task { @MainActor [weak self] in
                    guard coalescerRef.isCurrent(ticket) else { return }
                    self?.errorMessage = err.message
                    if self?.playing == true { self?.stopTransport() }
                }
            }
        }
        if workspaceMode == .color {
            refreshScopes(liveOverrideJson: liveOverrideJson)
        }
    }

    // MARK: - Track #3: Live GPU Video Scopes, .cube LUT, CoreText Titles & ProRes Proxies

    func refreshScopes(liveOverrideJson: String? = nil) {
        guard let eng = engine, let proj = project else { return }
        let ticket = scopeCoalescer.issue()
        let engAddr = UInt(bitPattern: eng)
        let seqId = proj.mainSequenceId
        let frame = currentFrame
        let branch = activeBranch
        let ovr = liveOverrideJson ?? ""
        let coalescerRef = scopeCoalescer

        metalRenderQueue.async { [weak self] in
            guard coalescerRef.isCurrent(ticket) else { return }
            let engPtr = OpaquePointer(bitPattern: engAddr)
            let raw = Self.takeCString(ovp_compute_scopes_json(engPtr, seqId, frame, branch, ovr))
            guard coalescerRef.isCurrent(ticket) else { return }
            if case .success(let payload) = Self.decodeFfiStatic(raw, as: VideoScopesPayload.self),
               let parsed = VideoScopesData(payload: payload) {
                Task { @MainActor [weak self] in
                    guard coalescerRef.isCurrent(ticket) else { return }
                    self?.videoScopes = parsed
                }
            }
        }
    }

    func refreshProxyStatus() {
        guard let eng = engine else { return }
        let raw = callFfiRaw { ovp_proxy_status_on_branch_json(eng, activeBranch) }
        if case .success(let st) = decodeFfi(raw, as: ProxyStatusPayload.self) {
            useProxies = st.useProxies
            proxyReadyByAsset = st.ready
        }
    }

    func setProxyMode(_ enabled: Bool) {
        guard let eng = engine else { return }
        let raw = callFfiRaw { ovp_set_proxy_mode_json(eng, enabled) }
        if raw.contains("\"ok\":true") {
            useProxies = enabled
            presentCurrentFrame()
            statusMessage = enabled
                ? "Monitor switched to ProRes 422 Proxy playback (exports always use original masters)"
                : "Monitor switched to Original Master media"
        }
    }

    func generateProxy(assetId: String) {
        enqueueProxies([assetId])
    }

    func enqueueProxies(_ ids: [String]) {
        var reserved = Set(pendingProxies.map(\.id)).union(generatingProxyAssets)
        proxyMessage = ""
        for id in ids {
            guard let source = project?.assets[id]?.sha256, proxyReadyByAsset[id] != true,
                  reserved.insert(id).inserted else { continue }
            proxyFailures[id] = nil
            pendingProxies.append((id, source))
        }
        runNextProxy()
    }

    func cancelPendingProxies() {
        pendingProxies.removeAll()
        proxyMessage = "Cancelled remaining proxies. The current proxy will finish."
    }

    private func runNextProxy() {
        guard let eng = engine, generatingProxyAssets.isEmpty else { return }
        while let next = pendingProxies.first {
            pendingProxies.removeFirst()
            guard next.source == project?.assets[next.id]?.sha256 else {
                proxyMessage = "Skipped media that changed during the batch."
                continue
            }
            if proxyReadyByAsset[next.id] == true { continue }
            startProxy(eng, assetId: next.id, source: next.source)
            return
        }
    }

    private func startProxy(_ eng: OpaquePointer, assetId: String, source: String) {
        generatingProxyAssets.insert(assetId)
        let branch = activeBranch, tickets = mediaTickets, ticket = mediaTicket
        statusMessage = "Generating VideoToolbox Apple ProRes 422 Proxy for \(assetId)…"
        let engAddr = UInt(bitPattern: eng)

        proxyQueue.async { [weak self] in
            guard tickets.isCurrent(ticket) else { return }
            let engPtr = OpaquePointer(bitPattern: engAddr)
            let raw = Self.takeCString(ovp_generate_proxy_on_branch_json(engPtr, branch, assetId))
            Task { @MainActor [weak self] in
                guard let self, tickets.isCurrent(ticket), self.engine != nil else { return }
                self.generatingProxyAssets.remove(assetId)
                defer { self.runNextProxy() }
                guard self.project?.assets[assetId]?.sha256 == source else {
                    self.proxyMessage = "Skipped media that changed during the batch."
                    self.refreshProxyStatus()
                    return
                }
                switch self.decodeFfi(raw, as: ProxyInfoPayload.self) {
                case .success(let info):
                    self.proxyReadyByAsset[assetId] = true
                    self.proxyFailures[assetId] = nil
                    let mb = Double(info.sizeBytes) / (1024.0 * 1024.0)
                    self.statusMessage = String(format: "ProRes Proxy ready (%@, %.1f MB in %llu ms)", info.codec, mb, info.elapsedMs)
                    if self.useProxies { self.presentCurrentFrame() }
                case .failure(let err):
                    self.proxyFailures[assetId] = err.message
                    self.errorMessage = err.message
                }
            }
        }
    }

    func applyCubeLutPanel(clipId: String) {
        let panel = NSOpenPanel()
        panel.canChooseFiles = true
        panel.canChooseDirectories = false
        panel.allowedContentTypes = [UTType(filenameExtension: "cube") ?? .data, .plainText]
        panel.prompt = "Load .cube 3D LUT"
        guard panel.runModal() == .OK, let url = panel.url else { return }
        importCubeLut(url, clipId: clipId)
    }

    func importCubeLut(_ url: URL, clipId: String) {
        let root = URL(fileURLWithPath: projectDir, isDirectory: true).resolvingSymlinksInPath()
        let folder = root.appendingPathComponent("luts", isDirectory: true)
        do {
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            guard folder.resolvingSymlinksInPath().path == folder.path else {
                errorMessage = "Choose a project with a local LUT directory"
                return
            }
            let name = UUID().uuidString + ".cube"
            try FileManager.default.copyItem(at: url.resolvingSymlinksInPath(), to: folder.appendingPathComponent(name))
            applyCubeLut(clipId: clipId, lutPath: "luts/" + name, intensity: 1.0)
        } catch {
            errorMessage = "Could not import LUT. \(error.localizedDescription)"
        }
    }

    func applyCubeLut(clipId: String, lutPath: String, intensity: Double) {
        guard let proj = project, let seq = sequence, let clip = seq.clips[clipId] else { return }
        let existingIdx = clip.effectOrder.firstIndex(where: { clip.effects[$0]?.type == "color.lut" })
        let fxId = existingIdx.map { clip.effectOrder[$0] } ?? "fx_lut_\(UUID().uuidString)"
        let idx = existingIdx ?? clip.effectOrder.count
        var ops: [[String: Any]] = []
        if existingIdx != nil {
            ops.append(["op": "effect.remove", "sequenceId": proj.mainSequenceId, "clipId": clipId, "effectId": fxId])
        }
        ops.append([
            "op": "effect.put",
            "sequenceId": proj.mainSequenceId,
            "clipId": clipId,
            "effectId": fxId,
            "effect": [
                "type": "color.lut",
                "version": "1.0.0",
                "enabled": true,
                "params": ["lutPath": lutPath, "intensity": intensity],
            ],
            "index": idx,
        ])
        commitOperations(description: "Apply 3D LUT \(URL(fileURLWithPath: lutPath).lastPathComponent)", operations: ops)
    }

    func addTitleClip(
        text: String,
        family: String = "HelveticaNeue-Bold",
        sizePx: Double = 64.0,
        rgbaHex: String = "#FFFFFFFF",
        align: String = "center",
        durationFrames: Int64 = 72
    ) {
        guard let proj = project, let seq = sequence else { return }
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }

        // Put titles on the top-most video overlay track (or create V2 Overlay automatically!)
        let videoTracks = seq.trackOrder.filter { seq.tracks[$0]?.kind == "video" }
        var ops: [[String: Any]] = []
        let targetTrackId: String
        if videoTracks.count >= 2, let topV = videoTracks.last {
            targetTrackId = topV
        } else {
            targetTrackId = "v_titles_\(proj.revision + 1)"
            ops.append([
                "op": "track.add",
                "sequenceId": proj.mainSequenceId,
                "trackId": targetTrackId,
                "track": ["name": "Titles / Overlay", "kind": "video", "locked": false, "enabled": true],
                "index": seq.trackOrder.count,
            ])
        }

        // Find a non-overlapping start position near playhead on targetTrackId
        var startF = max(0, currentFrame)
        let existingOnTrack = seq.clips.values.filter { $0.trackId == targetTrackId }
        while existingOnTrack.contains(where: { startF < ($0.start + $0.length) && (startF + durationFrames) > $0.start }) {
            startF = (existingOnTrack.map { $0.start + $0.length }.max() ?? startF)
        }

        let tag = "\(proj.revision + 1)_\(UUID().uuidString)"
        let styleId = "st_title_\(tag)"
        let clipId = "txt_\(tag)"
        let fontHash = Self.takeCString(ovp_font_fingerprint(family))
        guard fontHash.count == 64 else { errorMessage = "Cannot load the selected font."; return }

        ops.append([
            "op": "style.put",
            "styleId": styleId,
            "style": [
                "family": family,
                "fontHash": fontHash,
                "sizePx": sizePx,
                "rgba": rgbaHex,
                "align": align,
            ],
        ])
        ops.append([
            "op": "clip.insert",
            "sequenceId": proj.mainSequenceId,
            "clipId": clipId,
            "mode": "place",
            "clip": [
                "name": "Title: \(trimmed.prefix(24))",
                "trackId": targetTrackId,
                "source": ["kind": "text", "text": trimmed, "styleId": styleId],
                "start": startF,
                "length": max(12, durationFrames),
                "sourceIn": ["n": 0, "d": 1],
                "speed": ["n": 1, "d": 1],
                "enabled": true,
                "effects": [:],
                "effectOrder": [],
            ],
        ])

        if commitOperations(description: "Add CoreText title '\(trimmed.prefix(20))'", operations: ops) {
            selectedClipId = clipId
            seek(to: startF)
        }
    }

    func updateTitleClip(clipId: String, newText: String, styleId: String, style: TextStyleModel) {
        guard let proj = project else { return }
        let trimmed = newText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        let fontHash = Self.takeCString(ovp_font_fingerprint(style.family))
        guard fontHash.count == 64 else {
            errorMessage = "This font is unavailable. Select OVP Manrope or install the original font."
            return
        }
        commitOperations(description: "Update title \(clipId)", operations: [
            [
                "op": "style.put",
                "styleId": styleId,
                "style": [
                    "family": style.family,
                    "fontHash": fontHash,
                    "sizePx": style.sizePx,
                    "rgba": style.rgba,
                    "align": style.align,
                ],
            ],
            [
                "op": "clip.replace",
                "sequenceId": proj.mainSequenceId,
                "clipId": clipId,
                "source": ["kind": "text", "text": trimmed, "styleId": styleId],
                "sourceIn": ["n": 0, "d": 1],
            ],
        ])
    }

    /// Zero-SQLite-overhead 60 fps live GPU preview while dragging Transform/Crop handles or Inspector sliders!
    func previewLiveEffect(clipId: String, effectType: String, effectId: String? = nil, params: [String: Double]) {
        var obj: [String: Any] = [
            "clipId": clipId,
            "effectType": effectType,
            "params": params,
        ]
        if let effectId { obj["effectId"] = effectId }
        guard let data = try? JSONSerialization.data(withJSONObject: obj),
              let str = String(data: data, encoding: .utf8) else { return }
        presentCurrentFrame(liveOverrideJson: str)
    }

    func seek(to frame: Int64) {
        let clamped = max(0, min(totalFrames, frame))
        if clamped != currentFrame {
            currentFrame = clamped
        }
        if playing {
            startPlayback(from: clamped)
        } else {
            presentCurrentFrame()
        }
    }

    func togglePlayPause() {
        if playing {
            stopTransport()
        } else {
            playbackRate = 1.0
            startPlayback(from: currentFrame >= totalFrames ? 0 : currentFrame)
        }
    }

    func jog(direction: Double) {
        if !playing || (playbackRate * direction < 0) {
            playbackRate = direction
            startPlayback(from: currentFrame)
        } else {
            playbackRate = direction * min(4.0, abs(playbackRate) * 2.0)
            startPlayback(from: currentFrame)
        }
    }

    private func startPlayback(from startFrame: Int64) {
        guard let eng = engine, let proj = project else { return }
        playbackTimer?.invalidate()
        playing = true
        currentFrame = startFrame
        transportGeneration += 1
        let generation = transportGeneration
        let address = UInt(bitPattern: eng), branch = activeBranch, sid = proj.mainSequenceId
        let normal = playbackRate == 1.0
        audioQueue.async { [weak self] in
            let raw = Self.takeCString(ovp_transport_set_json(OpaquePointer(bitPattern: address), normal, startFrame, sid, branch))
            Task { @MainActor [weak self] in
                guard let self, self.engine != nil, self.transportGeneration == generation, self.playing else { return }
                if !raw.contains("\"ok\":true") {
                    self.playing = false
                    self.presentCurrentFrame()
                    self.errorMessage = "Could not start playback. " + raw
                    return
                }
                self.beginPolling(startFrame)
            }
        }
    }

    private func beginPolling(_ startFrame: Int64) {
        let fps = sequence?.fps.seconds ?? 23.976
        var lastTick = CACurrentMediaTime()
        var fracFrame = Double(startFrame)

        playbackTimer = Timer.scheduledTimer(withTimeInterval: 1.0 / 60.0, repeats: true) { [weak self] _ in
            Task { @MainActor [weak self] in
                guard let self, self.playing, let eng = self.engine, let proj = self.project else { return }
                let now = CACurrentMediaTime()
                let dt = now - lastTick
                lastTick = now

                if self.playbackRate == 1.0 {
                    let pollRaw = self.callFfiRaw { ovp_transport_poll_json(eng, proj.mainSequenceId, self.activeBranch) }
                    if case .success(let poll) = self.decodeFfi(pollRaw, as: TransportPollModel.self) {
                        self.peakL = poll.peakL
                        self.peakR = poll.peakR
                        self.holdL = max(self.holdL - 0.35, poll.peakL)
                        self.holdR = max(self.holdR - 0.35, poll.peakR)
                        if poll.clipped { self.masterClipped = true }
                        let nextF = poll.frame
                        if nextF >= self.totalFrames {
                            if self.loopEnabled {
                                self.startPlayback(from: self.inFrame ?? 0)
                            } else {
                                self.stopTransport()
                            }
                            return
                        }
                        if nextF != self.currentFrame {
                            self.currentFrame = nextF
                            self.presentCurrentFrame()
                        }
                    }
                } else {
                    fracFrame += dt * fps * self.playbackRate
                    let nextF = Int64(fracFrame.rounded())
                    if nextF < 0 || nextF >= self.totalFrames {
                        self.stopTransport()
                        return
                    }
                    if nextF != self.currentFrame {
                        self.currentFrame = nextF
                        self.presentCurrentFrame()
                    }
                }
            }
        }
    }

    func stopTransport() {
        playbackTimer?.invalidate()
        playbackTimer = nil
        let wasPlaying = playing
        playing = false
        // Replace the last playback preview even when the playhead hasn't moved.
        if wasPlaying { presentCurrentFrame() }
        peakL = -96
        peakR = -96
        if let eng = engine, let proj = project {
            transportGeneration += 1
            let address = UInt(bitPattern: eng), branch = activeBranch, sid = proj.mainSequenceId, frame = currentFrame
            audioQueue.async {
                _ = Self.takeCString(ovp_transport_set_json(OpaquePointer(bitPattern: address), false, frame, sid, branch))
            }
        }
    }

    // MARK: - Editorial Mutations (34-Op V4 Atomic Transactions + 5 Linked Intents)

    @discardableResult
    func commitOperations(description: String, operations: [[String: Any]], baseRevision: Int64? = nil,
                          gestureID: String? = nil) -> Bool {
        guard let eng = engine, let proj = project else { return false }
        let txObj: [String: Any] = [
            "apiVersion": proj.schemaVersion,
            "projectId": proj.projectId,
            "branchId": activeBranch,
            "baseRevision": baseRevision ?? dragAnchor?.revision ?? proj.revision,
            "transactionId": gestureID ?? "mac_\(Int(Date().timeIntervalSince1970 * 1000))_\(Int.random(in: 1000...9999))",
            "description": description,
            "operations": operations,
        ]
        guard let data = try? JSONSerialization.data(withJSONObject: txObj),
              let txJson = String(data: data, encoding: .utf8) else { return false }
        let raw = callFfiRaw { ovp_commit_tx_json(eng, txJson) }
        switch decodeFfi(raw, as: ReceiptModel.self) {
        case .success(let rc):
            errorMessage = nil
            statusMessage = "\(description) → rev r\(rc.revision)"
            refreshAll(after: rc)
            presentCurrentFrame()
            return true
        case .failure(let err):
            errorMessage = err.message
            return false
        }
    }

    @discardableResult
    private func compileAndCommitIntent(description: String, intent: [String: Any], gestureID: String? = nil) -> Bool {
        guard let eng = engine, let proj = project else { return false }
        guard let idata = try? JSONSerialization.data(withJSONObject: intent),
              let istring = String(data: idata, encoding: .utf8) else { return false }
        let txId = gestureID ?? "mac_int_\(Int(Date().timeIntervalSince1970 * 1000))_\(Int.random(in: 1000...9999))"
        let compRaw = callFfiRaw { ovp_compile_edit_json(eng, activeBranch, dragAnchor?.revision ?? proj.revision, txId, istring) }
        guard let cdata = compRaw.data(using: .utf8),
              let env = try? JSONSerialization.jsonObject(with: cdata) as? [String: Any],
              (env["ok"] as? Bool) == true,
              let dataObj = env["data"] as? [String: Any],
              let txObj = dataObj["transaction"],
              let txBytes = try? JSONSerialization.data(withJSONObject: txObj),
              let txJson = String(data: txBytes, encoding: .utf8) else {
            if case .failure(let err) = decodeFfi(compRaw, as: ReceiptModel.self) {
                errorMessage = "Linked edit cancelled. " + err.message
            } else { errorMessage = "Linked edit cancelled. Check the linked clips and locked tracks." }
            return false
        }
        let raw = callFfiRaw { ovp_commit_tx_json(eng, txJson) }
        switch decodeFfi(raw, as: ReceiptModel.self) {
        case .success(let rc):
            errorMessage = nil
            statusMessage = "\(description) → rev r\(rc.revision)"
            refreshAll(after: rc)
            presentCurrentFrame()
            return true
        case .failure(let err):
            errorMessage = err.message
            return false
        }
    }

    func snapFrame(_ candidate: Int64, excludingClipId: String? = nil) -> (frame: Int64, snappedTo: Int64?) {
        guard snapEnabled, let seq = sequence else { return (candidate, nil) }
        let group = linkSelectionEnabled ? excludingClipId.flatMap { seq.clips[$0]?.linkGroup } : nil
        let target = timelineIndex.snap(candidate, playhead: currentFrame, excluding: excludingClipId, group: group, pixelsPerFrame: pixelsPerFrame)
        if beatSnap != "Off" {
            let beats = musicMarkers.filter { beatSnap == "Beats" || $0.label.hasPrefix("Bar ") }
            if let near = beats.min(by: { abs($0.frame-candidate) < abs($1.frame-candidate) }),
               CGFloat(abs(near.frame-candidate))*pixelsPerFrame <= 6,
               abs(near.frame-candidate) <= abs((target ?? (candidate+1000))-candidate) {
                return (near.frame,near.frame)
            }
        }
        return (target ?? candidate, target)
    }

    func moveClip(clipId: String, targetTrackId: String, startFrame: Int64) {
        guard let proj = project, let seq = sequence, let clip = seq.clips[clipId] else { return }
        if !otherSelectedClips.isEmpty && isClipSelected(clipId) {
            moveSelectedClips(primaryClipId: clipId, targetTrackId: targetTrackId, newStartFrame: startFrame)
            return
        }
        let clampedStart = max(0, startFrame)
        let isVideo = seq.tracks[clip.trackId]?.kind == "video"
        if linkSelectionEnabled && !isVideo && clip.linkGroup != nil {
            errorMessage = "Edit the linked picture, or turn off Link Selection to edit sound alone."
            return
        }

        // If moving a linked video clip on the same or compatible video track, move linked audio in lockstep!
        if linkSelectionEnabled && isVideo && clip.linkGroup != nil && seq.tracks[targetTrackId]?.kind == "video" {
            var intent: [String: Any] = [
                "kind": "move.linked",
                "sequenceId": proj.mainSequenceId,
                "clipId": clipId,
                "toStartFrame": clampedStart,
            ]
            if targetTrackId != clip.trackId {
                intent["targetTrackId"] = targetTrackId
            }
            _ = compileAndCommitIntent(description: "Move linked \(clip.name)", intent: intent, gestureID: dragAnchor?.id)
            return
        }

        let isAudio = seq.tracks[targetTrackId]?.kind == "audio"
        let from = clipFrameBounds(clip, in: seq).start
        let startNative = isAudio
            ? max(0, clip.start + frameSample(clampedStart, fps: seq.fps) - frameSample(from, fps: seq.fps))
            : clampedStart
        if clip.trackId == targetTrackId && clip.start == startNative { return }
        commitOperations(description: "Move \(clip.name) → \(targetTrackId.uppercased())", operations: [[
            "op": "clip.move",
            "sequenceId": proj.mainSequenceId,
            "clipId": clipId,
            "trackId": targetTrackId,
            "start": startNative,
        ]], gestureID: dragAnchor?.id)
    }

    func trimClip(clipId: String, edge: String, deltaFrames: Int64) {
        guard let proj = project, let seq = sequence, let clip = seq.clips[clipId], deltaFrames != 0 else { return }
        if !otherSelectedClips.isEmpty && isClipSelected(clipId) {
            trimSelectedClips(primaryClipId: clipId, edge: edge, deltaFrames: deltaFrames)
            return
        }
        let isVideo = seq.tracks[clip.trackId]?.kind == "video"
        if linkSelectionEnabled && !isVideo && clip.linkGroup != nil {
            errorMessage = "Edit the linked picture, or turn off Link Selection to edit sound alone."
            return
        }

        if linkSelectionEnabled && isVideo && clip.linkGroup != nil {
            let intent: [String: Any] = [
                "kind": "trim.linked",
                "sequenceId": proj.mainSequenceId,
                "clipId": clipId,
                "edge": edge,
                "deltaFrames": deltaFrames,
                "mode": rippleMode ? "ripple" : "place",
            ]
            _ = compileAndCommitIntent(description: "Trim linked \(clip.name) \(edge) \(deltaFrames > 0 ? "+" : "")\(deltaFrames)f", intent: intent, gestureID: dragAnchor?.id)
            return
        }

        let isAudio = seq.tracks[clip.trackId]?.kind == "audio"
        let bounds = clipFrameBounds(clip, in: seq)
        let from = edge == "head" ? bounds.start : bounds.end
        let delta = isAudio ? frameSample(from + deltaFrames, fps: seq.fps) - frameSample(from, fps: seq.fps) : deltaFrames
        commitOperations(description: "Trim \(clip.name) \(edge) \(deltaFrames > 0 ? "+" : "")\(deltaFrames)f", operations: [[
            "op": "clip.trim",
            "sequenceId": proj.mainSequenceId,
            "clipId": clipId,
            "edge": edge,
            "delta": delta,
            "mode": rippleMode ? "ripple" : "place",
        ]], gestureID: dragAnchor?.id)
    }

    func splitClip(clipId: String, atFrame: Int64) {
        guard let proj = project, let seq = sequence, let clip = seq.clips[clipId] else { return }
        let isVideo = seq.tracks[clip.trackId]?.kind == "video"
        if linkSelectionEnabled && !isVideo && clip.linkGroup != nil {
            errorMessage = "Edit the linked picture, or turn off Link Selection to edit sound alone."
            return
        }

        let bounds = clipFrameBounds(clip, in: seq)
        guard atFrame > bounds.start && atFrame < bounds.end else {
            errorMessage = "Place the playhead inside the selected clip to split it."
            return
        }
        if linkSelectionEnabled && isVideo, let lg = clip.linkGroup {
            var rightIds: [String: String] = [:]
            for (cid, c) in seq.clips where c.linkGroup == lg {
                rightIds[cid] = "right_\(UUID().uuidString)"
            }
            if !rightIds.isEmpty {
                let intent: [String: Any] = [
                    "kind": "split.linked",
                    "sequenceId": proj.mainSequenceId,
                    "clipId": clipId,
                    "atFrame": atFrame,
                    "rightIds": rightIds,
                ]
                _ = compileAndCommitIntent(description: "Split linked \(clip.name) at f\(atFrame)", intent: intent)
                return
            }
        }

        let isAudio = seq.tracks[clip.trackId]?.kind == "audio"
        let atNative = isAudio ? frameSample(atFrame, fps: seq.fps) : atFrame
        let rightId = "right_\(UUID().uuidString)"
        commitOperations(description: "Razor split \(clip.name) at f\(atFrame)", operations: [[
            "op": "clip.split",
            "sequenceId": proj.mainSequenceId,
            "clipId": clipId,
            "at": atNative,
            "rightId": rightId,
        ]])
    }

    func removeClip(clipId: String) {
        guard let proj = project, let seq = sequence, let clip = seq.clips[clipId] else { return }
        let isVideo = seq.tracks[clip.trackId]?.kind == "video"
        if linkSelectionEnabled && !isVideo && clip.linkGroup != nil {
            errorMessage = "Edit the linked picture, or turn off Link Selection to edit sound alone."
            return
        }
        if linkSelectionEnabled && isVideo && clip.linkGroup != nil {
            let intent: [String: Any] = [
                "kind": "remove.linked",
                "sequenceId": proj.mainSequenceId,
                "clipId": clipId,
                "mode": rippleMode ? "ripple" : "lift",
            ]
            if compileAndCommitIntent(description: "Remove linked \(clip.name)", intent: intent) {
                if selectedClipId == clipId { selectedClipId = nil }
                return
            }
            return
        }
        if commitOperations(description: "Remove \(clipId)", operations: [[
            "op": "clip.remove",
            "sequenceId": proj.mainSequenceId,
            "clipId": clipId,
            "mode": rippleMode ? "ripple" : "lift",
        ]]) {
            if selectedClipId == clipId { selectedClipId = nil }
        }
    }

    // MARK: - Dissolve Transitions on Cuts

    func setClipPlayback(_ id: String, freeze: Bool) {
        guard let p = project, let c = sequence?.clips[id], let eng = engine else { return }
        let offset = freeze ? currentFrame - c.start : (c.speed.n == 0 ? 0 : c.length - 1)
        let raw = callFfiRaw { ovp_clip_source_time_json(eng, activeBranch, id, p.revision, offset) }
        switch decodeFfi(raw, as: WireRational.self) {
        case .failure(let e): errorMessage = e.message
        case .success(let at):
            let n: Int64 = freeze ? 0 : (c.speed.n == 0 ? 1 : -c.speed.n)
            let d: Int64 = freeze || c.speed.n == 0 ? 1 : c.speed.d
            commitOperations(description: freeze ? "Freeze video at playhead" : "Change video direction", operations: [[
                "op":"clip.playback", "sequenceId":p.mainSequenceId, "clipId":id,
                "sourceIn":["n":at.n,"d":at.d], "speed":["n":n,"d":d]
            ]])
        }
    }

    func routeAudio(_ track: String, bus: String? = nil, layout: String? = nil, swap: Bool? = nil) {
        guard let p = project, let seq = sequence else { return }
        var graph: [String: Any] = [:]
        if let existing = seq.extensions?["ovp.routing"] {
            guard let data = try? JSONEncoder().encode(existing),
                  let current = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return }
            graph = current
        }
        var tracks = graph["tracks"] as? [String: [String: Any]] ?? [:]
        var current = tracks[track] ?? [:]
        if let bus {
            var buses = graph["buses"] as? [String: [String: Any]] ?? [:]
            if bus != "master" && buses[bus] == nil { buses[bus] = ["output":"master"] }
            graph["buses"] = buses
            current["output"] = bus
        }
        if let layout { current["layout"] = layout }
        if let swap { current["matrix"] = swap ? [[0,1],[1,0]] : [[1,0],[0,1]] }
        tracks[track] = current
        graph["tracks"] = tracks
        commitOperations(description: "Route audio track", operations: [[
            "op":"sequence.routing", "sequenceId":p.mainSequenceId, "routing":graph
        ]])
    }

    func putDissolve(transitionId: String? = nil, leftClipId: String, rightClipId: String, before: Int64, after: Int64, smooth: Bool? = nil) {
        guard let proj = project else { return }
        let tid = transitionId ?? "tr_\(leftClipId)_\(rightClipId)"
        var kind: Any = "dissolve"
        if smooth == true {
            kind = ["envelope": ["id":"smooth", "version":1, "weights":[0,430,1563,3164,5000,6836,8437,9570,10000]] as [String: Any]]
        } else if smooth == nil, let previous = sequence?.transitions[tid],
                  case .object = previous.kind,
                  let data = try? JSONEncoder().encode(previous.kind),
                  let saved = try? JSONSerialization.jsonObject(with: data) {
            kind = saved
        }
        commitOperations(description: "Set \(before + after)f dissolve", operations: [[
            "op": "transition.put",
            "sequenceId": proj.mainSequenceId,
            "transitionId": tid,
            "transition": [
                "kind": kind,
                "left": leftClipId,
                "right": rightClipId,
                "before": max(1, before),
                "after": max(1, after),
            ],
        ]])
    }

    func removeTransition(transitionId: String) {
        guard let proj = project else { return }
        commitOperations(description: "Remove transition \(transitionId)", operations: [[
            "op": "transition.remove",
            "sequenceId": proj.mainSequenceId,
            "transitionId": transitionId,
        ]])
    }

    // MARK: - Tracks, Effects, Batch Commit & Keyframes

    func toggleTrack(trackId: String, field: String) {
        guard let proj = project, let tr = sequence?.tracks[trackId] else { return }
        if field == "enabled" {
            commitOperations(description: "\(tr.enabled ? "Mute" : "Enable") \(tr.name)", operations: [[
                "op": "track.enable", "sequenceId": proj.mainSequenceId, "trackId": trackId, "enabled": !tr.enabled,
            ]])
        } else {
            commitOperations(description: "\(tr.locked ? "Unlock" : "Lock") \(tr.name)", operations: [[
                "op": "track.lock", "sequenceId": proj.mainSequenceId, "trackId": trackId, "locked": !tr.locked,
            ]])
        }
    }

    func addTrack(kind: String) {
        guard let proj = project, let seq = sequence else { return }
        let prefix = kind == "audio" ? "a" : "v"
        let nextIdx = seq.tracks.values.filter { $0.kind == kind }.count + 1
        let tid = "\(prefix)\(nextIdx)_\(proj.revision + 1)"
        var trackObj: [String: Any] = [
            "name": kind == "audio" ? "Audio \(nextIdx)" : "Video \(nextIdx)",
            "kind": kind,
            "locked": false,
            "enabled": true,
        ]
        if kind == "audio" { trackObj["mix"] = ["gainDb": 0.0, "pan": 0.0] }
        commitOperations(description: "Add \(kind) track \(tid)", operations: [[
            "op": "track.add", "sequenceId": proj.mainSequenceId, "trackId": tid,
            "track": trackObj, "index": seq.trackOrder.count,
        ]])
    }

    func setTrackMix(trackId: String, gainDb: Double, pan: Double) {
        guard let proj = project else { return }
        commitOperations(description: "Mix \(trackId)", operations: [[
            "op": "track.mix", "sequenceId": proj.mainSequenceId, "trackId": trackId, "gainDb": gainDb, "pan": pan,
        ]])
    }

    func addEffect(clipId: String, effectType: String) {
        if effectType == "color.lut" {
            applyCubeLutPanel(clipId: clipId)
            return
        }
        guard let proj = project, let seq = sequence, let clip = seq.clips[clipId], let spec = registry[effectType] else { return }
        var params: [String: Any] = [:]
        for (k, ctrl) in spec.controls { params[k] = ctrl.default }
        let fxId = "fx_\(effectType.replacingOccurrences(of: ".", with: "_"))_\(UUID().uuidString)"
        commitOperations(description: "Add \(effectType) to \(clip.name)", operations: [[
            "op": "effect.put",
            "sequenceId": proj.mainSequenceId,
            "clipId": clipId,
            "effectId": fxId,
            "effect": ["type": effectType, "version": spec.version, "enabled": true, "params": params],
            "index": clip.effectOrder.count,
        ]])
    }

    func commitEffectParamsBatch(clipId: String, effectType: String, params: [String: Double]) {
        guard let proj = project, let seq = sequence, let clip = seq.clips[clipId], let spec = registry[effectType] else { return }
        if let existingId = clip.effectOrder.first(where: { clip.effects[$0]?.type == effectType }) {
            let localF = localEffectTime(clip)
            var ops: [[String: Any]] = []
            for (k, v) in params.sorted(by: { $0.key < $1.key }) {
                let existingRaw = clip.effects[existingId]?.params[k]
                let keys = extractKeyframes(from: existingRaw)
                let wireVal: Any
                if !keys.isEmpty {
                    wireVal = settingKeyframe(keys, at: localF, value: v)
                } else {
                    wireVal = v
                }
                ops.append([
                    "op": "effect.param",
                    "sequenceId": proj.mainSequenceId,
                    "clipId": clipId,
                    "effectId": existingId,
                    "param": k,
                    "value": wireVal,
                ])
            }
            commitOperations(description: "Update \(effectType) on \(clip.name)", operations: ops)
        } else {
            var fullParams: [String: Any] = [:]
            for (k, ctrl) in spec.controls { fullParams[k] = params[k] ?? ctrl.default }
            let fxId = "fx_\(effectType.replacingOccurrences(of: ".", with: "_"))_\(UUID().uuidString)"
            commitOperations(description: "Apply \(effectType) on \(clip.name)", operations: [[
                "op": "effect.put",
                "sequenceId": proj.mainSequenceId,
                "clipId": clipId,
                "effectId": fxId,
                "effect": ["type": effectType, "version": spec.version, "enabled": true, "params": fullParams],
                "index": clip.effectOrder.count,
            ]])
        }
    }

    func localEffectTime(_ clip: ClipModel) -> Int64 {
        guard let seq = sequence else { return 0 }
        let position = seq.tracks[clip.trackId]?.kind == "audio" ? frameSample(currentFrame, fps: seq.fps) : currentFrame
        return max(0, min(clip.length - 1, position - clip.start))
    }

    func setParamValueSmart(clipId: String, effectId: String, param: String, value: Double) {
        guard let proj = project, let seq = sequence, let clip = seq.clips[clipId], let fx = clip.effects[effectId] else { return }
        let localF = localEffectTime(clip)
        let existingKeys = extractKeyframes(from: fx.params[param])
        let wireVal: Any
        if !existingKeys.isEmpty {
            wireVal = settingKeyframe(existingKeys, at: localF, value: value)
        } else {
            wireVal = value
        }
        commitOperations(description: "Set \(param)=\(String(format: "%.2f", value))", operations: [[
            "op": "effect.param",
            "sequenceId": proj.mainSequenceId,
            "clipId": clipId,
            "effectId": effectId,
            "param": param,
            "value": wireVal,
        ]])
    }

    func toggleKeyframe(clipId: String, effectId: String, param: String, defaultValue: Double) {
        guard let proj = project, let seq = sequence, let clip = seq.clips[clipId], let fx = clip.effects[effectId] else { return }
        let localF = localEffectTime(clip)
        var keys = extractKeyframes(from: fx.params[param])
        let currentVal = evaluateParamValue(fx.params[param], at: localF, default: defaultValue)

        let wireVal: Any
        if keys.contains(where: { $0.at == localF }) {
            keys.removeAll { $0.at == localF }
            if keys.isEmpty {
                wireVal = currentVal
            } else {
                wireVal = keyframeWire(keys)
            }
        } else {
            wireVal = settingKeyframe(keys, at: localF, value: currentVal)
        }
        commitOperations(description: "Toggle keyframe \(param) @ f\(localF)", operations: [[
            "op": "effect.param",
            "sequenceId": proj.mainSequenceId,
            "clipId": clipId,
            "effectId": effectId,
            "param": param,
            "value": wireVal,
        ]])
    }

    func jumpToAdjacentKeyframe(clipId: String, effectId: String, param: String, direction: Int) {
        guard let seq = sequence, let clip = seq.clips[clipId], let fx = clip.effects[effectId] else { return }
        let keys = extractKeyframes(from: fx.params[param])
        guard !keys.isEmpty else { return }
        let audio = seq.tracks[clip.trackId]?.kind == "audio"
        let localF = (audio ? frameSample(currentFrame, fps: seq.fps) : currentFrame) - clip.start
        func frame(_ at: Int64) -> Int64 {
            audio ? sampleToFrame(clip.start + at, fps: seq.fps) : clip.start + at
        }
        if direction < 0 {
            if let prev = keys.last(where: { $0.at < localF }) {
                seek(to: frame(prev.at))
            }
        } else {
            if let next = keys.first(where: { $0.at > localF }) {
                seek(to: frame(next.at))
            }
        }
    }

    func removeEffect(clipId: String, effectId: String) {
        guard let proj = project else { return }
        commitOperations(description: "Remove effect \(effectId)", operations: [[
            "op": "effect.remove", "sequenceId": proj.mainSequenceId, "clipId": clipId, "effectId": effectId,
        ]])
    }

    func beginMediaDrag(_ assetId: String) -> MediaPlacement? {
        mediaDrag = nil
        guard let engine, let project, let asset = project.assets[assetId], let sequence else { return nil }
        let raw = callFfiRaw { ovp_prepare_asset_placement_json(engine, activeBranch, project.revision, assetId) }
        switch decodeFfi(raw, as: MediaPlacement.Template.self) {
        case .success(let template):
            mediaDrag = MediaPlacement(assetId: assetId, asset: asset, fps: sequence.fps, template: template)
            return mediaDrag
        case .failure(let error):
            errorMessage = error.message
            return nil
        }
    }

    func appendAssetToTimeline(assetId: String) {
        guard let eng = engine, let proj = project else { return }
        let raw = callFfiRaw { ovp_append_asset_json(eng, activeBranch, proj.revision, assetId) }
        switch decodeFfi(raw, as: ReceiptModel.self) {
        case .success(let receipt):
            errorMessage = nil
            refreshAll(after: receipt)
            presentCurrentFrame()
        case .failure(let error): errorMessage = error.message
        }
    }

    func undoLast(redo: Bool = false) {
        guard let eng = engine, let proj = project else { return }
        let raw = callFfiRaw { ovp_history_step_on_branch_json(eng, activeBranch, redo, proj.revision) }
        switch decodeFfi(raw, as: ReceiptModel.self) {
        case .success(let rc):
            errorMessage = nil
            statusMessage = (redo ? "Redone" : "Undone") + " at r\(rc.revision)"
            refreshAll(after: rc)
            presentCurrentFrame()
        case .failure(let err): errorMessage = err.message
        }
    }

    func relinkSelectedClip() {
        guard let eng = engine, let proj = project, let cid = selectedClipId else { return }
        let panel = NSOpenPanel()
        panel.prompt = "Relink Media"
        panel.allowsMultipleSelection = false
        guard panel.runModal() == .OK, let file = panel.url else { return }
        let address = UInt(bitPattern: eng), br = activeBranch, sid = proj.mainSequenceId, rev = proj.revision
        fileTasks += 1
        statusMessage = "Checking the replacement file…"
        fileQueue.async { [weak self] in
            let raw = Self.takeCString(ovp_relink_clip_json(OpaquePointer(bitPattern: address), br, sid, cid, file.path, rev))
            Task { @MainActor [weak self] in
                guard let self, self.engine != nil else { return }
                self.fileTasks -= 1
                switch self.decodeFfi(raw, as: ReceiptModel.self) {
                case .success:
                    self.errorMessage = nil
                    self.refreshAll()
                    self.presentCurrentFrame()
                    self.statusMessage = "Relinked " + file.lastPathComponent
                case .failure(let err): self.errorMessage = err.message
                }
            }
        }
    }

    func chooseHistoryStorage() {
        let alert = NSAlert()
        alert.messageText = "History has reached 2 GiB"
        alert.informativeText = "Both storage choices preserve all undo paths. An archive saves a verified copy beside the local journal."
        alert.addButton(withTitle: "Keep here")
        alert.addButton(withTitle: "Archive a copy")
        alert.addButton(withTitle: "Inspect only")
        let answer = alert.runModal()
        guard answer == .alertFirstButtonReturn || answer == .alertSecondButtonReturn else { return }
        let archive = answer == .alertSecondButtonReturn
        runRecovery("Saving history choice…") { ovp_history_storage_json($0, archive) }
    }

    func recoverFolder() {
        guard let rev = project?.revision else { return }
        let panel = NSOpenPanel()
        panel.canChooseFiles = false
        panel.canChooseDirectories = true
        panel.prompt = "Find matching media"
        guard panel.runModal() == .OK, let folder = panel.url else { return }
        let branch = activeBranch
        runRecovery("Verifying offline media…") { ovp_recover_folder_json($0, branch, folder.path, rev) }
    }

    private func runRecovery(_ message: String, action: @escaping @Sendable (OpaquePointer) -> UnsafeMutablePointer<CChar>?) {
        guard let eng = engine else { return }
        let address = UInt(bitPattern: eng)
        fileTasks += 1
        statusMessage = message
        fileQueue.async { [weak self] in
            let raw = Self.takeCString(action(OpaquePointer(bitPattern: address)!))
            Task { @MainActor [weak self] in
                guard let self else { return }
                self.fileTasks -= 1
                guard raw.contains("\"ok\":true") else { self.errorMessage = raw; return }
                self.refreshAll()
                self.statusMessage = "Project updated"
                if let data = raw.data(using: .utf8),
                   let response = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                   let path = response["data"] as? String {
                    NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: path)])
                }
            }
        }
    }

    private struct MediaImport: Decodable { let receipt: ReceiptModel }
    private var importTimer: Timer?
    private var importCount = 0
    private var importFailures = [String]()

    func importMediaPanel() {
        let panel = NSOpenPanel()
        panel.canChooseFiles = true
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = true
        panel.allowedContentTypes = [.movie, .mpeg4Movie, .quickTimeMovie, .audio, .wav, .aiff, .mp3, .image]
        let copy = NSButton(checkboxWithTitle: "Copy media into the project", target: nil, action: nil)
        copy.state = .on
        let append = NSButton(checkboxWithTitle: "Also append to the timeline", target: nil, action: nil)
        append.state = .off
        let options = NSStackView(views: [copy, append])
        options.orientation = .vertical
        options.alignment = .leading
        panel.accessoryView = options
        panel.isAccessoryViewDisclosed = true
        guard panel.runModal() == .OK else { return }
        for url in panel.urls.sorted(by: { $0.path.localizedStandardCompare($1.path) == .orderedAscending }) {
            importMediaURL(url, autoAppend: append.state == .on, copy: copy.state == .on)
        }
    }

    private(set) var voiceoverTakes: [VoiceoverTake] = []

    func keepVoiceover(_ take: VoiceoverTake, place: Bool) {
        guard !voiceoverTakes.contains(where: { $0.id == take.id }) else { return }
        voiceoverTakes.append(take)
        if place && take.belongs(to: self) {
            acceptVoiceover(take.id, recordedAt: take.revision)
        }
    }

    func discardVoiceover(_ id: URL) throws {
        guard let index = voiceoverTakes.firstIndex(where: { $0.id == id }),
              voiceoverTakes[index].placement != .placing else { return }
        try FileManager.default.removeItem(at: id)
        voiceoverTakes.remove(at: index)
    }

    func acceptVoiceover(_ id: URL, recordedAt revision: Int64? = nil) {
        guard let index = voiceoverTakes.firstIndex(where: { $0.id == id }),
              voiceoverTakes[index].placement == .ready else { return }
        let take = voiceoverTakes[index]
        guard engine != nil, let project, take.belongs(to: self),
              revision == nil || project.revision == revision else {
            errorMessage = "The cut changed while recording. Your take is in " + id.path
            return
        }
        // Claim the live row before launching any work. A stale button or a
        // second Stop cannot start another import or placement.
        voiceoverTakes[index].placement = .placing
        if let aid = take.importedAsset, project.assets[aid] != nil {
            placeVoiceover(take, asset: aid)
        } else {
            importMediaURL(id, autoAppend: false, copy: true, voice: take)
        }
    }

    private func finishVoiceover(_ take: VoiceoverTake, failure: String? = nil) {
        guard let index = voiceoverTakes.firstIndex(where: { $0.id == take.id }) else { return }
        voiceoverTakes[index].placement = failure == nil ? .placed : .ready
        if let failure {
            let notice = "Voiceover \(take.url.lastPathComponent) was saved in Media in \(CutName.display(take.branch)). It was not placed on the timeline. "
            errorMessage = notice + failure
        }
    }

    private func placeVoiceover(_ take: VoiceoverTake, asset: String) {
        motionRequest(["action": "voicePlace", "assetId": asset, "at": take.start]) { [weak self] report in
            let failure = report["error"] as? String ?? "Retry from Takes."
            self?.finishVoiceover(take, failure: report["applied"] as? Bool == true ? nil : failure)
        }
    }

    func importMediaURL(_ url: URL, autoAppend: Bool, copy: Bool = true, voice: VoiceoverTake? = nil, hubOffer: String? = nil) {
        guard let eng = engine else { return }
        let base = url.deletingPathExtension().lastPathComponent
            .replacingOccurrences(of: "[^A-Za-z0-9_-]", with: "_", options: .regularExpression)
        let aid = hubOffer.map { "hub_" + $0 } ?? "a_\(base.prefix(20))_\(UUID().uuidString)"
        let address = UInt(bitPattern: eng)
        fileTasks += 1
        statusMessage = "Importing and verifying \(url.lastPathComponent)…"
        if importCount == 0 {importFailures.removeAll()}
        importCount += 1
        if importTimer == nil {
            importTimer = Timer.scheduledTimer(withTimeInterval: 0.15, repeats: true) { [weak self] _ in
                Task { @MainActor [weak self] in
                    guard let self, let eng = self.engine, self.importCount > 0 else { return }
                    let pct = ovp_import_progress(eng)
                    self.statusMessage = pct < 0 ? "Preparing media…" :
                        (pct < 80 ? "Hashing media · \(pct)%" : "Probing streams · \(pct)%")
                }
            }
        }
        let branch = activeBranch, originalRevision = project?.revision
        fileQueue.async { [weak self] in
            let engine = OpaquePointer(bitPattern: address)
            let raw = Self.takeCString(ovp_media_import_on_branch_json(engine, branch, url.path, aid, copy))
            let result = Self.decodeFfiStatic(raw, as: MediaImport.self)
            #if canImport(NeuralHub)
            if let hubOffer, case .success(let imported) = result {
                Task {
                    _ = await NeuralHub.recordImport(hubOffer, transaction: imported.receipt.transactionId)
                }
            }
            #endif
            // Queue placement with its import. A branch switch or a second file
            // must not redirect this edit or change its expected revision.
            let placement: Result<ReceiptModel, StudioError>?
            if autoAppend, case .success(let imported) = result {
                let placed = Self.takeCString(ovp_append_asset_json(engine, branch, imported.receipt.revision, aid))
                placement = Self.decodeFfiStatic(placed, as: ReceiptModel.self)
            } else {
                placement = nil
            }
            Task { @MainActor [weak self] in
                guard let self, self.engine != nil else { return }
                self.fileTasks -= 1
                self.importCount -= 1
                if self.importCount == 0 {
                    self.importTimer?.invalidate()
                    self.importTimer = nil
                }
                if case .failure(let error) = result {
                    if let voice, let index = self.voiceoverTakes.firstIndex(where: { $0.id == voice.id }) {
                        self.voiceoverTakes[index].placement = .ready
                    }
                    self.importFailures.append(url.lastPathComponent + " · " + error.message)
                    self.errorMessage=self.importFailures.joined(separator:"\n")
                    return
                }
                if self.activeBranch == branch {
                    self.refreshAll()
                    if case .success = placement { self.presentCurrentFrame() }
                }
                if case .failure(let error) = placement {
                    self.importFailures.append("Imported \(url.lastPathComponent) into \(CutName.display(branch)), but couldn't add it to the timeline. " + error.message)
                }
                self.errorMessage = self.importFailures.isEmpty ? nil : self.importFailures.joined(separator:"\n")
                self.statusMessage = "Imported \(url.lastPathComponent) into \(CutName.display(branch))"
                if let voice, case .success(let imported) = result,
                   let index = self.voiceoverTakes.firstIndex(where: { $0.id == voice.id }) {
                    self.voiceoverTakes[index].importedAsset = aid
                    if voice.belongs(to: self), originalRevision == imported.receipt.previousRevision,
                       self.project?.revision == imported.receipt.revision {
                        self.placeVoiceover(voice, asset: aid)
                    } else {
                        self.finishVoiceover(voice, failure: "The cut changed during import. Retry from Takes.")
                    }
                }
            }
        }
    }

    // MARK: - Agent Review, Rebase, Selective Revert, Branches & Pairing

    func selectAndReviewProposal(_ pid: String) {
        guard activeBranch == "main" else { errorMessage = "Switch to the Original Cut to review this proposal."; return }
        guard let eng = engine else { return }
        selectedProposalId = pid
        activeReview = nil
        activeDraftOverlays = []
        compareProposalId = nil
        let rvRaw = callFfiRaw { ovp_proposal_review_json(eng, pid) }
        switch decodeFfi(rvRaw, as: ReviewResultModel.self) {
        case .success(let rv):
            guard rv.proposalId == pid else {
                errorMessage = "The proposal changed. Please review it again."
                return
            }
            activeReview = rv
            extractDraftOverlays(for: pid)
        case .failure(let err):
            errorMessage = err.message
        }
    }

    private func extractDraftOverlays(for pid: String) {
        guard let eng = engine, let seq = sequence else { activeDraftOverlays = []; return }
        let raw = callFfiRaw { ovp_proposal_tx_json(eng, pid, "main") }
        guard let data = raw.data(using: .utf8),
              let env = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let tx = env["data"] as? [String: Any],
              let ops = tx["operations"] as? [[String: Any]] else {
            activeDraftOverlays = []
            return
        }
        var out: [ProposalDraftOverlay] = []
        for op in ops {
            guard (op["op"] as? String) == "clip.trim",
                  let cid = op["clipId"] as? String,
                  let clip = seq.clips[cid],
                  let tr = seq.tracks[clip.trackId] else { continue }
            let bounds = clipFrameBounds(clip, in: seq)
            let edge = op["edge"] as? String ?? "tail"
            let rawDelta = (op["delta"] as? NSNumber)?.int64Value ?? 0
            let deltaF = tr.kind == "audio" ? sampleToFrame(rawDelta, fps: seq.fps) : rawDelta
            if edge == "tail" && deltaF < 0 {
                out.append(ProposalDraftOverlay(
                    id: "\(pid)_\(cid)_tail", trackId: clip.trackId, clipId: cid,
                    hatchStartFrame: bounds.end + deltaF, hatchEndFrame: bounds.end,
                    proposedEdgeFrame: bounds.end + deltaF
                ))
            } else if edge == "head" && deltaF > 0 {
                out.append(ProposalDraftOverlay(
                    id: "\(pid)_\(cid)_head", trackId: clip.trackId, clipId: cid,
                    hatchStartFrame: bounds.start, hatchEndFrame: bounds.start + deltaF,
                    proposedEdgeFrame: bounds.start + deltaF
                ))
            }
        }
        activeDraftOverlays = out
    }

    func previewOnTimeline(_ pid: String) {
        guard activeBranch == "main", let eng = engine, let rv = activeReview,
              rv.proposalId == pid, selectedProposalId == pid else { return }
        let raw = callFfiRaw { ovp_proposal_preview_cut_json(eng, pid, rv.expectedRevision, rv.reviewDigest) }
        switch decodeFfi(raw, as: String.self) {
        case .success(let cut):
            if switchBranch(cut) {
                seek(to: 0)
                statusMessage = "Preview on timeline · Original Cut unchanged. Return to Original to review."
            }
        case .failure(let error): errorMessage = error.message
        }
    }

    func decideProposal(pid: String, decision: String, reason: String) {
        guard activeBranch == "main", let eng = engine, let rv = activeReview,
              rv.proposalId == pid, selectedProposalId == pid else {
            errorMessage = "Review this proposal before deciding."
            return
        }
        let raw = callFfiRaw {
            ovp_proposal_decide_json(eng, pid, rv.expectedRevision, rv.reviewDigest, decision, reason)
        }
        switch decodeFfi(raw, as: ProposalModel.self) {
        case .success(let prop):
            selectedProposalId = nil
            activeReview = nil
            errorMessage = nil
            compareProposalId = nil
            activeDraftOverlays = []
            refreshAll()
            presentCurrentFrame()
            statusMessage = decision == "accept"
                ? "Approved \(pid) → rev r\(prop.receipt?.revision ?? 0)"
                : "Rejected \(pid)"
        case .failure(let err):
            errorMessage = err.message
        }
    }

    enum Recovery: String { case latest, revision, audio, run, compare, checkpoint, restore }

    func recoverHistory(_ action: Recovery, revision: Int64? = nil) {
        struct Preview: Decodable {
            let title: String
            let summary: String
            let confirmation: String?
        }
        guard let eng = engine, let proj = project else { return }
        let branch = activeBranch, directory = projectDir
        var fields: [String:Any] = ["action":"collaboration", "command":"recovery",
            "selection":action.rawValue, "projectId":proj.projectId, "expectedRevision":proj.revision]
        if let revision { fields["revision"] = revision }
        func request() -> String {
            guard let data = try? JSONSerialization.data(withJSONObject: fields),
                  let input = String(data: data, encoding: .utf8) else { return "" }
            return callFfiRaw { ovp_studio_request_json(eng, input, branch) }
        }
        let plan: Preview
        switch decodeFfi(request(), as: Preview.self) {
        case .failure(let err): errorMessage = err.message; return
        case .success(let result): plan = result
        }
        let alert = NSAlert()
        alert.messageText = plan.title
        alert.informativeText = plan.summary
        guard let confirmation = plan.confirmation else {
            alert.addButton(withTitle: "Done")
            alert.runModal()
            return
        }
        alert.addButton(withTitle: "Keep edits")
        alert.addButton(withTitle: plan.title)
        guard alert.runModal() == .alertSecondButtonReturn else { return }
        guard engine == eng, activeBranch == branch, projectDir == directory,
              project?.projectId == proj.projectId, project?.revision == proj.revision else {
            errorMessage = "The cut changed. Review History again."
            return
        }
        fields["apply"] = true
        fields["confirmation"] = confirmation
        switch decodeFfi(request(), as: ReceiptModel.self) {
        case .success(let rc):
            errorMessage = nil
            refreshAll(after: rc)
            presentCurrentFrame()
            statusMessage = "\(plan.title) → r\(rc.revision)"
        case .failure(let err): errorMessage = err.message
        }
    }

    /// Commit the selection only after the requested snapshot is available.
    /// A comparison and its decision always belong to the cut that was reviewed.
    @discardableResult
    func switchBranch(_ branch: String) -> Bool {
        guard let eng = engine else { return false }
        let raw = callFfiRaw { ovp_snapshot_json(eng, branch) }
        let snapshot: ProjectModel
        switch decodeFfi(raw, as: ProjectModel.self) {
        case .success(let next): snapshot = next
        case .failure(let error):
            errorMessage = error.message
            return false
        }
        guard setOriginalAgentAccess(branch == "main", viewing: branch) else { return false }
        if playing { stopTransport() }
        if branch != activeBranch {
            _ = coalescer.issue()
            _ = scopeCoalescer.issue()
            _ = audioSummaryTicket.issue()
            videoScopes = nil
            requestedMix = nil
            completedMix = nil
            audioAnalysis = nil
            clearMediaPreviews()
            selectedClipId = nil
            dragPreview = nil
            inFrame = nil
            outFrame = nil
            selectedProposalId = nil
            activeReview = nil
            activeDraftOverlays = []
            rejectTargetProposalId = nil
            compareProposalId = nil
            branchCompare = nil
            transcriptWords = []
            transcriptSearch = ""
        }
        let previous = sequence?.fps
        sourceViewer.close()
        sourceViewer.copied = []
        sourceViewer.keyCopy = [:]
        participants = []
        mediaDrag = nil
        activeBranch = branch
        project = snapshot
        restorePlayhead(from: previous)
        currentFrame = min(currentFrame, max(0, totalFrames - 1))
        errorMessage = nil
        refreshPanels(eng)
        presentCurrentFrame()
        return true
    }

    @discardableResult
    func createBranch(_ branchId: String) -> Bool {
        guard let eng = engine else { return false }
        let raw = callFfiRaw { ovp_branch_create_json(eng, branchId, activeBranch) }
        struct CreatedCut: Decodable { let branchId: String }
        switch decodeFfi(raw, as: CreatedCut.self) {
        case .success(let result):
            guard switchBranch(result.branchId) else { return false }
            showCuts()
            statusMessage = "Created “\(CutName.display(branchId))”"
            return true
        case .failure(let error):
            errorMessage = error.message
            return false
        }
    }

    private(set) var creatingPortrait = false

    func createPortraitAlternate(follow: Bool, completed: @escaping ([String]) -> Void = { _ in }) {
        guard !creatingPortrait, let eng = engine, let revision = project?.revision else { return }
        struct PortraitResult: Decodable {
            let branchId: String
            let tracked, centered, kept: Int
            let warnings: [String]
        }
        let address = Int(bitPattern: eng), source = activeBranch, directory = projectDir
        creatingPortrait = true
        portraitQueue.async { [weak self] in
            let raw = Self.takeCString(ovp_portrait_alternate_json(
                OpaquePointer(bitPattern: address), source, revision, follow))
            Task { @MainActor [weak self] in
                guard let self else { return }
                self.creatingPortrait = false
                guard let engine = self.engine, self.projectDir == directory else { return }
                switch self.decodeFfi(raw, as: PortraitResult.self) {
                case .failure(let error):
                    self.errorMessage = error.message
                case .success(let result):
                    // Never steal focus if the editor moved on during face analysis.
                    guard self.activeBranch == source, self.project?.revision == revision else {
                        self.refreshPanels(engine)
                        self.statusMessage = "Portrait alternate ready in Cuts"
                        return
                    }
                    guard self.switchBranch(result.branchId) else { return }
                    self.showCuts()
                    self.showSafeGuides = true
                    self.statusMessage = "\(result.tracked) tracked · \(result.centered) centered · \(result.kept) preserved"
                    completed(result.warnings)
                }
            }
        }
    }

    func showCuts() {
        showLeftSidebar = true
        activeSidebarTab = .cuts
    }

    func compareBranch(_ branchId: String) {
        guard let eng = engine else { return }
        let raw = callFfiRaw { ovp_branch_compare_json(eng, branchId, "main") }
        switch decodeFfi(raw, as: BranchCompareModel.self) {
        case .success(let cmp): branchCompare = cmp
        case .failure(let error):
            branchCompare = nil
            errorMessage = error.message
        }
    }

    // MARK: - P3 Branch Squash Merge, P4 Suite Handoffs & P5 OTIO/FCPXML/EDL Interchange

    func stageBranchSquashMerge(_ branchId: String) {
        guard let eng = engine else { return }
        let tag = UUID().uuidString
        let pid = "p_merge_\(tag)"
        let runId = "run_merge_\(tag)"
        let raw = callFfiRaw { ovp_branch_stage_merge_json(eng, branchId, "main", pid, runId) }
        switch decodeFfi(raw, as: BranchMergeStagedPayload.self) {
        case .success(let res):
            guard switchBranch("main") else { return }
            activeRightTab = .review
            showRightSidebar = true
            selectAndReviewProposal(res.proposal.proposalId)
            statusMessage = "Review the changes from “\(CutName.display(branchId))” before applying them to the Original Cut."
        case .failure(let err):
            errorMessage = err.message
        }
    }

    func exportAudacityHandoff(clipId: String) {
        guard let eng = engine, let proj = project else { return }
        guard activeBranch == "main" else {
            errorMessage = "Switch to the Original Cut before sending a Suite handoff."
            return
        }
        let reqId = "aud_\(UUID().uuidString)"
        let raw = callFfiRaw { ovp_handoff_export_audacity_json(eng, proj.mainSequenceId, clipId, reqId, activeBranch) }
        switch decodeFfi(raw, as: HandoffExportPayload.self) {
        case .success(let res):
            errorMessage = nil
            statusMessage = "Saved the isolated 48 kHz stem for Audacity Studio → \(res.payloadPath)"
            NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: res.manifestPath)])
        case .failure(let err):
            errorMessage = err.message
        }
    }

    func exportNeuralChromaHandoff(clipId: String) {
        guard let eng = engine, let proj = project else { return }
        guard activeBranch == "main" else {
            errorMessage = "Switch to the Original Cut before sending a Suite handoff."
            return
        }
        let reqId = "nc_\(UUID().uuidString)"
        let raw = callFfiRaw { ovp_handoff_export_neuralchroma_json(eng, proj.mainSequenceId, clipId, currentFrame, reqId, activeBranch) }
        switch decodeFfi(raw, as: HandoffExportPayload.self) {
        case .success(let res):
            errorMessage = nil
            statusMessage = "Saved one sRGB frame for NeuralChroma → \(res.payloadPath)"
            NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: res.manifestPath)])
        case .failure(let err):
            errorMessage = err.message
        }
    }

    func importHandoffReturnPanel() {
        guard let eng = engine else { return }
        guard activeBranch == "main" else {
            errorMessage = "Switch to the Original Cut before reviewing a Suite handoff."
            return
        }
        let p1 = NSOpenPanel()
        p1.title = "1/2: Select Handoff Manifest (handoff.json)"
        p1.allowedContentTypes = [.json]
        guard p1.runModal() == .OK, let manifestUrl = p1.url else { return }

        let p2 = NSOpenPanel()
        p2.title = "2/2: Select 48 kHz Stereo Audio or a Full-Size Image or Movie"
        p2.allowedContentTypes = [.audio, .wav, .png, .movie, .quickTimeMovie]
        guard p2.runModal() == .OK, let retUrl = p2.url else { return }

        let pid = "p_handoff_ret_\(UUID().uuidString)"
        let raw = callFfiRaw { ovp_handoff_import_return_json(eng, manifestUrl.path, retUrl.path, pid) }
        switch decodeFfi(raw, as: HandoffReturnPayload.self) {
        case .success(let result):
            errorMessage = nil
            activeRightTab = .review
            showRightSidebar = true
            refreshAll()
            selectAndReviewProposal(result.proposal.proposalId)
            statusMessage = result.trimmedSamples == nil
                ? "Review the one-frame retouch on its own video track in Agent Review."
                : "Review the replacement audio in Agent Review. Your clip and mix settings stay in place."
        case .failure(let err):
            errorMessage = err.message
        }
    }

    func exportInterchangePanel(format: String) {
        guard let eng = engine, let proj = project else { return }
        let ext = format == "aaf-json" ? "aaf.json" : format
        let panel = NSSavePanel()
        panel.nameFieldStringValue = "\(proj.name.replacingOccurrences(of: " ", with: "_")).\(ext)"
        panel.prompt = "Export \(format.uppercased())"
        guard panel.runModal() == .OK, let url = panel.url else { return }

        let raw = callFfiRaw { ovp_interchange_export_json(eng, proj.mainSequenceId, format, url.path, activeBranch) }
        switch decodeFfi(raw, as: InterchangeExportPayload.self) {
        case .success(let payload):
            errorMessage = nil
            lastLossReport = payload.lossReport
            showLossReportSheet = true
            statusMessage = "Exported \(format.uppercased()) → \(url.lastPathComponent) (\(payload.lossReport.losses.count) loss notice(s))"
        case .failure(let err):
            errorMessage = err.message
        }
    }

    func importInterchangePanel(format: String) {
        guard fileTasks == 0 && !isExporting else { errorMessage = "Finish the current media operation before switching projects."; return }
        let panel = NSOpenPanel()
        panel.prompt = "Import \(format.uppercased()) Timeline"
        panel.allowedContentTypes = [
            UTType(filenameExtension: format) ?? .plainText,
            .json,
            .xml,
            .plainText,
        ]
        guard panel.runModal() == .OK, let inUrl = panel.url else { return }
        importInterchange(inUrl, format: format)
    }

    func importInterchange(_ inUrl: URL, format: String) {
        guard let eng = engine else { return }
        let destination = NSSavePanel()
        destination.title = "Save Imported Project"
        destination.message = "Choose a new project name and location. The original timeline stays in place."
        destination.allowedContentTypes = [UTType(filenameExtension: "ovp") ?? .package]
        destination.nameFieldStringValue = inUrl.deletingPathExtension().lastPathComponent + ".ovp"
        destination.canCreateDirectories = true
        destination.prompt = "Import"
        guard destination.runModal() == .OK, let outDir = destination.url?.path else { return }
        guard fileTasks == 0 && !isExporting else { errorMessage = "Finish the current media operation before switching projects."; return }

        stopTransport()
        let raw = callFfiRaw { ovp_interchange_import_json(eng, format, inUrl.path, outDir) }
        switch decodeFfi(raw, as: InterchangeImportPayload.self) {
        case .success(let payload):
            switchProject(to: payload.projectDir, snapshot: payload.project, details: payload.inspect)
            lastLossReport = payload.lossReport
            showLossReportSheet = true
            refreshAll()
            presentCurrentFrame()
            statusMessage = "Imported \(format.uppercased()) (\(payload.lossReport.preservedClips) clips, \(payload.lossReport.losses.count) loss notice(s))"
        case .failure(let err):
            errorMessage = err.message
        }
    }

    func openSuiteSheet() {
        refreshJobsAndPlugins()
        showSuiteSheet = true
    }

    func refreshJobsAndPlugins() {
        guard let eng = engine else { return }
        if case .success(let j) = decodeFfi(callFfiRaw { ovp_jobs_list_json(eng) }, as: JobsListPayload.self) {
            jobRecords = j.jobs
        }
        if case .success(let p) = decodeFfi(callFfiRaw { ovp_plugins_scan_json(eng) }, as: PluginsScanPayload.self) {
            verifiedPlugins = p.plugins
        }
    }

    func analyzeLoudness() {
        guard let eng = engine else { return }
        let raw = callFfiRaw { ovp_jobs_submit_local_json(eng, "ovp_local", "audio.bs1770_audit", 0) }
        if raw.contains("\"ok\":true") {
            refreshJobsAndPlugins()
            statusMessage = "Local loudness report ready."
        } else {
            errorMessage = raw
        }
    }

    func loadOcioConfigPanel() {
        let panel = NSOpenPanel()
        panel.prompt = "Load OpenColorIO (.ocio) Config"
        panel.allowedContentTypes = [UTType(filenameExtension: "ocio") ?? .plainText, .plainText]
        guard panel.runModal() == .OK, let url = panel.url else { return }
        loadOcioConfig(url)
    }

    func loadOcioConfig(_ url: URL) {
        guard let eng = engine else { return }
        let raw = callFfiRaw { ovp_ocio_load_json(eng, url.path, "", "") }
        switch decodeFfi(raw, as: OcioLoadedModel.self) {
        case .success(let info):
            ocioInfo = info
            errorMessage = nil
            presentCurrentFrame()
            statusMessage = info.active ? "Loaded OCIO v\(info.profileVersion) (\(info.display) / \(info.view)) — SHA \(info.configHash.prefix(12))…" : "Registered this OCIO configuration. The current project uses its original SDR profile."
        case .failure(let err):
            errorMessage = err.message
        }
    }

    private func agentSetupMessage(_ error: StudioError) -> String {
        let message = error.message.split(separator: "]", maxSplits: 1).last.map(String.init) ?? error.message
        if message.localizedCaseInsensitiveContains("keychain") || message.localizedCaseInsensitiveContains("secure storage") {
            return "Studio couldn’t use your login Keychain. Unlock it and try again."
        }
        return message.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    func startAgentBridge() {
        guard let engine else { return }
        switch decodeFfi(callFfiRaw { ovp_mcp_start_json(engine) }, as: Bool.self) {
        case .success: bridgeError = nil
        case .failure(let error): bridgeError = agentSetupMessage(error)
        }
    }

    func checkAgentSetup() {
        installedAgents = Set(AgentClient.allCases.filter { client in
            let raw = callFfiRaw { ovp_mcp_configure_json(client.rawValue, false) }
            return (try? decodeFfi(raw, as: Bool.self).get()) == true
        })
        refreshGrants()
    }

    func installAgent(_ client: AgentClient) {
        agentError = nil
        agentFeedback = nil
        let raw = callFfiRaw { ovp_mcp_configure_json(client.rawValue, true) }
        switch decodeFfi(raw, as: Bool.self) {
        case .success:
            installedAgents.insert(client)
            agentFeedback = "\(client.name) is set up. \(client.restart) Paste the prompt below into your agent and click Allow in Studio when asked."
        case .failure(let error):
            agentError = agentSetupMessage(error)
        }
    }

    private func pollAgentRequests(completingImport: String? = nil) {
        guard let engine, bridgeError == nil else { return }
        struct Inbox: Decodable {
            let requests: [AgentRequest]
            let draft, lastRequestPairingId: String?
        }
        let raw = callFfiRaw { ovp_mcp_inbox_json(engine) }
        guard case .success(let inbox) = decodeFfi(raw, as: Inbox.self) else { return }
        if let draft = inbox.draft {
            statusMessage = "Agent draft ready in Cuts · \(CutName.display(draft))"
        }
        if lastRequestPairingId != inbox.lastRequestPairingId {
            lastRequestPairingId = inbox.lastRequestPairingId
        }
        updateAgentRequests(inbox.requests, completingImport: completingImport)
    }

    func updateAgentRequests(_ requests: [AgentRequest], completingImport: String? = nil) {
        // The timer can see a finished import before the file queue's callback.
        // Keep the progress view until the callback has processed the result.
        if let id = reviewingImport, !requests.contains(where: { $0.id == id }) { return }
        if let id = completingImport, agentRequests.first?.id == id {
            // Advance directly to the next decision without flashing agent setup.
            agentRequests = requests
            if requests.isEmpty { showPairingSheet = false }
            return
        }
        guard requests != agentRequests else { return }
        let newRequest = requests.contains { req in !agentRequests.contains { $0.id == req.id } }
        // Keep the current decision in front if another client connects.
        let visible = agentRequests.first?.id
        if let visible, !requests.contains(where: { $0.id == visible }) {
            // Keep a click intended for an expired decision off the next client.
            agentRequests = []
            return
        }
        agentRequests = requests.filter { $0.id == visible } + requests.filter { $0.id != visible }
        if newRequest {
            agentError = nil
            showPairingSheet = true
            if !NSApp.isActive { NSApp.requestUserAttention(.informationalRequest) }
        }
    }

    func decideAgent(_ request: AgentRequest, allow: Bool, minutes: Int, mode: AgentAccessMode = .trusted, mediaFolder: String? = nil) {
        guard let engine, request.files == nil else { return }
        agentError = nil
        let folder = mode == .supervised ? "" : mediaFolder ?? ""
        let raw: String
        if allow && request.exportCut == nil {
            raw = callFfiRaw { ovp_mcp_allow_json(engine, request.id, Int64(minutes), mode.rawValue, folder) }
        } else {
            raw = callFfiRaw { ovp_mcp_decide_json(engine, request.id, allow, Int64(minutes)) }
        }
        switch decodeFfi(raw, as: Bool.self) {
        case .success:
            if request.exportCut != nil {
                agentFeedback = allow ? "Export requested. Your agent can check progress." : "Export declined."
            } else {
                agentFeedback = allow
                    ? "\(request.name) can now work on \(agentProjectName) (\(mode.title)\(minutes == 0 ? ", until revoked" : "")). Ask for a reel in \(request.name) and play it on the timeline."
                    : "Access declined. \(request.name) can ask again in a minute."
            }
            statusMessage = agentFeedback ?? ""
            refreshGrants()
        case .failure(let error): agentError = agentSetupMessage(error)
        }
        pollAgentRequests()
        if allow, agentError == nil, agentRequests.isEmpty { showPairingSheet = false }
    }

    func reviewMediaImport(_ request: AgentRequest, allow: Bool) {
        guard let engine, let files = request.files, reviewingImport == nil else { return }
        let address = UInt(bitPattern: engine)
        agentError = nil
        agentFeedback = nil
        reviewingImport = request.id
        fileTasks += 1
        if allow { statusMessage = "Checking \(files.count) files from \(request.name)…" }
        fileQueue.async { [weak self] in
            let raw = Self.takeCString(ovp_mcp_decide_json(OpaquePointer(bitPattern: address), request.id, allow, 0))
            Task { @MainActor [weak self] in
                guard let self, self.engine != nil else { return }
                self.fileTasks -= 1
                guard self.reviewingImport == request.id else { return }
                self.reviewingImport = nil
                switch self.decodeFfi(raw, as: Bool.self) {
                case .success:
                    if allow { self.refreshAll() }
                    self.statusMessage = allow
                        ? "Media from \(request.name) is ready in the media pool."
                        : "Import declined. No files were added."
                case .failure(let error):
                    self.errorMessage = self.agentSetupMessage(error)
                    self.statusMessage = "Import failed. No changes to the media pool."
                }
                self.pollAgentRequests(completingImport: request.id)
            }
        }
    }

    private func refreshGrants() {
        guard let engine else { return }
        switch decodeFfi(callFfiRaw { ovp_pairing_list_json(engine) }, as: [GrantModel].self) {
        case .success(let list): grants = list
        case .failure(let error): grants = []; agentError = agentSetupMessage(error)
        }
    }

    func revokeAgentGrant(pairingId: String) {
        guard let eng = engine else { return }
        agentError = nil
        let raw = callFfiRaw { ovp_pairing_revoke_json(eng, pairingId) }
        if case .failure(let err) = decodeFfi(raw, as: Bool.self) {
            agentError = agentSetupMessage(err)
            return
        }
        refreshGrants()
        agentFeedback = "Access removed. The next request will need your approval."
        statusMessage = "Revoked agent access"
    }

    // MARK: - Track #2: On-Device Speech Transcription, .SRT/.VTT Import & Transcript/Silence Cuts

    func transcribeCurrentSequence() {
        guard let eng = engine, let proj = project, let seq = sequence else { return }
        isTranscribing = true
        errorMessage = nil
        statusMessage = "Bouncing 48 kHz sequence mix for on-device speech recognition…"
        let seqId = proj.mainSequenceId
        let transcriptRoot = projectDir
        let transcriptRevision = proj.revision
        let totalF = sequenceTotalFrames(seq)
        let br = activeBranch
        let fps = seq.fps
        let wavPath = FileManager.default.temporaryDirectory.appendingPathComponent("ovp-\(UUID().uuidString).wav").path
        let engAddr = UInt(bitPattern: eng)

        derivativeQueue.async { [weak self] in
            let engPtr = OpaquePointer(bitPattern: engAddr)
            let bounceRaw = Self.takeCString(ovp_bounce_audio_wav_json(engPtr, seqId, 0, totalF, wavPath, br))
            guard case .success = Self.decodeFfiStatic(bounceRaw, as: BounceWavPayload.self) else {
                Task { @MainActor [weak self] in
                    self?.isTranscribing = false
                    self?.errorMessage = "Audio bounce failed: \(bounceRaw)"
                }
                return
            }
            Task {
                defer { try? FileManager.default.removeItem(atPath: wavPath) }
                let res = await SpeechTranscriber.transcribeWav(url: URL(fileURLWithPath: wavPath), fps: fps)
                await MainActor.run { [weak self] in
                    guard let self else { return }
                    self.isTranscribing = false
                    guard self.projectDir == transcriptRoot, self.activeBranch == br, self.project?.revision == transcriptRevision else {
                        self.statusMessage = "The edit changed during transcription. Transcribe the current mix again."
                        return
                    }
                    switch res {
                    case .success(let words):
                        self.transcriptWords = words
                        self.activeSidebarTab = .transcript
                        self.statusMessage = words.isEmpty
                            ? "On-device transcription finished — no speech words detected in audio mix"
                            : "Transcribed \(words.count) word(s) on-device"
                    case .failure(let err):
                        self.errorMessage = err.message
                    }
                }
            }
        }
    }

    func importTranscriptPanel() {
        let panel = NSOpenPanel()
        panel.canChooseFiles = true
        panel.canChooseDirectories = false
        panel.allowedContentTypes = [
            UTType(filenameExtension: "srt") ?? .plainText,
            UTType(filenameExtension: "vtt") ?? .plainText,
            .plainText,
        ]
        panel.prompt = "Import .SRT / .VTT Transcript"
        guard panel.runModal() == .OK, let url = panel.url else { return }
        importTranscript(url)
    }

    func importTranscript(_ url: URL) {
        guard let seq = sequence else { return }
        do {
            let text = try String(contentsOf: url, encoding: .utf8)
            let parsed = SpeechTranscriber.parseSrtOrVtt(text: text, fps: seq.fps)
            guard !parsed.isEmpty else {
                errorMessage = "No timed captions found in \(url.lastPathComponent)."
                return
            }
            transcriptWords = parsed
            activeSidebarTab = .transcript
            errorMessage = nil
            statusMessage = "Imported \(parsed.count) timed words from \(url.lastPathComponent)"
        } catch {
            errorMessage = "Could not read transcript: \(error.localizedDescription)"
        }
    }

    func stageTightenSilences(minDurationMs: Int = 350) {
        guard let seq = sequence, let aud = audioAnalysis, requestedMix != nil, completedMix == requestedMix else {
            statusMessage = "Audio analysis unavailable yet"
            return
        }
        let minSamples = Int64(minDurationMs) * 48
        let candidates = aud.silence
            .filter { ($0.endSample - $0.startSample) >= minSamples }
            .sorted { ($0.endSample - $0.startSample) > ($1.endSample - $1.startSample) }

        guard let longest = candidates.first else {
            statusMessage = "No silence intervals ≥ \(minDurationMs) ms detected in sequence."
            return
        }
        // Leave 2-frame (~83 ms) breathing room on each side so speech transients stay crisp
        let f0 = sampleToFrame(longest.startSample, fps: seq.fps) + 2
        let f1 = sampleToFrame(longest.endSample, fps: seq.fps) - 2
        guard f1 > f0 + 2 else {
            statusMessage = "Longest silence interval is already tighter than 2-frame margin."
            return
        }
        stageRemoveTranscriptRange(startFrame: f0, endFrame: f1, label: "Tighten \(f1 - f0)f silence")
    }

    func stageRemoveTranscriptRange(startFrame: Int64, endFrame: Int64, label: String) {
        guard let eng = engine, let proj = project, let seq = sequence else { return }
        let s0 = max(0, startFrame)
        let s1 = max(s0 + 1, endFrame)

        guard activeBranch == "main" else {
            errorMessage = "Switch to the Original Cut to stage a transcript cut."
            return
        }
        // Never pick an arbitrary overlay or silently cut only part of a word.
        let pictures = seq.clips.filter { _, clip in
            let track = seq.tracks[clip.trackId]
            return track?.kind == "video" && track?.enabled == true && clip.enabled
                && clip.start <= s0 && s1 <= clip.start + clip.length
        }
        guard !pictures.isEmpty else {
            errorMessage = "Choose a range within a single picture clip. This range crosses a cut or gap."
            return
        }
        let selected = selectedClipId.flatMap { pictures[$0] == nil ? nil : $0 }
        guard let primary = selected ?? (pictures.count == 1 ? pictures.keys.first : nil),
              let picture = pictures[primary] else {
            errorMessage = "Several picture clips cover this word. Select the picture you want to cut."
            return
        }
        let cutStart = s0, cutEnd = s1
        let tag = UUID().uuidString
        var ops: [[String: Any]] = []
        let members = seq.clips.filter { id, clip in
            id == primary || (picture.linkGroup != nil && picture.linkGroup == clip.linkGroup)
        }
        let startSample = frameSample(cutStart, fps: seq.fps)
        let endSample = frameSample(cutEnd, fps: seq.fps)
        let needsRightGroup = picture.linkGroup != nil && members.values.contains {
            $0.start < (seq.tracks[$0.trackId]?.kind == "audio" ? startSample : cutStart)
        }
        for id in members.keys.sorted() {
            guard let clip = members[id] else { continue }
            let audio = seq.tracks[clip.trackId]?.kind == "audio"
            let lo = audio ? startSample : cutStart
            let hi = audio ? endSample : cutEnd
            let end = clip.start + clip.length
            guard clip.start <= lo, hi <= end, lo < hi else {
                errorMessage = "The word extends outside a linked clip. Adjust the selection or edit the clips on the timeline."
                return
            }
            var right = id
            if clip.start < lo && hi < end {
                let middle = "middle_\(UUID().uuidString)"
                right = "right_\(UUID().uuidString)"
                ops.append(["op": "clip.split", "sequenceId": proj.mainSequenceId, "clipId": id, "at": lo, "rightId": middle])
                ops.append(["op": "clip.split", "sequenceId": proj.mainSequenceId, "clipId": middle, "at": hi, "rightId": right])
                ops.append(["op": "clip.remove", "sequenceId": proj.mainSequenceId, "clipId": middle, "mode": "ripple"])
            } else if clip.start == lo && end == hi {
                ops.append(["op": "clip.remove", "sequenceId": proj.mainSequenceId, "clipId": id, "mode": "ripple"])
            } else {
                let head = clip.start == lo
                ops.append(["op": "clip.trim", "sequenceId": proj.mainSequenceId, "clipId": id,
                            "edge": head ? "head" : "tail", "delta": head ? hi - lo : lo - hi, "mode": "ripple"])
            }
            if hi < end && needsRightGroup {
                ops.append(["op": "clip.link", "sequenceId": proj.mainSequenceId,
                            "clipId": right, "linkGroup": "splice_\(tag)"])
            }
        }

        let pid = "p_script_\(tag)"
        let runId = "run_script_\(tag)"
        let txObj: [String: Any] = [
            "apiVersion": proj.schemaVersion,
            "projectId": proj.projectId,
            "branchId": "main",
            "baseRevision": proj.revision,
            "transactionId": "tx_\(pid)",
            "description": "\(label) (f\(cutStart)..f\(cutEnd))",
            "operations": ops,
        ]
        guard let txData = try? JSONSerialization.data(withJSONObject: txObj),
              let txJson = String(data: txData, encoding: .utf8) else { return }
        let raw = callFfiRaw { ovp_proposal_stage_json(eng, "script-assistant", pid, runId, txJson) }
        switch decodeFfi(raw, as: ProposalModel.self) {
        case .success:
            errorMessage = nil
            activeRightTab = .review
            showRightSidebar = true
            refreshAll()
            selectAndReviewProposal(pid)
            seek(to: max(0, cutStart - 2))
            statusMessage = "Staged transcript edit \(pid): \(label) — review & approve in Agent Review"
        case .failure(let err):
            errorMessage = err.message
        }
    }

    // MARK: - Export Preflight & Checked Master Export

    func openExportSheet() {
        guard let eng = engine, let proj = project else { return }
        exportReport = nil
        preflight = nil
        exportCheckFailure = nil
        showExportSheet = true
        let address = UInt(bitPattern: eng), branch = activeBranch, sid = proj.mainSequenceId, revision = proj.revision
        fileTasks += 1
        fileQueue.async { [weak self] in
            let raw = Self.takeCString(ovp_export_preflight_json(OpaquePointer(bitPattern: address), sid, branch))
            Task { @MainActor [weak self] in
                guard let self, self.engine != nil else { return }
                self.fileTasks -= 1
                guard self.activeBranch == branch, self.project?.revision == revision else {
                    if self.showExportSheet { self.openExportSheet() }
                    return
                }
                switch self.decodeFfi(raw, as: PreflightModel.self) {
                case .success(let pf): self.preflight = pf
                case .failure(let err):
                    self.exportCheckFailure = err.message
                    self.errorMessage = err.message
                }
            }
        }
    }

    func printOutput(_ kind: String, id: String = "") {
        guard let engine, let proj = project else { return }
        let dialog = NSSavePanel()
        dialog.allowedContentTypes = kind == "still" ? [.png] : [.wav]
        dialog.nameFieldStringValue = kind + "-r" + String(proj.revision) + (kind == "still" ? ".png" : ".wav")
        guard dialog.runModal() == .OK, let file=dialog.url else {return}
        let br=activeBranch, revision=proj.revision, at=currentFrame
        let address=UInt(bitPattern:engine)
        fileTasks += 1
        statusMessage = "Rendering " + file.lastPathComponent
        fileQueue.async { [weak self] in
            let raw=Self.takeCString(ovp_print_output_json(OpaquePointer(bitPattern:address),br,revision,file.path,kind,id,at))
            Task { @MainActor [weak self] in
                guard let self else {return}
                self.fileTasks -= 1
                switch self.decodeFfi(raw,as:AnyCodable.self) {
                case .failure(let err): self.errorMessage=err.message
                case .success: self.statusMessage="Saved " + file.lastPathComponent
                }
            }
        }
    }

    func cancelExport() {
        drainingDeliveries = false
        if let engine { _ = ovp_export_progress(engine, true) }
    }

    struct Delivery: Identifiable, Codable {
        var id = UUID()
        var restored = false
        var audioKind:String?
        var audioTarget:String?
        let revision: Int64
        let branch: String
        let sequence: String
        let path: String
        let preset: String
        let start: Int64
        let end: Int64
        var status = "Queued"
    }
    private var deliveryKey: String?
    var deliveries: [Delivery] = [] {
        didSet {
            guard let key = deliveryKey else { return }
            if deliveries.isEmpty {
                UserDefaults.standard.removeObject(forKey: key)
            } else if let data = try? JSONEncoder().encode(deliveries) {
                UserDefaults.standard.set(data, forKey: key)
            }
        }
    }
    private func restoreDeliveries(for projectID: String, directory: String) {
        deliveryKey = nil
        deliveries = []
        drainingDeliveries = false
        let key = "ovp.deliveries.v1." + projectID + ":" + URL(fileURLWithPath: directory).standardizedFileURL.path
        guard let data = UserDefaults.standard.data(forKey: key) else { deliveryKey = key; return }
        guard var jobs = try? JSONDecoder().decode([Delivery].self, from: data) else {
            errorMessage = "The saved delivery queue is unreadable. New jobs will only last for this session."
            return
        }
        for index in jobs.indices {
            jobs[index].restored = true
            if jobs[index].status == "Rendering" { jobs[index].status = "Interrupted. Check the output and retry." }
        }
        deliveryKey = key
        deliveries = jobs
    }
    private var drainingDeliveries = false

    private func deliveryConflict(_ path: String, except: UUID? = nil) -> Bool {
        let url = URL(fileURLWithPath: path).standardizedFileURL.resolvingSymlinksInPath()
        let sensitive = (try? url.deletingLastPathComponent().resourceValues(forKeys: [.volumeSupportsCaseSensitiveNamesKey]))?.volumeSupportsCaseSensitiveNames ?? false
        return deliveries.contains { other in
            guard other.id != except, ["Queued","Rendering"].contains(other.status) else { return false }
            let candidate = URL(fileURLWithPath: other.path).standardizedFileURL.resolvingSymlinksInPath()
            return sensitive ? url.path == candidate.path : url.path.caseInsensitiveCompare(candidate.path) == .orderedSame
        }
    }

    func queueAudio(_ kind:String, id:String="") {
        guard let project, !isExporting else {return}
        let picker=NSSavePanel()
        picker.allowedContentTypes=[.wav]
        picker.nameFieldStringValue=(id.isEmpty ? kind : id)+"-r"+String(project.revision)+".wav"
        guard picker.runModal() == .OK, let path=picker.url?.standardizedFileURL.path else {return}
        if deliveryConflict(path) {
            errorMessage="Choose a unique file for this delivery."
            return
        }
        deliveries.append(Delivery(audioKind:kind,audioTarget:id,revision:project.revision,branch:activeBranch,sequence:project.mainSequenceId,path:path,preset:"wav",start:-1,end:-1))
    }

    func runExport(preset: String, outPath: String, marked: Bool = false, queueOnly: Bool = false,
                   confirm: ((Delivery, Bool) -> Bool)? = nil) {
        guard let proj = project else { return }
        var start: Int64 = -1, end: Int64 = -1
        if marked {
            guard let lo = inFrame, let hi = outFrame, lo <= hi else {
                errorMessage = "Mark In and Out before rendering a range."
                return
            }
            start = lo
            end = hi + 1
        }
        let path = URL(fileURLWithPath: outPath).standardizedFileURL.path
        if deliveryConflict(path) {
            errorMessage = "A delivery already uses this output. Choose another file."
            return
        }
        let item = Delivery(revision: proj.revision, branch: activeBranch, sequence: proj.mainSequenceId,
                            path: path, preset: preset, start: start, end: end)
        if queueOnly {
            deliveries.append(item)
        } else {
            // A direct export isn't a saved job until the user approves it.
            dispatchDelivery(item, index: nil, drain: false, confirm: confirm)
        }
    }

    // Check at dispatch, including retries. A destination may have acquired
    // a newer export after the job was first added or after a failed render.
    func startDeliveries(only: UUID? = nil, retry: Bool = false,
                         confirm: ((Delivery, Bool) -> Bool)? = nil) {
        guard let index = deliveries.firstIndex(where: { job in
            if retry { return job.id == only && !["Verified","Saved","Queued","Rendering"].contains(job.status) }
            return job.status == "Queued" && (only == nil || job.id == only)
        }) else { return }
        dispatchDelivery(deliveries[index], index: index, drain: only == nil, confirm: confirm)
    }

    private func dispatchDelivery(_ item: Delivery, index: Int?, drain: Bool,
                                  confirm: ((Delivery, Bool) -> Bool)?) {
        guard !isExporting, let eng = engine else { return }
        let key = deliveryKey
        drainingDeliveries = false
        guard !deliveryConflict(item.path, except: item.id) else {
            errorMessage = "Another delivery uses this output. Choose a different file."
            return
        }
        let exists = FileManager.default.fileExists(atPath: item.path)
        if item.restored || exists {
            let allowed: Bool
            if let confirm { allowed = confirm(item, exists) }
            else {
                let alert = NSAlert()
                alert.messageText = exists ? "Replace " + URL(fileURLWithPath: item.path).lastPathComponent + "?" : "Resume this saved delivery?"
                alert.informativeText = "Render " + CutName.display(item.branch) + " r" + String(item.revision) + " to " + item.path
                alert.addButton(withTitle: exists ? "Replace" : "Resume")
                alert.addButton(withTitle: "Cancel")
                allowed = alert.runModal() == .alertFirstButtonReturn
            }
            guard !isExporting, engine == eng, deliveryKey == key else { return }
            if let index {
                guard deliveries.indices.contains(index), deliveries[index].id == item.id,
                      deliveries[index].status == item.status else { return }
                if !allowed && exists && item.status == "Queued" {
                    deliveries[index].status = "Cancelled"
                }
            }
            guard allowed, !deliveryConflict(item.path, except: item.id) else { return }
        }
        drainingDeliveries = drain
        var approved = item
        approved.restored = false
        approved.status = "Rendering"
        let job = approved
        if let index { deliveries[index] = job }
        else { deliveries.append(job) }
        isExporting = true
        let seqId = job.sequence
        let br = job.branch
        let engAddr = UInt(bitPattern: eng)
        exportProgress = 0
        exportTimer = Timer.scheduledTimer(withTimeInterval: 0.15, repeats: true) { [weak self] _ in
            Task { @MainActor [weak self] in
                guard let self, let eng = self.engine else { return }
                let value = ovp_export_progress(eng, false)
                if value >= 0 { self.exportProgress = Int(value) }
            }
        }
        exportQueue.async { [weak self] in
            let engPtr = OpaquePointer(bitPattern: engAddr)
            let raw: String
            if let kind=job.audioKind {
                raw=Self.takeCString(ovp_print_output_json(engPtr,br,job.revision,job.path,kind,job.audioTarget ?? "",0))
            } else {
                raw=Self.takeCString(ovp_render_range_json(engPtr, seqId, job.preset, job.path, br, job.revision, job.start, job.end))
            }
            Task { @MainActor [weak self] in
                guard let self else { return }
                self.exportTimer?.invalidate()
                self.isExporting = false
                guard let index = self.deliveries.firstIndex(where: { $0.id == job.id }) else { return }
                defer { if self.drainingDeliveries { self.startDeliveries() } }
                if job.audioKind != nil {
                    switch self.decodeFfi(raw,as:AnyCodable.self) {
                    case .success:
                        self.deliveries[index].status="Saved"
                        self.statusMessage="Saved WAV → "+job.path
                        self.errorMessage=nil
                    case .failure(let error):
                        self.deliveries[index].status=error.message
                        self.errorMessage=error.message
                    }
                    return
                }
                switch self.decodeFfi(raw, as: ExportReportModel.self) {
                case .success(let rep):
                    self.deliveries[index].status = "Verified"
                    self.exportReport = rep
                    self.errorMessage = nil
                    self.statusMessage = "Verified export (\(rep.verifiedDecodedFrames) frames) → \(rep.outputPath)"
                case .failure(let err):
                    self.deliveries[index].status = err.message
                    self.errorMessage = err.message
                }
            }
        }
    }
}

#if canImport(NeuralHub)
import NeuralHub
#endif

extension StudioStore {
    func receiveHub(existing: Bool, stillActive: @escaping @MainActor () -> Bool) {
        #if canImport(NeuralHub)
        guard let target = project, let session = engine else { return }
        let branch = activeBranch, directory = projectDir
        Task { @MainActor in
            do {
                let item = try await NeuralHub.create(["video.mp4.v1", "image.png.v1", "audio.wav.v1"], existing: existing)
                guard let file = item.file, ["mp4","png","wav"].contains(file.pathExtension) else { return }
                @MainActor func unchanged() -> Bool {
                    stillActive() && self.engine == session && self.projectDir == directory &&
                    self.project?.projectId == target.projectId && self.project?.revision == target.revision &&
                    self.activeBranch == branch
                }
                guard unchanged() else { errorMessage = "The project or cut changed. The received file was kept separately."; return }
                if target.assets["hub_" + item.id] != nil {
                    _ = await NeuralHub.recordImport(item.id, transaction: "hub_" + item.id)
                    statusMessage = "This asset is already in the project."
                    return
                }
                let info = try JSONSerialization.jsonObject(with: item.output) as? [String: Any]
                var description = info?["message"] as? String ?? file.pathExtension.uppercased()
                if let samples = info?["samples"] as? Int, let rate = info?["rate"] as? Int, rate > 0 {
                    description += String(format: " · %.2f seconds", Double(samples) / Double(rate))
                }
                let alert = NSAlert()
                alert.messageText = "Import from Neural Hub?"
                alert.informativeText = "Copy \(description) to \(target.name) / \(CutName.display(branch)). No clip will be added."
                alert.addButton(withTitle: "Import Media")
                alert.addButton(withTitle: "Cancel")
                guard alert.runModal() == .alertFirstButtonReturn, unchanged() else { return }
                guard await NeuralHub.validateImport(item.id), unchanged() else {
                    errorMessage = "The offer or destination changed. Review the asset again."
                    return
                }
                importMediaURL(file, autoAppend: false, copy: true, hubOffer: item.id)
            } catch { errorMessage = error.localizedDescription }
        }
        #else
        errorMessage = "Install a Neural Hub enabled build of OVP Studio to continue."
        #endif
    }
}
