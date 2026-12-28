import AppKit
import SwiftUI

@MainActor
final class AboutStudioPanel: NSPanel {
    static let shared = AboutStudioPanel()

    private init() {
        super.init(contentRect: NSRect(origin: .zero, size: AboutStudio.size),
                   styleMask: [.titled, .closable, .fullSizeContentView],
                   backing: .buffered, defer: true)
        title = "About OVP Studio"
        titleVisibility = .hidden
        titlebarAppearsTransparent = true
        isMovableByWindowBackground = true
        isReleasedWhenClosed = false
        standardWindowButton(.miniaturizeButton)?.isHidden = true
        standardWindowButton(.zoomButton)?.isHidden = true
    }

    func present() {
        if !isVisible {
            let host = NSHostingView(rootView: AboutStudio())
            host.safeAreaRegions = []
            host.sizingOptions = []
            contentView = host
            center()
        }
        makeKeyAndOrderFront(nil)
    }

    override func cancelOperation(_ sender: Any?) { performClose(sender) }

    override func close() {
        super.close()
        contentView = nil // A closed About window must not keep rendering film frames.
    }
}

struct AboutStudio: View {
    static let size = CGSize(width: 640, height: 456)
    private enum Page: String { case credits = "Credits", license = "License" }
    @State private var detail: Page?
    @State private var copied = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    private struct Attribution: Decodable {
        struct Credit: Decodable {
            let role: String
            let name: String
        }
        let creator: String
        let links: [String: URL]
        let credits: [Credit]
    }
    private static let version: String = {
        let info = Bundle.main.infoDictionary
        guard let version = info?["CFBundleShortVersionString"] as? String else { return "Development build" }
        let build = info?["CFBundleVersion"] as? String
        return "Version \(version)" + (build.map { "  ·  Build \($0)" } ?? "")
    }()

    // SwiftPM runs the unbundled executable from the checkout.
    private static let mac = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
        .appendingPathComponent("../../..").standardizedFileURL
    private static let attribution: Attribution? = {
        let file = Bundle.main.url(forResource: "StudioCredits", withExtension: "json")
            ?? mac.appendingPathComponent("../StudioCredits.json")
        return try? JSONDecoder().decode(Attribution.self, from: Data(contentsOf: file))
    }()
    private static let license: String? = {
        let file = Bundle.main.url(forResource: "LICENSE", withExtension: nil)
            ?? mac.appendingPathComponent("../../LICENSE")
        return try? String(contentsOf: file, encoding: .utf8)
    }()
    static let icon: NSImage = {
        let url = Bundle.main.url(forResource: "AppIcon", withExtension: "icns")
            ?? mac.appendingPathComponent("Resources/AppIcon.icns")
        return NSImage(contentsOf: url) ?? NSApp.applicationIconImage
    }()

    var body: some View {
        ZStack {
            LinearGradient(colors: [Color(red: 0.024, green: 0.037, blue: 0.075),
                                    Color(red: 0.056, green: 0.061, blue: 0.112),
                                    Color(red: 0.028, green: 0.035, blue: 0.060)],
                           startPoint: .top, endPoint: .bottom)
            // Keep the film clock and the user's pause choice when navigating back.
            overview
                .opacity(detail == nil ? 1 : 0)
                .disabled(detail != nil)
                .allowsHitTesting(detail == nil)
                .accessibilityHidden(detail != nil)
            if let detail { details(detail) }
        }
        .frame(width: Self.size.width, height: Self.size.height)
        .preferredColorScheme(.dark)
        .animation(reduceMotion ? nil : .easeOut(duration: 0.18), value: detail)
    }

