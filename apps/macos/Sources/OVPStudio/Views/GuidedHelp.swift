import SwiftUI

struct HelpDestination: Decodable, Equatable, Identifiable {
    let control, panel, label, instruction: String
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

    @MainActor init(target: HelpDestination, chat: AskStudioModel) {
        self.target = target
        turns = chat.turns
        draft = chat.text
        manualOnly = chat.manualOnly
        inviteDismissed = chat.inviteDismissed
    }
}

struct HelpGuideBar: View {
    let target: HelpDestination
    let back, done: () -> Void

    var body: some View {
        HStack(spacing: 14) {
            Label(target.label, systemImage: "scope").fontWeight(.semibold)
                .foregroundStyle(StudioTheme.studioCyan)
            Text(target.instruction).foregroundStyle(StudioTheme.textPrimary)
                .fixedSize(horizontal: false, vertical: true)
            Spacer()
            Button("Back to answer", action: back)
            Button("Done", action: done)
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
                        .padding(scroll == nil ? 0 : -3)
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
