import SwiftUI

struct HelpStep: Decodable, Equatable {
    let control, label, instruction: String
    var panel, detail, need: String?
}

struct HelpDestination: Decodable, Equatable, Identifiable {
    let control, panel, label, instruction: String
    let steps: [HelpStep]
    var start: Int?
    var id: String { control }
}

// Hold only the chat state needed by Back to answer. Closing a chat, finishing
// a walkthrough, changing project or switching cuts discards it.
struct GuidedHelp {
    let target: HelpDestination
    let turns: [HelpTurn]
    let draft: String
    let manualOnly: Bool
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

    enum Dock { case toolbar, left, right, timeline, color, export }

    @MainActor func dock(in store: StudioStore) -> Dock {
        if inExport && store.showExportSheet { return .export }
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

    @MainActor func spotlight(in store: StudioStore) -> String {
        if let setup = setup(in: store) { return setup.control }
        if step.control == "open-source", let asset = store.sourceViewer.asset, store.project?.assets[asset] != nil {
            return "source"
        }
        return parameterRow(in: store) ?? step.control
    }

    var inExport: Bool { step.control.hasPrefix("delivery-") }

    mutating func didOpenExport() {
        guard step.control == "export", target.steps.indices.contains(index + 1),
              target.steps[index + 1].control.hasPrefix("delivery-") else { return }
        move(by: 1)
    }

    @MainActor func preparation(in store: StudioStore?) -> String? {
        guard let store else { return nil }
        return setup(in: store)?.message
    }

    // Keep the instruction and its actual prerequisite together. A guide can
    // visit several different panels as selection and playback change.
    @MainActor private func setup(in store: StudioStore) -> (control: String, message: String)? {
        if inExport && !store.showExportSheet {
            return ("export", "Click Export at the top right to continue with this step.")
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
        if step.control == "preview-render" {
            guard let start = store.inFrame else {
                return ("mark-in", "Click the ruler where the section starts, then click In by the playback controls.")
            }
            guard let end = store.outFrame, end >= start else {
                return ("mark-out", "Click the ruler at or after In, then click Out by the playback controls. This frame will be included.")
            }
        }
        if let clip = store.selectedClip, step.need == "picture" {
            if ["scenes", "scenes-find", "stabilize", "stabilize-apply", "retime", "fx:core.timewarp:rate"].contains(step.control),
               clip.source.assetId.flatMap({ store.project?.assets[$0] })?.streams.values.contains(where: { $0.kind == "video" }) != true {
                return ("timeline", "Click a video recording on the timeline. This step needs moving footage. A title or still image has no recorded motion.")
            }
            if step.control == "transitions" || step.control.hasPrefix("transition-") {
                if store.sequence?.clips.values.contains(where: { $0.trackId == clip.trackId && $0.start == clip.start + clip.length }) != true {
                    return ("timeline", "Choose two shots touching on the same picture track. Click the first one. If there’s a gap, move the second one against it first.")
                }
            }
            if parameter != nil || step.control == "monitor-mode" {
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
        manualOnly = chat.manualOnly
        inviteDismissed = chat.inviteDismissed
    }
}

struct HelpGuideBar: View {
    let guide: GuidedHelp
    let preparation: String?
    let move: (Int) -> Void
    let back, done: () -> Void

    var compact = false
    var inSheet = false
    var showPanel: (() -> Void)?
    @State private var readingDetail = false

    func card(inSheet: Bool = false) -> Self {
        var copy = self
        copy.compact = true
        copy.inSheet = inSheet
        return copy
    }

    private var available: [Int] {
        guide.target.steps.indices.filter { !inSheet || guide.target.steps[$0].control.hasPrefix("delivery-") }
    }

    private var expanded: Bool { readingDetail && preparation == nil && guide.step.detail != nil }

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
                .disabled(!available.contains(guide.index + 1) || preparation != nil)
        }
        .fixedSize()
    }

    @ViewBuilder private var detailButton: some View {
        if let showPanel {
            Button("Show panel", action: showPanel).fixedSize()
        } else if preparation == nil && guide.step.detail != nil {
            Button(expanded ? "Show step" : "Why?") { readingDetail.toggle() }
                .fixedSize()
                .help(expanded ? "Return to the instruction" : "Explain this step and what to watch for")
        }
    }

    private var heading: some View {
        Label(preparation == nil ? guide.step.label : "Get ready", systemImage: "scope")
            .fontWeight(.semibold).foregroundStyle(StudioTheme.studioCyan)
    }

    private var instruction: some View {
        Text(preparation ?? (expanded ? guide.step.detail ?? guide.step.instruction : guide.step.instruction))
            .foregroundStyle(StudioTheme.textPrimary)
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var finish: some View {
        HStack(spacing: 8) {
            if !inSheet {
                Button(action: back) {
                    if compact { Image(systemName: "questionmark.bubble") } else { Text("Back to answer") }
                }
                .accessibilityLabel("Back to answer")
                .help("Ask a question. You can resume this step from the answer.")
            }
            Button("Done", action: done)
                .help("End the guide and clear the chat. The panel stays open.")
        }.fixedSize()
    }

    var body: some View {
        Group {
            if compact {
                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: 4) {
                        heading
                        Spacer(minLength: 2)
                        detailButton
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
        .onChange(of: guide.index) { readingDetail = false }
        .onChange(of: preparation) { readingDetail = false }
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
                        scroll.scrollTo("help-" + name, anchor: UnitPoint(x: 0.5, y: 0.04))
                    }
                }
        }
    }
}

extension View {
    // A repeating row must not receive the same scroll ID as its neighbors.
    func helpAction(_ name: String) -> some View { modifier(HelpSpotlight(name: name, repeated: true)) }
    func helpSpotlight(_ name: String) -> some View { modifier(HelpSpotlight(name: name)) }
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
