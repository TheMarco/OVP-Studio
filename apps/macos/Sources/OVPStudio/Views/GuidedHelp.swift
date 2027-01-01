import SwiftUI

struct HelpWord: Decodable, Equatable, Sendable {
    let term, meaning, example: String
}

struct HelpStep: Decodable, Equatable {
    var terms: [HelpWord]?
    let control, label, instruction: String
    var panel, detail, need, recovery: String?
    var checks: [String: String]?

    var sheetOpener: String? {
        if control.hasPrefix("format-") { return "settings" }
        if control.hasPrefix("delivery-") { return "export" }
        if control.hasPrefix("pair-") { return "connect" }
        if control.hasPrefix("shader-") { return "shaders" }
        return nil
    }
}

struct HelpDestination: Decodable, Equatable, Identifiable {
    let control, panel, label, instruction: String
    let steps: [HelpStep]
    var start: Int?
    var lesson: String?
    var offset: Int?
    var id: String { control }
}

// Hold only the chat state needed to ask about a step. Closing a chat, finishing
// a walkthrough, changing project or switching cuts discards it.
struct GuidedHelp {
    let target: HelpDestination
    let turns: [HelpTurn]
    let draft: String
    let inviteDismissed: Bool

    private(set) var index = 0

    var step: HelpStep {
        guard target.steps.indices.contains(index) else {
            return HelpStep(control: target.control, label: target.label, instruction: target.instruction)
        }
        return target.steps[index]
    }

    var panel: String { step.panel ?? target.panel }

    mutating func move(by offset: Int) {
        guard target.steps.indices.contains(index + offset) else { return }
        index += offset
    }

    enum Dock { case toolbar, left, right, timeline, color, export, shader, pairing, settings }

    @MainActor func dock(in store: StudioStore) -> Dock {
        if step.sheetOpener == "settings" && store.showSettingsSheet { return .settings }
        if step.sheetOpener == "export" && store.showExportSheet { return .export }
        if step.sheetOpener == "connect" && store.showPairingSheet { return .pairing }
        if step.sheetOpener == "shaders" && store.showShaderSheet { return .shader }
        if step.control == "export", let requirement = setup(in: store),
           ["mark-in", "mark-out"].contains(requirement.control) { return .timeline }
        switch panel {
        case "Timeline": return .timeline
        case "Color": return .color
        case "Inspector", "Motion", "Agent Review": return store.showRightSidebar ? .right : .toolbar
        case "Media", "Source", "Captions", "Script", "Tools", "Effects", "History", "Cuts":
            return store.showLeftSidebar ? .left : .toolbar
        default: return .toolbar
        }
    }

    @MainActor func isShowing(in store: StudioStore) -> Bool {
        switch panel {
        case "Toolbar", "Timeline": return true
        case "Color": return store.workspaceMode == .color
        case "Inspector", "Motion", "Agent Review":
            return store.showRightSidebar && store.activeRightTab.rawValue == panel
        case "Media": return store.showLeftSidebar && store.activeSidebarTab == .media && store.sourceViewer.asset == nil
        case "Source": return store.showLeftSidebar && store.activeSidebarTab == .media
        default:
            let tab = panel == "Captions" ? "CC" : panel
            return store.showLeftSidebar && store.activeSidebarTab.rawValue == tab
        }
    }

    // Pick a specific Inspector row. Never send an editor to the generated
    // curves for leveling or ducking. Only lessons about keys use keyed rows.
    private var parameter: (type: String, name: String, keys: Bool)? {
        let fields = step.control.split(separator: ":")
        guard fields.count == 3, fields[0] == "fx" || fields[0] == "key" else { return nil }
        return (String(fields[1]), String(fields[2]), fields[0] == "key")
    }

    @MainActor private func parameterRow(in store: StudioStore) -> String? {
        guard let parameter, let clip = store.selectedClip else { return nil }
        for id in clip.effectOrder.reversed() where id != "ovp_level" && !id.hasPrefix("duck_") {
            guard let fx = clip.effects[id], fx.enabled, fx.type == parameter.type else { continue }
            if !parameter.keys && !extractKeyframes(from: fx.params[parameter.name]).isEmpty { continue }
            return "parameter:\(id):\(parameter.name)"
        }
        return nil
    }

