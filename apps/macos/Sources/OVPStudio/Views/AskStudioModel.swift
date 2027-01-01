import Foundation
import Observation
import COvpEngine

struct HelpContext: Encodable, Equatable, Sendable {
    let editor = "mac"
    var projectOpen = false
    var hasMedia = false
    var hasClips = false
    var onOriginal = false
    var selection = "none"
    var locked = false
    var taskActive = false

    @MainActor init(_ store: StudioStore? = nil) {
        guard let store, store.project != nil else { return }
        projectOpen = true
        hasMedia = store.project?.assets.isEmpty == false
        hasClips = store.sequence?.clips.isEmpty == false
        onOriginal = store.activeBranch == "main"
        taskActive = store.participants.contains { !$0.cancelled && !$0.paused }
        if let clip = store.selectedClip, let track = store.sequence?.tracks[clip.trackId] {
            selection = track.kind == "audio" ? "audio" : "picture"
            locked = track.locked
        }
    }

    var suggestions: [String] {
        let first = "How do I make my first video?"
        if !projectOpen {
            return [first, "How do I try North Atlantic?", "Where do I create a blank project?"]
        }
        if !hasClips {
            return [first, hasMedia ? "How do I put a video on the timeline?" : "How do I import files?",
                    "What is a playhead?"]
        }
        return [first, selection == "audio" ? "How do I duck background music?" : "How do I do color grading?",
                taskActive ? "How do I undo only the agent’s mix?" : "How do I export an MP4?"]
    }
}

struct HelpStatus: Decodable, Sendable {
    struct Progress: Decodable, Sendable {
        let stage: String
        let bytes: Int
    }
    let installed: Bool
    let incomplete: Bool
    let unavailable: String?
    var work: Progress?
}

struct HelpInfo: Decodable, Sendable {
    struct Model: Decodable, Sendable {
        let name, license, summary, licenseSha256, licensor: String
        let bytes: Int
    }
    struct Lesson: Decodable, Sendable, Identifiable {
        let id, group, label, question: String
        let count: Int
    }
    struct Entry: Decodable, Identifiable, Sendable {
        let term: String
        let aliases: [String]
        var id: String { term }
    }
    let glossary: [Entry]
    let lessons: [Lesson]
    let model: Model
    let licenseText: String
    var status: HelpStatus
}

struct HelpAnswer: Decodable, Sendable {
    struct Topic: Decodable, Sendable, Identifiable {
        let id, title, chapter: String
        let passages: [String]
    }
    struct StepReply: Decodable, Sendable {
        let title, button: String
        let waiting: Bool
    }
    let stepReply: StepReply?
    let definition: HelpWord?
    var localHint: String?

    // The playhead and range marks can change without changing the
    // selected clip. Don't keep asking for a completed prerequisite.
    func applies(to preparation: String?) -> Bool {
        stepReply?.waiting != true || (localHint != nil && localHint == preparation)
    }

    func guideButton(current: Bool) -> String? {
        guard let reply = stepReply else { return nil }
        return reply.waiting && !current ? "Show me this step" : reply.button
    }
    struct Scope: Decodable, Sendable {
        let label, instructions: String
    }
    let mode: String
    let source: Topic?
    let destinations: [HelpDestination]
    let scopes: [Scope]
    let excerpts: [String]
    let passageIds: [Int]
    let highlight: Int?
    let related: [Topic]
    let hint, notice, panel: String?
}

struct HelpTurn: Identifiable {
    let id = UUID()
    let text: String
    let context: HelpContext
    let answer: HelpAnswer
}

private struct HelpRequest: Encodable, Sendable {
    struct Place: Encodable, Sendable {
        let lesson: String
        let index: Int
        let state: String

        init?(_ target: HelpDestination, index: Int, state: String) {
            guard let id = target.lesson, target.steps.indices.contains(index) else { return nil }
            self.lesson = id
            self.index = (target.offset ?? 0) + index
            self.state = state
        }
    }

