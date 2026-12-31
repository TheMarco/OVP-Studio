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
        store.inFrame = 10
        store.outFrame = 10
        precondition(store.markedFrameCount == 1)
        store.outFrame = 21
        precondition(store.markedFrameCount == 12)
        store.inFrame = nil
        store.outFrame = nil
        precondition(store.markedFrameCount == nil)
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
        firstVideo.didOpenSheet("export")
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
        await chat.ask("How do I save a section as MP4?", context: context)
        guard let section = chat.turns.last?.answer.destinations.first else {
            throw StudioError(message: "No range guide")
        }
        var range = GuidedHelp(target: section, chat: chat)
        range.move(by: 2)
        precondition(range.step.control == "export" && range.dock(in: store) == .timeline)
        precondition(range.spotlight(in: store) == "mark-in")
        store.inFrame = 12
        store.outFrame = 11
        precondition(range.spotlight(in: store) == "mark-out")
        store.outFrame = 12
        precondition(range.spotlight(in: store) == "export" && range.dock(in: store) == .toolbar)
        range.didOpenSheet("export")
        precondition(range.step.control == "delivery-range")
        store.inFrame = nil
        store.outFrame = nil
        precondition(info.glossary.contains { $0.term == "LUFS" })
        let words = AskStudioModel()
        await words.ask("What is gamma?", context: context)
        guard let meaning = words.turns.last?.answer.definition,
              let lesson = words.turns.last?.answer.destinations.first else {
            throw StudioError(message: "No direct definition and guide for Gamma")
        }
        let wordGuide = GuidedHelp(target: lesson, chat: words)
        precondition(meaning.term == "Gamma" && wordGuide.step.control == "grade-gamma")
        precondition(wordGuide.step.terms?.contains(meaning) == true && !meaning.example.isEmpty)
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
        await resumed.ask("Why this step?", context: context, aboutGuide: true)
        guard let gamma = resumed.turns.last?.answer, gamma.stepReply?.title.contains("Gamma") == true,
              gamma.excerpts.first == saved.step.detail, gamma.destinations.first?.start == 5 else {
            throw StudioError(message: resumed.problem ?? "Follow-up lost the active wheel")
        }
        precondition(resumed.text == "Next question")
        let setup = "Select a visible video clip first."
        await resumed.ask("What’s next?", context: context, aboutGuide: true, preparation: setup)
        precondition(resumed.turns.last?.answer.localHint == setup && resumed.turns.last?.answer.destinations.first?.start == 5)
        guard let waiting = resumed.turns.last?.answer else { throw StudioError(message: "No step reply") }
        precondition(waiting.applies(to: setup) && !waiting.applies(to: nil) && !waiting.applies(to: "Pick a clip"))
        precondition(waiting.guideButton(current: false) == "Show me this step")
        let lost = AskStudioModel(resuming: saved)
        await lost.ask("Can this brew espresso?", context: context)
        precondition(lost.turns.last?.answer.mode == "unknown")
        await lost.ask("What’s next?", context: context)
        precondition(lost.turns.last?.answer.destinations.first?.start == 6)
        lost.close()
        await resumed.ask("what should I do next?", context: context)
        precondition(resumed.turns.last?.answer.destinations.first?.start == 6 && resumed.text.isEmpty)
        precondition(resumed.bookmark?.index == 5 && store.project?.revision == revision)
        await resumed.ask("Where is it?", context: context)
        precondition(resumed.turns.last?.answer.stepReply?.title.contains("Gain") == true)
        await resumed.ask("Where is it?", context: context, aboutGuide: true)
        precondition(resumed.turns.last?.answer.stepReply?.title.contains("Gamma") == true)
        let separate = AskStudioModel(resuming: saved)
        await separate.ask("How do I export an MP4?", context: context)
        await separate.ask("What’s next?", context: context)
        precondition(separate.turns.last?.answer.destinations.first?.lesson == "mp4")
        separate.clear()
        precondition(separate.bookmark == nil && separate.turns.isEmpty)
        separate.close()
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
        // On the disposable example, jump to the deletion step before
        // either cut, then make real splits and undo the second one.
        await resumed.ask("How do I cut out the middle of a clip?", context: HelpContext(store))
        guard let cutting = resumed.turns.last?.answer.destinations.first,
              let remove = cutting.steps.firstIndex(where: { $0.control == "edit-mode-toggle" }) else {
            throw StudioError(message: "Missing cut guide")
        }
        let middle = GuidedHelp(target: cutting, chat: resumed, startingAt: remove)
        store.selectedClipId = "opening"
        precondition(middle.spotlight(in: store) == "timeline")
        store.splitClip(clipId: "opening", atFrame: 20)
        guard let segment = store.sequence?.clips.first(where: { $0.value.start == 20 })?.key else {
            throw StudioError(message: store.errorMessage ?? "First split missing")
        }
        store.selectedClipId = segment
        precondition(middle.preparation(in: store) != nil)
        store.splitClip(clipId: segment, atFrame: 48)
        store.selectedClipId = segment
        precondition(middle.preparation(in: store) == nil)
        store.otherSelectedClips.insert("opening")
        precondition(middle.spotlight(in: store) == "timeline")
        store.selectedClipId = "opening"
        precondition(middle.spotlight(in: store) == "timeline")
        store.selectedClipId = segment
        precondition(middle.spotlight(in: store) == "edit-mode-toggle")
        // Compare matching and unsplit linked sound without changing the edit.
        guard var pairProject = store.project, var pair = store.sequence,
              var linked = pair.clips[segment] else { throw StudioError(message: "Missing middle") }
        let soundID = "test_sound"
        let audioLane = "test_audio"
        var lane = pair.tracks[linked.trackId]!
        lane.kind = "audio"
        pair.tracks[audioLane] = lane
        pair.clips[segment]?.linkGroup = "pair"
        linked.linkGroup = "pair"
        linked.trackId = audioLane
        linked.start = frameSample(20, fps: pair.fps)
        linked.length = frameSample(48, fps: pair.fps) - linked.start
        pair.clips[soundID] = linked
        pairProject.sequences[pairProject.mainSequenceId] = pair
        let originalSplit = store.project
        store.project = pairProject
        precondition(middle.preparation(in: store) == nil)
        pair.clips[soundID]?.length = frameSample(144, fps: pair.fps)
        pairProject.sequences[pairProject.mainSequenceId] = pair
        store.project = pairProject
        precondition(middle.spotlight(in: store) == "timeline")
        store.project = originalSplit
        store.undoLast()
        precondition(middle.preparation(in: store) != nil)
        // The guide must point to the same prerequisite it asks for. A title
        // on its own gives us a timeline without a recording in the Media Pool.
        let blank = files.temporaryDirectory.appendingPathComponent(UUID().uuidString + ".ovp")
        defer { try? files.removeItem(at: blank) }
        store.createProject(at: blank)
        await resumed.ask("How do I copy and paste clips?", context: HelpContext(store))
        guard let copy = resumed.turns.last?.answer.destinations.first,
              let i = copy.steps.firstIndex(where: { $0.control == "copy-effects" }) else {
            throw StudioError(message: "No copy guide")
        }
        let effects = GuidedHelp(target: copy, chat: resumed, startingAt: i)
        precondition(effects.spotlight(in: store) == "import")
        store.addTitleClip(text: "Title")
        precondition(store.sequence?.clips.count == 1 && store.project?.assets.isEmpty == true)
        store.selectedClipId = nil
        precondition(effects.spotlight(in: store) == "timeline")
        store.selectedClipId = store.sequence?.clips.keys.first
        precondition(effects.spotlight(in: store) == "copy-clip")
        await resumed.ask("How do I mark a source range?", context: HelpContext(store))
        guard let ranges = resumed.turns.last?.answer.destinations.first,
              let start = ranges.steps.firstIndex(where: { $0.control == "open-source" }) else {
            throw StudioError(message: "No recording guide")
        }
        let source = GuidedHelp(target: ranges, chat: resumed, startingAt: start)
        precondition(source.preparation(in: store)?.contains("Import") == true && source.spotlight(in: store) == "import")
        await resumed.ask("How do I render a background preview?", context: HelpContext(store))
        guard let preview = resumed.turns.last?.answer.destinations.first,
              let render = preview.steps.firstIndex(where: { $0.control == "preview-render" }) else {
            throw StudioError(message: "Missing preview guide")
        }
        let last = GuidedHelp(target: preview, chat: resumed, startingAt: render)
        store.inFrame = nil
        store.outFrame = nil
        precondition(last.spotlight(in: store) == "mark-in")
        store.inFrame = 2
        store.outFrame = 1
        precondition(last.spotlight(in: store) == "mark-out")
        store.outFrame = 2
        precondition(last.spotlight(in: store) == "preview-render")
        // Simulate an automated mix in the view model, without changing the project on disk.
        guard var demo = store.project, var sequence = store.sequence,
              var audio = store.selectedClip, let audioTrack = sequence.tracks.first(where: { $0.value.kind == "audio" })?.key else {
            throw StudioError(message: "Missing guide fixture")
        }
        audio.trackId = audioTrack
        audio.length = 48_000
        await resumed.ask("I don’t hear anything", context: HelpContext(store))
        guard let silent = resumed.turns.last?.answer.destinations.first,
              silent.control == "check-sound", let checks = silent.steps.first?.checks,
              checks.count == 5 else { throw StudioError(message: "Missing playback checks") }
        let listen = GuidedHelp(target: silent, chat: resumed)
        var probe = sequence
        probe.clips = [:]
        precondition(listen.playbackCheck(in: probe, frame: 0) == checks["empty"])
        var tick = audio
        tick.start = frameSample(1, fps: probe.fps) - 1
        tick.length = 1
        tick.enabled = true
        probe.clips = ["tick": tick]
        probe.tracks[audioTrack]?.enabled = true
        precondition(listen.playbackCheck(in: probe, frame: 0) == checks["ready"])
        precondition(listen.playbackCheck(in: probe, frame: 1) == checks["gap"])
        probe.tracks[audioTrack]?.enabled = false
        precondition(listen.playbackCheck(in: probe, frame: 0) == checks["muted"])
        probe.tracks[audioTrack]?.enabled = true
        probe.clips["tick"]?.enabled = false
        precondition(listen.playbackCheck(in: probe, frame: 0) == checks["disabled"])
        probe.clips["second"] = tick
        precondition(listen.playbackCheck(in: probe, frame: 0) == checks["ready"])
        await resumed.ask("Why can't I see my video?", context: HelpContext(store))
        guard let blank = resumed.turns.last?.answer.destinations.first,
              blank.control == "check-picture", let pictureChecks = blank.steps.first?.checks,
              let videoTrack = probe.tracks.first(where: { $0.value.kind == "video" })?.key else {
            throw StudioError(message: "Missing video guide fixture")
        }
        let watch = GuidedHelp(target: blank, chat: resumed)
        var layer = tick
        layer.start = 0
        layer.trackId = videoTrack
        layer.effects = ["a": EffectModel(type: "motion.adjustment", version: "1.0.0", enabled: true, params: [:])]
        probe.tracks[videoTrack]?.enabled = true
        probe.clips = ["layer": layer]
        precondition(watch.playbackCheck(in: probe, frame: 0) == pictureChecks["empty"])
        var film = layer
        film.effects = [:]
        film.enabled = false
        probe.clips["film"] = film
        precondition(watch.playbackCheck(in: probe, frame: 0) == pictureChecks["disabled"])
        probe.clips["film"]?.enabled = true
        precondition(watch.playbackCheck(in: probe, frame: 0) == pictureChecks["ready"])
        let gain = EffectModel(type: "audio.gain", version: "1.0.0", enabled: true, params: ["db": .int(0)])
        var curve = gain
        curve.params["db"] = .object(["keys": .array([.object(["at": .int(0), "value": .int(-4)])])])
        audio.effects = ["ovp_level": gain, "duck_voice": gain, "curve": curve]
        audio.effectOrder = ["ovp_level", "duck_voice", "curve"]
        sequence.clips = ["music": audio]
        demo.sequences[demo.mainSequenceId] = sequence
        store.project = demo
        store.selectedClipId = "music"
        await resumed.ask("How do I adjust clip volume?", context: HelpContext(store))
        guard let volume = resumed.turns.last?.answer.destinations.first,
              let at = volume.steps.firstIndex(where: { $0.control == "fx:audio.gain:db" }) else {
            throw StudioError(message: "Missing gain guide")
        }
        let gainGuide = GuidedHelp(target: volume, chat: resumed, startingAt: at)
        precondition(gainGuide.spotlight(in: store) == "effects" && gainGuide.preparation(in: store) != nil)
        await resumed.ask("How do I duck background music?", context: HelpContext(store))
        guard let dip = resumed.turns.last?.answer.destinations.first else { throw StudioError(message: "Missing music guide") }
        let duck = GuidedHelp(target: dip, chat: resumed)
        precondition(duck.spotlight(in: store) == "timeline" && duck.preparation(in: store) != nil)
        audio.effects["plain"] = gain
        audio.effectOrder.append("plain")
        sequence.clips["music"] = audio
        sequence.clips["speech"] = audio
        demo.sequences[demo.mainSequenceId] = sequence
        store.project = demo
        precondition(gainGuide.spotlight(in: store) == "parameter:plain:db")
        precondition(duck.spotlight(in: store) == "reference" && duck.preparation(in: store) == nil)
        chat.text = "Private text"
        chat.close()
        await chat.ask("How do I split a clip?", context: context)
        precondition(chat.turns.isEmpty && chat.text.isEmpty && !chat.accepted)
        print("Mac offline help, follow-up, license opt-in, recovery, navigation and dismissal passed")
    }
}