    // Resolve the named Motion parameter to a single row in the selected
    // layer. A disabled effect must be enabled before its controls can work.
    private var motionParameter: (kind: String, key: String)? {
        let parts = step.control.split(separator: ":")
        guard parts.count == 3, parts[0] == "motion" else { return nil }
        return (String(parts[1]), String(parts[2]))
    }

    private func matchingMotionID(_ clip: ClipModel, _ kind: String) -> String? {
        let ids = clip.effectOrder.filter {
            clip.effects[$0]?.type == kind && (target.control != "hide-badge" || clip.effects[$0]?.params["kind"]?.stringValue == "badge")
        }
        return ids.last { clip.effects[$0]?.enabled == true } ?? ids.last
    }

    @MainActor func spotlight(in store: StudioStore) -> String {
        if let setup = setup(in: store) { return setup.control }
        if step.control == "open-source", let asset = store.sourceViewer.asset, store.project?.assets[asset] != nil {
            return "source"
        }
        if step.control == "animation-destination" { return "animation-keys" }
        if let motionParameter, let clip = store.selectedClip,
           let id = matchingMotionID(clip, motionParameter.kind) {
            return "motion-row:" + id + ":" + motionParameter.key
        }
        return parameterRow(in: store) ?? step.control
    }

    mutating func didOpenSheet(_ opener: String) {
        guard step.control == opener, target.steps.indices.contains(index + 1),
              target.steps[index + 1].sheetOpener == opener else { return }
        move(by: 1)
    }

    // A paused playhead covers one video frame or its corresponding
    // half-open interval of audio samples. At least one enabled clip on
    // an active track is enough to rule out a completely muted section.
    func playbackCheck(in sequence: SequenceModel, frame: Int64) -> String? {
        guard let checks = step.checks else { return nil }
        let sound = target.control == "check-sound"
        let start = sound ? frameSample(frame, fps: sequence.fps) : frame
        let end = sound ? frameSample(frame + 1, fps: sequence.fps) : frame + 1
        var any = false, overlaps = false, active = false
        for clip in sequence.clips.values {
            guard let track = sequence.tracks[clip.trackId],
                  track.kind == (sound ? "audio" : "video") else { continue }
            if !sound && clip.effects.values.contains(where: { $0.enabled && $0.type == "motion.adjustment" }) { continue }
            any = true
            guard clip.start < end && start - clip.start < clip.length else { continue }
            overlaps = true
            if track.enabled {
                if clip.enabled { return checks["ready"] }
                active = true
            }
        }
        return checks[!any ? "empty" : !overlaps ? "gap" : !active ? "muted" : "disabled"]
    }

    var checksMiddlePiece: Bool {
        target.lesson == "cut-middle" && step.control == "edit-mode-toggle"
    }

    // A user can jump directly to any step. Before showing the Delete
    // instruction, verify the selected picture has both matching pieces.
    // Recheck on Undo, selection changes and edits from another editor.
    @MainActor private func middlePieceReady(in store: StudioStore) -> Bool {
        guard let seq = store.sequence, let clip = store.selectedClip,
              store.allSelectedClipIds().count == 1,
              let asset = clip.source.assetId, let stream = clip.source.streamId,
              store.project?.assets[asset]?.streams[stream]?.kind == "video",
              seq.tracks[clip.trackId]?.locked == false else { return false }
        if store.linkSelectionEnabled, let group = clip.linkGroup {
            // The sound may not have been split with the picture. Allow
            // sub-frame rounding at each end, never another whole frame.
            let tolerance = frameSample(1, fps: seq.fps)
            let start = frameSample(clip.start, fps: seq.fps)
            let end = frameSample(clip.start + clip.length, fps: seq.fps)
            for (id, member) in seq.clips where id != store.selectedClipId && member.linkGroup == group {
                guard seq.tracks[member.trackId]?.kind == "audio",
                      seq.tracks[member.trackId]?.locked == false,
                      abs(member.start - start) < tolerance,
                      abs(member.start + member.length - end) < tolerance else { return false }
            }
        }
        func sameTake(_ other: ClipModel) -> Bool {
            other.trackId == clip.trackId && other.source == clip.source && other.speed == clip.speed
                && !other.effects.values.contains { $0.enabled && $0.type == "core.timewarp" }
        }
        func joins(_ left: ClipModel, _ right: ClipModel) -> Bool {
            guard left.start + left.length == right.start else { return false }
            let end = left.sourceIn.seconds + Double(left.length) * left.speed.seconds / seq.fps.seconds
            return abs(end - right.sourceIn.seconds) < 1e-7
        }
        return sameTake(clip) && seq.clips.values.contains { sameTake($0) && joins($0, clip) }
            && seq.clips.values.contains { sameTake($0) && joins(clip, $0) }
    }