    struct Question: Encodable, Sendable {
        let step: Place?
        let text: String
        let previousTopic: String?
        let previousPassages: [Int]
        let useModel: Bool
        let context: HelpContext
    }

    let action: String
    var licenseSha256: String?
    var question: Question?

    private struct Envelope<T: Decodable>: Decodable {
        struct Failure: Decodable { let message: String }
        let ok: Bool
        let data: T?
        let error: Failure?
    }

    // The engine-independent help ABI takes no project or editor pointer.
    private func execute<T: Decodable>(_ type: T.Type) throws -> T? {
        let input = String(decoding: try JSONEncoder().encode(self), as: UTF8.self)
        guard let result = ovp_help_request_json(input) else {
            throw StudioError(message: "The help service could not respond.")
        }
        defer { ovp_string_free(result) }
        let message = try JSONDecoder().decode(Envelope<T>.self, from: Data(String(cString: result).utf8))
        guard message.ok else { throw StudioError(message: message.error?.message ?? "Help is unavailable.") }
        return message.data
    }

    func read<T: Decodable & Sendable>(_ type: T.Type) async throws -> T {
        try await Task.detached(priority: .userInitiated) {
            guard let data = try execute(type) else { throw StudioError(message: "Missing help response.") }
            return data
        }.value
    }

    func perform() async throws {
        try await Task.detached(priority: .utility) { _ = try execute(Bool.self) }.value
    }

    static func cancel() { _ = try? HelpRequest(action: "cancel").execute(Bool.self) }
}

@MainActor @Observable
final class AskStudioModel {
    private(set) var info: HelpInfo?
    private(set) var turns: [HelpTurn] = []
    private(set) var busy: String?
    private(set) var stopping = false
    private(set) var pending = ""
    var text = ""
    var problem: String?
    var setup = false
    var accepted = false
    var confirmRemoval = false
    var manualOnly = false
    var inviteDismissed = false
    private(set) var bookmark: (target: HelpDestination, index: Int)?
    private var resumedAfter: UUID?

    var modelLabel: String {
        if useModel { return "LFM3 · On device" }
        if info?.status.installed == true { return "LFM3 · Off" }
        if info?.status.unavailable != nil { return "Model details" }
        return info?.status.incomplete == true ? "Download options" : "Add local AI…"
    }
    private var generation = 0
    private var closed = false

    init(resuming guide: GuidedHelp? = nil) {
        guard let guide else { return }
        bookmark = (guide.target, guide.index)
        turns = guide.turns
        resumedAfter = turns.last?.id
        text = guide.draft
        manualOnly = guide.manualOnly
        inviteDismissed = guide.inviteDismissed
    }

    var useModel: Bool {
        info?.status.installed == true && info?.status.unavailable == nil && !manualOnly
    }

    func load() async {
        let ticket = generation
        do {
            let value = try await HelpRequest(action: "info").read(HelpInfo.self)
            if !closed && ticket == generation { info = value }
        } catch {
            if !closed { problem = "Model settings are unavailable. You can still ask the manual." }
        }
    }

    func toggleSetup() {
        guard busy == nil else { return }
        inviteDismissed = true
        setup.toggle()
        accepted = false
        confirmRemoval = false
        problem = nil
    }

    func clear() {
        bookmark = nil
        resumedAfter = nil
        turns = []
        text = ""
        problem = nil
    }

    func close() {
        closed = true
        stop()
        clear()
        accepted = false
    }

    func stop() {
        guard let busy, busy != "remove" else { return }
        stopping = true
        HelpRequest.cancel()
    }

    nonisolated static func cancelOnExit() { HelpRequest.cancel() }

