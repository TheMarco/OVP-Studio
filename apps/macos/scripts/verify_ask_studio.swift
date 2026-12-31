import AppKit
import COvpEngine

// No model, pairing, network or real user data. verify_ui_scale.sh supplies
// a disposable home and temporary directory before starting this process.
@main
struct VerifyAskStudio {
    @MainActor
    static func main() async throws {
        let chat = AskStudioModel()
        await chat.load()
        guard let info = chat.info, !info.status.installed, !chat.useModel,
              !info.licenseText.isEmpty, !chat.accepted else {
            throw StudioError(message: chat.problem ?? "Expected an opt-in help model")
        }
        chat.toggleSetup()
        chat.accepted = true
        chat.toggleSetup()
        precondition(!chat.accepted && !chat.setup)
        await chat.ask("How do I ripple trim a shot?", context: HelpContext())
        guard let first = chat.turns.last?.answer, first.mode == "guide",
              first.source?.id == "trim-tools", first.panel == nil else {
            throw StudioError(message: chat.problem ?? "Manual must work before opening a project")
        }
        await chat.ask("Where is that on Windows?", context: HelpContext())
        precondition(chat.turns.last?.answer.passageIds == first.passageIds)
        chat.clear()
        precondition(chat.turns.isEmpty)

        let files = FileManager.default
        let temp = files.temporaryDirectory.appendingPathComponent(UUID().uuidString + ".ovp")
        try files.copyItem(at: URL(fileURLWithPath: "OVP-Developer-Kit-v5/examples"), to: temp)
        defer { try? files.removeItem(at: temp) }
        guard let engine = ovp_engine_create() else { throw StudioError(message: "No engine") }
        let store = StudioStore(engine: engine)
        defer { store.shutdownEngine() }
        store.openProject(at: temp)
        guard let revision = store.project?.revision else { throw StudioError(message: "No project") }
        store.selectedClipId = "opening"
        let context = HelpContext(store)
        precondition(context.projectOpen && context.onOriginal && context.selection == "picture")
        await chat.ask("Undo the agent’s picture trim but keep the audio", context: context)
        guard let reply = chat.turns.last?.answer, reply.scopes.count == 6,
              let panel = reply.panel, panel == "History" else {
            throw StudioError(message: chat.problem ?? "Recovery must ask which edits to keep")
        }
        precondition(!AskStudioModel.reveal("Export", in: store))
        precondition(AskStudioModel.reveal(panel, in: store) && store.activeSidebarTab == .history)
        precondition(store.project?.revision == revision && store.selectedClipId == "opening")
        let grading = "how do I do color grading?"
        await chat.ask(grading, context: context)
        guard let target = chat.turns.last?.answer.destinations.first,
              target.control == "color", target.panel == "Color" else {
            throw StudioError(message: "Missing color guidance")
        }
        chat.text = "Next question"
        var saved = GuidedHelp(target: target, chat: chat)
        precondition(AskStudioModel.reveal(target.panel, in: store))
        precondition(store.workspaceMode == .color && store.activeRightTab == .inspector && store.showRightSidebar)
        precondition(store.project?.revision == revision && store.selectedClipId == "opening")
        precondition(saved.step.control == "grade-temp" && saved.target.steps.count == 4)
        saved.move(by: -1)
        precondition(saved.index == 0)
        saved.move(by: 1)
        precondition(saved.step.control == "grade-tint")
        saved.move(by: 1)
        precondition(saved.step.control == "grade-saturation")
        saved.move(by: 1)
        saved.move(by: 1)
        precondition(saved.step.control == "grade-contrast" && store.project?.revision == revision)
        let originalFrame = store.currentFrame
        guard let shot = store.selectedClip else { throw StudioError(message: "Missing test clip") }
        store.currentFrame = shot.start + shot.length
        precondition(saved.preparation(in: store) != nil)
        store.currentFrame = shot.start
        precondition(saved.preparation(in: store) == nil)
        store.currentFrame = originalFrame
        let resumed = AskStudioModel(resuming: saved)
        precondition(resumed.turns.last?.text == grading && resumed.text == "Next question")
        store.sourceViewer.asset = store.project?.assets.keys.first
        precondition(store.sourceViewer.asset != nil)
        await resumed.ask("How do I see a compact grid in the Media Pool?", context: context)
        guard let media = resumed.turns.last?.answer.destinations.first,
              media.control == "media", AskStudioModel.reveal(media.panel, in: store) else {
            throw StudioError(message: "Missing Media Pool guidance")
        }
        precondition(store.sourceViewer.asset == nil && store.activeSidebarTab == .media)
        precondition(AskStudioModel.reveal("Toolbar", in: store))
        precondition(store.activeSidebarTab == .media && store.project?.revision == revision)
        chat.text = "Private text"
        chat.close()
        await chat.ask("How do I split a clip?", context: context)
        precondition(chat.turns.isEmpty && chat.text.isEmpty && !chat.accepted)
        print("Mac offline help, follow-up, license opt-in, recovery, navigation and dismissal passed")
    }
}