    @MainActor func preparation(in store: StudioStore?) -> String? {
        guard let store else { return nil }
        return setup(in: store)?.message
    }

    // Keep the instruction and its actual prerequisite together. A guide can
    // visit several different panels as selection and playback change.
    @MainActor private func setup(in store: StudioStore) -> (control: String, message: String)? {
        if checksMiddlePiece && !middlePieceReady(in: store) {
            return ("timeline", "Select only the middle of three pieces. Check both splits, including linked sound, before you remove anything. Already removed it? Choose Next.")
        }
        if step.control == "cut-alternates" && store.inspect?.branches.contains(where: { $0 != "main" }) != true {
            return ("cut-create", "There’s only one cut here. Compare is available after you make an alternate. If you create one, reopen this guide there.")
        }
        if target.control == "suite" && store.activeBranch != "main" {
            return ("current-cut", "Suite handoffs start from Original Cut. Switching cuts ends this guide. Reopen it on Original to continue.")
        }
        if target.control == "collect" && store.activeBranch != "main" {
            return ("current-cut", "Collect starts from Original Cut. Switching cuts ends this guide. Reopen the guide on Original to continue.")
        }
        if step.sheetOpener == "settings" && !store.showSettingsSheet {
            return ("settings", "Click Project Settings beside the project tabs to follow this step.")
        }
        if step.sheetOpener == "shaders" && !store.showShaderSheet {
            return ("shaders", "Click Shader Studio in Motion to continue with this step.")
        }
        if step.sheetOpener == "export" && !store.showExportSheet {
            return ("export", "Click Export at the top right to continue with this step.")
        }
        if step.sheetOpener == "connect" && !store.showPairingSheet {
            return ("connect", "Click Connect Agent to see the setup and access list. Only approve a request you started.")
        }
        if step.control == "agent-live" && store.participants.isEmpty {
            return ("connect", "No live task is showing. Ask your agent to announce its task. To stop all access to this project, open Connect Agent and use Revoke.")
        }
        if step.control == "history-options" && !store.history.contains(where: { ($0.branchId ?? "main") == store.activeBranch }) {
            return ("history", "No saved edits on this cut yet. Inherited revisions belong to a different cut.")
        }
        if panel == "Agent Review" && store.activeBranch != "main" {
            return ("review", "Proposals are reviewed on Original Cut. Switching cuts ends this guide. Return to Original and reopen it there.")
        }
        if step.control == "script-find" && store.transcriptWords.isEmpty {
            if store.isTranscribing { return ("script-record", "Wait for the words to appear. Studio is still listening to the timeline.") }
            return ("script-file", "First use Transcribe on a timeline with speech, or load a timed transcript with .SRT/.VTT.")
        }
        if step.control == "template-file" && store.sequence?.clips.isEmpty != false {
            return ("template-text", "Create a title first. Type a few words in Title, add the title at the red line and click its new strip.")
        }
        if step.control.hasPrefix("animation-"), let clip = store.selectedClip {
            if step.control == "animation-paste" || step.control == "animation-destination" {
                if store.sourceViewer.keyCopy.isEmpty {
                    return ("animation-keys", "Select the source clip and click Copy under its First and Last key menus before pasting.")
                }
                if !clip.effects.values.contains(where: { effect in effect.params.contains(where: { key, v in
                    key != "ovpMix" && (v.doubleValue != nil || !extractKeyframes(from: v).isEmpty)
                }) }) {
                    return ("animation-keys", "Choose a clip with the receiving effect. Add that effect in Motion or Inspector if it’s missing.")
                }
                if step.control == "animation-paste", let seq = store.sequence {
                    let at = seq.tracks[clip.trackId]?.kind == "audio" ? frameSample(store.currentFrame, fps: seq.fps) : store.currentFrame
                    if at < clip.start || at - clip.start >= clip.length {
                        return ("ruler", "Click the ruler inside the receiving clip. The first copied key will go at the red line.")
                    }
                }
            } else {
                let count = clip.effects.values.flatMap { $0.params.values }.map { extractKeyframes(from: $0).count }.max() ?? 0
                let ease = target.control == "ease"
                if count < (ease ? 2 : 1) {
                    return ("animation-keys", ease
                        ? "Select a clip with two keys on one control. To make a first pair, ask “How do I add a keyframe?”"
                        : "Select a clip with a saved key. To make one, ask “How do I add a keyframe?”")
                }
            }
        }
        if panel == "Motion" {
            if (["motion-karaoke", "motion-edit", "motion-font-apply"].contains(step.control)
                || motionParameter?.kind == "motion.type") && store.selectedClip?.source.kind != "text" {
                return ("motion-title", "Click an existing title on the timeline. To make one, type a few words in Title or lyric and click Add title.")
            }
            if motionParameter?.kind == "motion.graphic",
               store.selectedClip?.source.kind != "generator" || store.selectedClip.flatMap({ matchingMotionID($0, "motion.graphic") }) == nil {
                return ("motion-graphic", "Click the graphic layer on the timeline. To create a shape, choose badge and click Add beside Shape.")
            }
            if target.control == "adjustment" && motionParameter?.kind == "motion.finish"
                && store.selectedClip?.effects.values.contains(where: { $0.type == "motion.adjustment" }) != true {
                return ("motion-adjustment", "Click the adjustment layer on the timeline, or click Adjustment to add one at the red line.")
            }
        }
        let color = panel == "Color" && !["grade-scopes", "grade-close"].contains(step.control)
        if let need = step.need ?? (color ? "timeline" : nil) {
            let hasClips = store.sequence?.clips.isEmpty == false
            if (need == "media" || !hasClips) && store.project?.assets.isEmpty != false {
                return ("import", "Click Import at the top right. Choose a recording, then look for its name in Media.")
            }
            if need != "media" && !hasClips {
                return ("media", "Open Media on the left. Click + on a recording to put it on the timeline. Then return to this step.")
            }
            if ["clip", "picture", "audio"].contains(need) {
                let track = store.selectedClip.flatMap { store.sequence?.tracks[$0.trackId] }
                if need == "audio" && track?.kind != "audio" {
                    return ("timeline", "Click the sound strip on an audio track like A1. Look for the little peaks below the pictures.")
                }
                if need == "picture" && (track == nil || track?.kind == "audio") {
                    return ("timeline", "Click a picture strip on a video track like V1. Click its middle, away from the edges.")
                }
                guard let track else { return ("timeline", "Click a clip on the timeline to select it.") }
                if track.locked { return ("timeline", "That track is locked. Choose a clip on an unlocked track to edit it.") }
            }
        }
        if step.control == "preview-render" || (step.control == "export" && target.steps.contains { $0.control == "delivery-range" }) {
            guard let start = store.inFrame else {
                return ("mark-in", "Click the ruler where the section starts, then click In by the playback controls.")
            }
            guard let end = store.outFrame, end >= start else {
                return ("mark-out", "Click the ruler at or after In, then click Out by the playback controls. This frame will be included.")
            }
        }
        if let clip = store.selectedClip, step.need == "picture" {
            let stream = clip.source.assetId.flatMap { store.project?.assets[$0] }.flatMap { asset in
                clip.source.streamId.flatMap { asset.streams[$0] }
            }
            if step.control == "template-file", stream?.kind != "still", !["generator", "text"].contains(clip.source.kind) {
                return ("timeline", "Select a title, generated graphic or still image. A video recording cannot be saved as a layer preset.")
            }
            if ["scenes", "scenes-find", "stabilize", "stabilize-apply", "retime", "fx:core.timewarp:rate"].contains(step.control),
               stream?.kind != "video" {
                return ("timeline", "Click a video recording on the timeline. This step needs moving footage. A title or still image has no recorded motion.")
            }
            if step.control == "transitions" || step.control.hasPrefix("transition-") {
                if store.sequence?.clips.values.contains(where: { $0.trackId == clip.trackId && $0.start == clip.start + clip.length }) != true {
                    return ("timeline", "Choose two shots touching on the same picture track. Click the first one. If there’s a gap, move the second one against it first.")
                }
            }
            if let motionParameter {
                let kind = motionParameter.kind
                if kind == "motion.blend" && clip.effects.values.contains(where: { $0.type == "motion.adjustment" }) {
                    return ("timeline", "Click the picture you want to fade. An adjustment layer changes the layers below and has its own mix control.")
                }
                guard let id = matchingMotionID(clip, kind) else {
                    if kind == "motion.chroma" {
                        return ("timeline", "Select the shot with the green screen effect, or go back to Key out to add it.")
                    }
                    let title = ["motion.blend": "Layer blend", "motion.type": "Animated title", "motion.finish": "Light and film", "motion.graphic": "Motion graphics"][kind] ?? kind
                    return ("motion-effects", "In Effect, choose " + title + " and click Add. This puts the effect on the selected clip.")
                }
                if clip.effects[id]?.enabled != true {
                    return ("motion-toggle:" + id, "This effect is switched off. Click Enable to use it, or select a different clip.")
                }
            }
            if parameter != nil || motionParameter != nil || ["monitor-mode", "compare-current", "shaders"].contains(step.control) {
                if !clip.enabled || store.sequence?.tracks[clip.trackId]?.enabled != true {
                    return ("timeline", "Choose a visible clip on a visible picture track to see the result.")
                }
                if store.currentFrame < clip.start || store.currentFrame - clip.start >= clip.length {
                    return ("ruler", "Click the time ruler above your selected clip so the red line crosses it and you can see your changes.")
                }
            }
        }
        if let parameter {
            if !store.otherSelectedClips.isEmpty {
                return ("timeline", "Click just one clip on the timeline so you only change that clip.")
            }
            if parameterRow(in: store) == nil {
                return ("effects", "In Inspector, click + Add FX and choose \(parameter.type). Leave any automatic curves in place. Adding an effect changes this clip.")
            }
        }
        if step.need == "audio", let sequence = store.sequence, let id = store.selectedClipId,
           let clip = sequence.clips[id] {
            if step.control.hasPrefix("level") || step.control.hasPrefix("remix") {
                if clip.source.kind != "asset" || clip.length > 600 * 48_000 {
                    return ("timeline", "Choose a recorded sound clip up to ten minutes long. For a long recording, work on a shorter section.")
                }
            }
            if step.control.hasPrefix("remix") && step.control != "remix-apply" {
                if !clip.enabled || sequence.tracks[clip.trackId]?.enabled != true {
                    return ("timeline", "Choose music you can hear. Check Enabled on the clip and the audio track’s On switch.")
                }
                if clip.linkGroup != nil || clip.speed.n != clip.speed.d || !clip.effects.isEmpty || clip.fades != nil
                    || sequence.transitions.values.contains(where: { $0.left == id || $0.right == id }) {
                    return ("timeline", "Add the original song by itself on a free audio track. Fit it before linking, changing speed or adding effects and fades.")
                }
            }
            if target.control == "reference" {
                let ducking = target.steps.contains { $0.control == "duck-apply" }
                let compatible = sequence.clips.contains { other, candidate in
                    guard other != id, sequence.tracks[candidate.trackId]?.kind == "audio" else { return false }
                    return !ducking || (clip.start < candidate.start + candidate.length && candidate.start < clip.start + clip.length)
                }
                if !compatible {
                    return ("timeline", ducking
                        ? "Put speech and music on separate audio tracks so they play at the same time. Then select the music strip."
                        : "Put both recordings on the timeline, one on each audio track. Select the one you want to move.")
                }
            }
        }
        if panel == "Source" && step.control != "open-source" {
            guard let asset = store.sourceViewer.asset, let take = store.project?.assets[asset] else {
                return ("open-source", "Click the play rectangle on a recording, or Source in Details, to open its own viewer.")
            }
            if step.control == "source-similar" && !take.streams.values.contains(where: { $0.kind != "audio" }) {
                return ("source", "This recording has no picture. Go back to Media and open a video in Source.")
            }
        }
        if step.control == "group-options" && store.selectedClip?.source.sequenceId == nil {
            return ("timeline", "Select a grouped picture on the timeline to see its contents. If you need to make one first, return to the previous step.")
        }
        if step.control == "copy-effects" && store.sourceViewer.copied.isEmpty {
            return ("copy-clip", "Select one graded clip. Click Copy in Tools before choosing the recipients.")
        }
        if ["reverse", "freeze", "playback-speed"].contains(step.control),
           let kind = store.selectedClip?.source.kind, !["asset", "sequence"].contains(kind) {
            return ("timeline", "Choose a video recording or a picture group. A title has no moving footage to reverse or freeze.")
        }
        guard color else { return nil }
        guard let shot = store.activeVideoClipAtPlayhead,
              let track = store.sequence?.tracks[shot.clip.trackId] else {
            return ("timeline", "Click a video clip, then click the time ruler above it so the red line crosses the clip.")
        }
        guard track.enabled && shot.clip.enabled else {
            return ("timeline", "The picture is hidden. Choose a visible video clip to see your adjustments.")
        }
        guard !track.locked else { return ("timeline", "This track is locked. Select a video clip on an unlocked track.") }
        guard store.currentFrame >= shot.clip.start, store.currentFrame - shot.clip.start < shot.clip.length else {
            return ("ruler", "Click the time ruler above your selected clip so the red line crosses it and you can see your changes.")
        }
        return nil
    }