    private var overview: some View {
        VStack(spacing: 0) {
            Image(nsImage: Self.icon)
                .resizable().interpolation(.high)
                .frame(width: 200, height: 200)
                .shadow(color: .black.opacity(0.5), radius: 14, y: 9)
                .accessibilityHidden(true)
                .allowsHitTesting(false)
                .padding(.top, 39)
            Text("OVP \(Text("Studio").fontWeight(.light))")
                .font(.system(size: 46, weight: .bold))
                .tracking(-1.25)
                .foregroundStyle(LinearGradient(colors: [.white, Color(red: 0.80, green: 0.86, blue: 1)],
                                                 startPoint: .top, endPoint: .bottom))
                .accessibilityAddTraits(.isHeader)
                .padding(.top, 10)
            Button {
                NSPasteboard.general.clearContents()
                copied = NSPasteboard.general.setString("OVP Studio " + Self.version, forType: .string)
            } label: {
                HStack(spacing: 8) {
                    Text(Self.version).monospacedDigit()
                    Image(systemName: copied ? "checkmark" : "doc.on.doc")
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(copied ? Color.mint : Color.secondary)
                        .frame(width: 15)
                }
                .font(.system(size: 14, weight: .medium))
                .foregroundStyle(.white.opacity(0.7))
                .padding(.horizontal, 12).frame(height: 32)
                .contentShape(Capsule())
            }
            .buttonStyle(AboutButtonStyle())
            .help(copied ? "Copied" : "Copy version information")
            .accessibilityLabel(copied ? "Version copied" : "Copy \(Self.version)")
            .task(id: copied) {
                guard copied else { return }
                try? await Task.sleep(for: .seconds(2))
                if !Task.isCancelled { copied = false }
            }
            if let creator = Self.attribution?.creator {
                Text("Created by \(creator)")
                    .font(.system(size: 13))
                    .foregroundStyle(Color(red: 0.70, green: 0.72, blue: 0.79))
                    .padding(.top, 3)
            }
            Spacer()
            HStack(spacing: 2) {
                Button { detail = .credits } label: { Label("Credits", systemImage: "person.2") }
                separator
                Button { detail = .license } label: { Label("License", systemImage: "doc.text") }
                if let site = Self.attribution?.links["website"] {
                    separator
                    Link(destination: site) { Label("Website", systemImage: "globe") }
                }
                if let source = Self.attribution?.links["source"] {
                    separator
                    Link(destination: source) { Label("Source Code", systemImage: "chevron.left.forwardslash.chevron.right") }
                }
            }
            .buttonStyle(AboutButtonStyle(action: true))
            .font(.system(size: 13, weight: .medium))
            .padding(4)
            .background(.white.opacity(0.055), in: Capsule(style: .circular))
            .overlay(Capsule(style: .circular).strokeBorder(.white.opacity(0.12), lineWidth: 0.8))
            .padding(.bottom, 30)
        }
        .frame(maxWidth: .infinity)
        .background(alignment: .top) { AboutFilm(visible: detail == nil) }
    }

    private var separator: some View {
        Rectangle().fill(.white.opacity(0.16)).frame(width: 1, height: 14)
    }

    private func details(_ page: Page) -> some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack(spacing: 8) {
                Button { detail = nil } label: { Label("Back", systemImage: "chevron.left") }
                    .buttonStyle(AboutButtonStyle(action: true))
                    .keyboardShortcut(.cancelAction)
                Spacer()
                Image(nsImage: Self.icon).resizable().frame(width: 25, height: 25).accessibilityHidden(true)
                Text("Open Video Project · V5").foregroundStyle(.secondary)
            }
            Text(page.rawValue).font(.system(size: 30, weight: .bold)).accessibilityAddTraits(.isHeader)
            LinearGradient(colors: [.mint, .blue, .purple, .pink, .orange],
                           startPoint: .leading, endPoint: .trailing).frame(height: 1).opacity(0.65)
            if page == .credits {
                if let data = Self.attribution {
                    credits(data)
                } else {
                    Link("View project credits", destination: URL(string: "https://github.com/TheMarco/OVP-Studio")!)
                }
            } else {
                Text("OVP Studio is distributed under the GNU GPL, version 3 or later.")
                ScrollView {
                    if let license = Self.license {
                        Text(verbatim: license).font(.system(size: 12, design: .monospaced))
                            .textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
                    } else {
                        Link("Read the full license ↗", destination: URL(string: "https://github.com/TheMarco/OVP-Studio/blob/main/LICENSE")!)
                    }
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .padding(.horizontal, 36).padding(.top, 30).padding(.bottom, 24)
    }

    private func credits(_ data: Attribution) -> some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack {
                VStack(alignment: .leading, spacing: 3) {
                    Text("Created by").font(.callout).foregroundStyle(.secondary)
                    Text(data.creator).font(.system(size: 17, weight: .semibold)).textSelection(.enabled)
                }
                Spacer()
                if let social = data.links["social"] { Link("@AIandDesign", destination: social) }
                if let site = data.links["profile"] { Link("ai-created.com", destination: site) }
            }
            .buttonStyle(.bordered).controlSize(.small)
            .padding(14)
            .background(LinearGradient(colors: [.cyan.opacity(0.12), .purple.opacity(0.14)],
                                       startPoint: .leading, endPoint: .trailing),
                        in: RoundedRectangle(cornerRadius: 12))
            ScrollView {
                Grid(alignment: .leading, horizontalSpacing: 24, verticalSpacing: 10) {
                    ForEach(data.credits, id: \.role) { item in
                        GridRow {
                            Text(item.role).foregroundStyle(.secondary)
                            Text(item.name).fontWeight(.medium)
                        }
                    }
                }
                .textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            if let url = data.links["notices"] {
                Link("Third-party notices ↗", destination: url).tint(.mint)
            }
        }
    }
}

struct AboutButtonStyle: ButtonStyle {
    var action = false
    @State private var hovering = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .foregroundStyle(.white.opacity(hovering ? 1 : 0.9))
            .padding(.horizontal, action ? 15 : 0)
            .padding(.vertical, action ? 10 : 0)
            .background(.white.opacity(configuration.isPressed ? 0.19 : hovering ? 0.10 : 0), in: Capsule())
            .contentShape(Capsule())
            .onHover { hovering = $0 }
            .scaleEffect(configuration.isPressed && !reduceMotion ? 0.98 : 1)
            .animation(reduceMotion ? nil : .smooth(duration: 0.16), value: hovering)
    }
}
