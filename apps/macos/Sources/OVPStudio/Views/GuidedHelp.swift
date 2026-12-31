import SwiftUI

struct HelpStep: Decodable, Equatable {
    let control, label, instruction: String
}

struct HelpDestination: Decodable, Equatable, Identifiable {
    let control, panel, label, instruction: String
    let steps: [HelpStep]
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

    mutating func move(by offset: Int) {
        guard target.steps.indices.contains(index + offset) else { return }
        index += offset
    }

    // The Color workspace can still be showing a selected shot outside
    // the playhead range. Don't suggest moving a slider the viewer can't show.
    @MainActor func preparation(in store: StudioStore?) -> String? {
        guard target.panel == "Color", target.control != "grade-scopes", let store else { return nil }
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

    @MainActor init(target: HelpDestination, chat: AskStudioModel) {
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

    var body: some View {
        let multiple = guide.target.steps.count > 1
        HStack(spacing: 12) {
            Label(preparation == nil ? guide.step.label : "Choose a shot", systemImage: "scope")
                .fontWeight(.semibold).foregroundStyle(StudioTheme.studioCyan)
                .fixedSize()
            Text(preparation ?? guide.step.instruction)
                .foregroundStyle(StudioTheme.textPrimary)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
            if multiple {
                HStack(spacing: 8) {
                    Button("Previous") { move(-1) }.disabled(guide.index == 0)
                    Text("\(guide.index + 1) of \(guide.target.steps.count)")
                        .monospacedDigit().foregroundStyle(StudioTheme.textSecondary)
                    Button("Next") { move(1) }
                        .disabled(guide.index + 1 >= guide.target.steps.count || preparation != nil)
                }.fixedSize()
                Divider().frame(height: 18)
            }
            Button("Back to answer", action: back).fixedSize()
            Button("Done", action: done).fixedSize()
                .help("End the guide and clear the chat. The panel stays open.")
        }
        .padding(.horizontal, 16).padding(.vertical, 7)
        .background(StudioTheme.bgHeader)
        .overlay(alignment: .bottom) { Divider() }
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

    func body(content: Content) -> some View {
        let active = spot == name
        content
            .overlay {
                if active {
                    RoundedRectangle(cornerRadius: 6)
                        .strokeBorder(StudioTheme.studioCyan, lineWidth: 2)
                        .padding(scroll != nil || name.hasPrefix("grade-") ? -3 : 0)
                        .allowsHitTesting(false).accessibilityHidden(true)
                }
            }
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

extension View {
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