    @MainActor init(target: HelpDestination, chat: AskStudioModel, startingAt stepIndex: Int? = nil) {
        let start = stepIndex ?? target.start ?? 0
        if target.steps.indices.contains(start) { index = start }
        self.target = target
        turns = chat.turns
        draft = chat.text
        inviteDismissed = chat.inviteDismissed
    }
}

struct HelpGuideBar: View {
    let guide: GuidedHelp
    var preparation: String?
    var observation: String?
    let move: (Int) -> Void
    let back, done: () -> Void

    var compact = false
    var inSheet = false
    var showPanel: (() -> Void)?
    @State private var readingDetail = false
    @State private var readingRecovery = false
    @State private var readingWord: HelpWord?

    private func returnToStep() {
        readingDetail = false
        readingRecovery = false
        readingWord = nil
    }

    func card(inSheet: Bool = false, prerequisite: String? = nil) -> Self {
        var copy = self
        if let prerequisite { copy.preparation = prerequisite }
        copy.compact = true
        copy.inSheet = inSheet
        return copy
    }

    private var available: [Int] {
        guide.target.steps.indices.filter { !inSheet || guide.target.steps[$0].sheetOpener == guide.step.sheetOpener }
    }

    private var word: HelpWord? {
        guard preparation == nil, let readingWord, guide.step.terms?.contains(readingWord) == true else { return nil }
        return readingWord
    }

