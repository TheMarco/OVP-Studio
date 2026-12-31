import AppKit
import COvpEngine

// No model, pairing, network or real user data. verify_ui_scale.sh supplies
// a disposable home and temporary directory before starting this process.
@main
struct VerifyAskStudio {
    @MainActor
    static func main() async throws {
        // The lesson tells people to drag toward the displayed color. Also
        // check that the dot follows their pointer and returning to it is stable.
        for (range, mean) in [(0.55, 0.0), (0.75, 1.0), (0.90, 1.0)] {
            let wheel = ColorWheel(range: range)
            let blue = wheel.channels(at: CGPoint(x: -0.25, y: -0.43), mean: mean)
            let green = wheel.channels(at: CGPoint(x: -0.25, y: 0.43), mean: mean)
            precondition(blue.b > max(blue.g, blue.r) && green.g > max(green.r, green.b))
            for point in [CGPoint.zero, CGPoint(x: 0.47, y: -0.38), CGPoint(x: -0.6, y: 0.8)] {
                let rgb = wheel.channels(at: point, mean: mean)
                let dot = wheel.position(r: rgb.r, g: rgb.g, b: rgb.b)
                precondition(hypot(dot.x - point.x, dot.y - point.y) < 1e-9)
            }
        }
        let chat = AskStudioModel()
        await chat.load()
        guard let info = chat.info, !info.status.installed, !chat.useModel,
              !info.licenseText.isEmpty, !chat.accepted else {
            throw StudioError(message: chat.problem ?? "Expected an opt-in help model")
        }
        precondition(info.lessons.first?.id == "quick-start")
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
        precondition(context.hasClips && context.hasMedia)
        await chat.ask("I have no idea what to do", context: context)
        guard let intro = chat.turns.last?.answer.destinations.first else {
            throw StudioError(message: "No beginner walkthrough")
        }
        var firstVideo = GuidedHelp(target: intro, chat: chat)
        precondition(firstVideo.step.control == "ruler" && firstVideo.dock(in: store) == .timeline)
        firstVideo.move(by: -1)
        precondition(firstVideo.step.control == "append" && firstVideo.dock(in: store) == .left)
        precondition(AskStudioModel.reveal(firstVideo.panel, in: store) && firstVideo.isShowing(in: store))
        firstVideo.move(by: 5)
        precondition(firstVideo.step.control == "export" && !store.showExportSheet)
        firstVideo.didOpenExport()
        precondition(firstVideo.step.control == "delivery-preset" && firstVideo.preparation(in: store) != nil)
        store.showExportSheet = true
        precondition(firstVideo.dock(in: store) == .export && firstVideo.preparation(in: store) == nil)
        store.showExportSheet = false
        firstVideo.move(by: -4)
        precondition(AskStudioModel(resuming: firstVideo).bookmark?.index == 3)
        precondition(store.project?.revision == revision && store.selectedClipId == "opening")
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
        precondition(saved.step.control == "grade-temp" && saved.target.steps.count == 9)
        saved.move(by: -1)
        precondition(saved.index == 0)
        saved.move(by: 1)
        precondition(saved.step.control == "grade-tint")
        saved.move(by: 1)
        precondition(saved.step.control == "grade-saturation")
        for control in ["grade-contrast", "grade-lift", "grade-gamma", "grade-gain", "grade-wheels", "grade-close"] {
            saved.move(by: 1)
            precondition(saved.step.control == control && saved.step.detail != nil)
        }
        saved.move(by: 1)
        precondition(saved.step.control == "grade-close" && store.project?.revision == revision)
        saved.move(by: -3)
        precondition(saved.step.control == "grade-gamma")
        let originalFrame = store.currentFrame
        guard let shot = store.selectedClip else { throw StudioError(message: "Missing test clip") }
        store.currentFrame = shot.start + shot.length
        precondition(saved.preparation(in: store) != nil)
        store.currentFrame = shot.start
        precondition(saved.preparation(in: store) == nil)
        store.currentFrame = originalFrame
        let resumed = AskStudioModel(resuming: saved)
        precondition(resumed.bookmark?.index == saved.index && resumed.bookmark?.target == saved.target)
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