    func ask(_ input: String, context: HelpContext, aboutGuide: Bool = false, preparation: String? = nil) async {
        let value = input.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !value.isEmpty, !closed, busy == nil else { return }
        let previous = turns.last?.answer
        // A new, specific question gets its own follow-ups. The shortcuts
        // on the pinned step always refer to the editor's actual position.
        var step: HelpRequest.Place?
        if let bookmark, aboutGuide || resumedAfter == turns.last?.id || previous?.stepReply?.waiting == true || previous?.source == nil {
            step = HelpRequest.Place(bookmark.target, index: bookmark.index, state: preparation == nil ? "guiding" : "blocked")
        } else if let previous, previous.destinations.count == 1, let target = previous.destinations.first {
            step = HelpRequest.Place(target, index: target.start ?? 0, state: previous.stepReply == nil ? "reading" : "guiding")
        }
        let question = HelpRequest.Question(step: step, text: value, previousTopic: previous?.source?.id,
            previousPassages: previous?.passageIds ?? [], useModel: useModel, context: context)
        pending = value
        await run(HelpRequest(action: "ask", question: question), preparation: preparation, keepDraft: aboutGuide)
    }

    func install() async {
        guard let info, accepted, !info.status.installed, info.status.unavailable == nil else { return }
        await run(HelpRequest(action: "install", licenseSha256: info.model.licenseSha256))
    }

    func remove() async {
        guard confirmRemoval else { return }
        await run(HelpRequest(action: "remove"))
    }

    private func monitor(_ ticket: Int) async {
        while ticket == generation && busy != nil && !Task.isCancelled {
            if let status = try? await HelpRequest(action: "status").read(HelpStatus.self),
               ticket == generation && busy != nil && !Task.isCancelled {
                if stopping && status.work != nil { HelpRequest.cancel() }
                if !closed { info?.status = status }
            }
            try? await Task.sleep(for: .milliseconds(250))
        }
    }

    private func run(_ request: HelpRequest, preparation: String? = nil, keepDraft: Bool = false) async {
        guard !closed, busy == nil else { return }
        generation += 1
        let ticket = generation
        busy = request.action
        stopping = false
        problem = nil
        let progress = Task { await monitor(ticket) }
        do {
            if let question = request.question {
                var answer = try await request.read(HelpAnswer.self)
                if answer.stepReply?.waiting == true { answer.localHint = preparation }
                if !closed && !stopping {
                    if turns.count == 10 { turns.removeFirst() }
                    turns.append(HelpTurn(text: question.text, context: question.context, answer: answer))
                    if !keepDraft { text = "" }
                }
            } else {
                try await request.perform()
                manualOnly = false
            }
        } catch {
            if !closed && !stopping {
                problem = (error as? StudioError)?.message ?? "Studio could not complete this request. Try the manual."
            }
        }
        progress.cancel()
        if !closed && (request.question == nil || info == nil) { await load() }
        info?.status.work = nil
        accepted = false
        confirmRemoval = false
        pending = ""
        busy = nil
    }

    @discardableResult
    static func reveal(_ panel: String, in store: StudioStore) -> Bool {
        let left: SidebarTab
        switch panel {
        case "Toolbar", "Timeline": return true
        case "Source": left = .media
        case "Script": left = .transcript
        case "Effects": left = .effects
        case "Agent Review":
            store.showRightSidebar = true
            store.activeRightTab = .review
            return true
        case "Media":
            if store.sourceViewer.asset != nil { store.sourceViewer.close() }
            left = .media
        case "Tools": left = .tools
        case "History": left = .history
        case "Cuts": left = .cuts
        case "Captions": left = .captions
        case "Color", "Inspector":
            if panel == "Color" { store.workspaceMode = .color }
            store.showRightSidebar = true
            store.activeRightTab = .inspector
            return true
        case "Motion":
            store.showRightSidebar = true
            store.activeRightTab = .motion
            return true
        default: return false
        }
        store.showLeftSidebar = true
        store.activeSidebarTab = left
        return true
    }
}