    private var recovery: String? { readingRecovery && preparation == nil ? guide.step.recovery : nil }
    private var expanded: Bool { recovery != nil || word != nil || (readingDetail && preparation == nil && guide.step.detail != nil) }

    private var navigation: some View {
        HStack(spacing: 6) {
            Button { move(-1) } label: {
                if compact { Image(systemName: "chevron.left") } else { Text("Previous") }
            }
            .accessibilityLabel("Previous step")
            .disabled(!available.contains(guide.index - 1))
            Menu {
                ForEach(available, id: \.self) { index in
                    Button {
                        move(index - guide.index)
                    } label: {
                        if index == guide.index {
                            Label(guide.target.steps[index].label, systemImage: "checkmark")
                        } else {
                            Text(guide.target.steps[index].label)
                        }
                    }
                }
            } label: {
                Text("\(guide.index + 1) of \(guide.target.steps.count)").monospacedDigit()
            }
            .fixedSize()
            .help("Jump to a step. This only moves the guide.")
            Button("Next") { move(1) }
                .disabled(!available.contains(guide.index + 1) || (preparation != nil && !guide.checksMiddlePiece))
        }
        .fixedSize()
    }

    @ViewBuilder private var detailButton: some View {
        if let showPanel {
            Button("Show panel", action: showPanel).fixedSize()
        } else if expanded {
            Button("Show step", action: returnToStep).fixedSize()
        } else if preparation == nil {
            if let terms = guide.step.terms, let first = terms.first {
                if terms.count == 1 && first.term.count <= 10 {
                    Button(first.term + "?") { readingWord = first }
                        .fixedSize().help("Explain " + first.term + " with an example")
                } else {
                    Menu("Words") {
                        ForEach(terms, id: \.term) { term in
                            Button(term.term) { readingWord = term }
                        }
                    }
                    .fixedSize().help("Explain a word in this step with an example")
                }
            }
            if guide.step.recovery != nil {
                Button("Stuck?") { readingRecovery = true }
                    .fixedSize().help("Check what might have gone wrong with this step")
            }
            if guide.step.detail != nil {
                Button("Why?") { readingDetail = true }
                    .fixedSize().help("Explain this step and what to watch for")
            }
        }
    }

