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

    @MainActor func spotlight(in store: StudioStore) -> String {
        if inExport && !store.showExportSheet { return "export" }
        if panel == "Source" && store.project?.assets.isEmpty == false {
            guard let asset = store.sourceViewer.asset, store.project?.assets[asset] != nil else { return "open-source" }
            if step.control == "open-source" || preparation(in: store) != nil { return "source" }
        }
        guard preparation(in: store) != nil else { return step.control }
        let hasClips = store.sequence?.clips.isEmpty == false
        if (step.need == "media" || !hasClips) && store.project?.assets.isEmpty != false { return "import" }
        if step.control == "copy-effects", store.sourceViewer.copied.isEmpty,
           let clip = store.selectedClip, store.sequence?.tracks[clip.trackId]?.locked == false { return "copy-clip" }
        return hasClips ? "timeline" : "media"
    }

    var inExport: Bool { step.control.hasPrefix("delivery-") }

    mutating func didOpenExport() {
        guard step.control == "export", target.steps.indices.contains(index + 1),
              target.steps[index + 1].control.hasPrefix("delivery-") else { return }
        move(by: 1)
    }

    // The Color workspace can still be showing a selected shot outside
    // the playhead range. Don't suggest moving a slider the viewer can't show.
    @MainActor func preparation(in store: StudioStore?) -> String? {
        guard let store else { return nil }
        if inExport && !store.showExportSheet {
            return "Click Export at the top right to continue with this step."
        }
        let color = panel == "Color" && !["grade-scopes", "grade-close"].contains(step.control)
        if let need = step.need ?? (color ? "timeline" : nil) {
            let hasClips = store.sequence?.clips.isEmpty == false
            if (need == "media" || !hasClips) && store.project?.assets.isEmpty != false {
                return "Click Import at the top right. Choose a recording, then look for its name in Media."
            }
            if need != "media" && !hasClips {
                return "Open Media on the left. Click + on a recording to put it on the timeline. Then return to this step."
            }
            if ["clip", "picture", "audio"].contains(need) {
                let track = store.selectedClip.flatMap { store.sequence?.tracks[$0.trackId] }
                if need == "audio" && track?.kind != "audio" {
                    return "Click the sound strip on an audio track like A1. Look for the little peaks below the pictures."
                }
                if need == "picture" && (track == nil || track?.kind == "audio") {
                    return "Click a picture strip on a video track like V1. Click its middle, away from the edges."
                }
                guard let track else { return "Click a clip on the timeline to select it." }
                if track.locked { return "That track is locked. Choose a clip on an unlocked track to edit it." }
            }
        }
        if panel == "Source" && step.control != "open-source" {
            guard let asset = store.sourceViewer.asset, let take = store.project?.assets[asset] else {
                return "Click the play rectangle on a recording, or Source in Details, to open its own viewer."
            }
            if step.control == "source-similar" && !take.streams.values.contains(where: { $0.kind != "audio" }) {
                return "This recording has no picture. Go back to Media and open a video in Source."
            }
        }
        if step.control == "group-options" && store.selectedClip?.source.sequenceId == nil {
            return "Select a grouped picture on the timeline to see its contents. If you need to make one first, return to the previous step."
        }
        if step.control == "copy-effects" && store.sourceViewer.copied.isEmpty {
            return "Select one graded clip. Click Copy in Tools before choosing the recipients."
        }
        if ["reverse", "freeze", "playback-speed"].contains(step.control),
           let kind = store.selectedClip?.source.kind, !["asset", "sequence"].contains(kind) {
            return "Choose a video recording or a picture group. A title has no moving footage to reverse or freeze."
        }
        guard color else { return nil }
        guard let shot = store.activeVideoClipAtPlayhead,
              let track = store.sequence?.tracks[shot.clip.trackId] else {
            return "Click a video clip, then click the time ruler above it so the red line crosses the clip."
        }
        guard track.enabled && shot.clip.enabled else {
            return "The picture is hidden. Choose a visible video clip to see your adjustments."
        }
        guard !track.locked else { return "This track is locked. Select a video clip on an unlocked track." }
        guard store.currentFrame >= shot.clip.start, store.currentFrame - shot.clip.start < shot.clip.length else {
            return "Click the time ruler above your selected clip so the red line crosses it and you can see your changes."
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