    @ViewBuilder private var heading: some View {
        if preparation == nil && guide.step.control == "redo" {
            // Redo lives in the macOS Edit menu, outside this SwiftUI tree.
            Text("⇧⌘Z").monospaced().fontWeight(.medium)
                .accessibilityLabel("Shift Command Z")
                .padding(.vertical, 3).padding(.horizontal, 7)
                .helpSpotlight("redo")
        }
        Label(preparation == nil ? (recovery != nil ? "What to check" : word?.term ?? guide.step.label) : "Get ready", systemImage: word == nil ? "scope" : "book")
            .fontWeight(.semibold).foregroundStyle(StudioTheme.studioCyan)
    }

    private var instruction: some View {
        let body = recovery ?? word.map { $0.meaning + " " + $0.example } ?? (expanded ? guide.step.detail ?? guide.step.instruction : observation ?? guide.step.instruction)
        return Text(preparation ?? body)
            .foregroundStyle(StudioTheme.textPrimary)
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var finish: some View {
        HStack(spacing: 8) {
            if !inSheet {
                Button(action: back) {
                    if compact { Label("Ask", systemImage: "questionmark.bubble") } else { Text("Ask about this") }
                }
                .accessibilityLabel("Ask about this step")
                .help("Ask a question. You can resume this step from the answer.")
            }
            Button(inSheet ? "End guide" : "Done", action: done)
                .help("End the guide and clear the chat. The panel stays open.")
        }.fixedSize()
    }

    var body: some View {
        Group {
            if compact {
                VStack(alignment: .leading, spacing: 6) {
                    ViewThatFits(in: .horizontal) {
                        HStack(spacing: 4) {
                            heading.fixedSize()
                            Spacer(minLength: 2)
                            detailButton
                        }
                        VStack(alignment: .leading, spacing: 4) {
                            heading
                            HStack(spacing: 5) { detailButton }
                        }
                    }
                    instruction
                    if !expanded && preparation == nil && (guide.step.control.hasPrefix("fx:") || guide.step.control.hasPrefix("key:")) {
                        Text("Press Return to apply a typed number.")
                            .font(.caption).foregroundStyle(StudioTheme.textSecondary)
                    }
                    HStack(spacing: 4) {
                        if available.count > 1 { navigation }
                        Spacer(minLength: 2)
                        finish
                    }
                }
                .font(.system(size: 11.5))
                .controlSize(.mini)
                .padding(9)
            } else {
                HStack(spacing: 12) {
                    heading.fixedSize()
                    instruction
                    detailButton
                    if guide.target.steps.count > 1 {
                        navigation
                        Divider().frame(height: 18)
                    }
                    finish
                }
                .font(.system(size: 12))
                .controlSize(.small)
                .padding(.horizontal, 14).padding(.vertical, 7)
            }
        }
        .background(StudioTheme.bgHeader)
        .overlay(alignment: .bottom) { Divider() }
        .onChange(of: guide.step) { returnToStep() }
        .onChange(of: preparation) { returnToStep() }
    }
}

private struct HelpSpotKey: EnvironmentKey { static let defaultValue: String? = nil }
private struct HelpScrollKey: EnvironmentKey { static let defaultValue: ScrollViewProxy? = nil }

extension EnvironmentValues {
    var helpSpot: String? {
        get { self[HelpSpotKey.self] }
        set { self[HelpSpotKey.self] = newValue }
    }
    fileprivate var helpScroll: ScrollViewProxy? {
        get { self[HelpScrollKey.self] }
        set { self[HelpScrollKey.self] = newValue }
    }
}

private struct HelpSpotlight: ViewModifier {
    @Environment(\.helpSpot) private var spot
    @Environment(\.helpScroll) private var scroll
    let name: String
    var repeated = false
    var alignment: CGFloat = 0.04

    @ViewBuilder func body(content: Content) -> some View {
        let active = spot == name
        let outlined = content
            .overlay {
                if active {
                    RoundedRectangle(cornerRadius: 6)
                        .strokeBorder(StudioTheme.studioCyan, lineWidth: 2)
                        .padding(scroll != nil || repeated || name.hasPrefix("grade-") ? -3 : 0)
                        .allowsHitTesting(false).accessibilityHidden(true)
                }
            }
        if repeated {
            outlined
        } else {
            outlined
                .id("help-" + name)
                .task(id: active) {
                    guard active, let scroll else { return }
                    // Wait for disclosure content to take its place in the stack.
                    await Task.yield()
                    if !Task.isCancelled {
                        scroll.scrollTo("help-" + name, anchor: UnitPoint(x: 0.5, y: alignment))
                    }
                }
        }
    }
}

extension View {
    // A repeating row must not receive the same scroll ID as its neighbors.
    func helpAction(_ name: String) -> some View { modifier(HelpSpotlight(name: name, repeated: true)) }
    func helpSpotlight(_ name: String, alignment: CGFloat = 0.04) -> some View {
        modifier(HelpSpotlight(name: name, alignment: alignment))
    }
    func helpDisclosure(_ name: String, expanded: Binding<Bool>, reveals: [String] = []) -> some View {
        modifier(HelpExpansion(name: name, expanded: expanded, reveals: reveals))
    }
    func helpViewport() -> some View {
        ScrollViewReader { proxy in self.environment(\.helpScroll, proxy) }
    }
}

private struct HelpExpansion: ViewModifier {
    @Environment(\.helpSpot) private var spot
    let name: String
    @Binding var expanded: Bool
    let reveals: [String]

    func body(content: Content) -> some View {
        content
            .onChange(of: spot, initial: true) {
                if let spot, spot == name || reveals.contains(spot) { expanded = true }
            }
            .helpSpotlight(name)
    }
}

struct HelpDisclosure<Content: View>: View {
    @State private var expanded = false
    let title, name: String
    let reveals: [String]
    @ViewBuilder let content: () -> Content

    init(_ title: String, _ name: String, reveals: [String] = [], @ViewBuilder content: @escaping () -> Content) {
        self.title = title
        self.name = name
        self.reveals = reveals
        self.content = content
    }

    var body: some View {
        DisclosureGroup(title, isExpanded: $expanded, content: content)
            .helpDisclosure(name, expanded: $expanded, reveals: reveals)
    }
}
