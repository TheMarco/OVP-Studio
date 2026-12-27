import SwiftUI
import AppKit

final class OvpStudioAppDelegate: NSObject, NSApplicationDelegate {
    var onTerminate: (() -> Void)?
    var keyMonitor: Any?

    func applicationDidFinishLaunching(_ notification: Notification) {
        NSApp.setActivationPolicy(.regular)
        NSApp.activate(ignoringOtherApps: true)
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        true
    }

    func applicationWillTerminate(_ notification: Notification) {
        if let m = keyMonitor {
            NSEvent.removeMonitor(m)
            keyMonitor = nil
        }
        onTerminate?()
    }
}

@main
struct OVPStudioApp: App {
    @NSApplicationDelegateAdaptor(OvpStudioAppDelegate.self) private var appDelegate
    @State private var store = StudioStore()
    @AppStorage("studio.appearance") private var appearance = "Dark"

    private static let shortCommands = [
        ("j", "Play backward"), ("k", "Stop"), ("l", "Play forward"), ("v", "Select"),
        ("b", "Trim"), ("c", "Razor"), ("y", "Slip"), ("s", "Snap"), ("i", "Mark in"), ("o", "Mark out")
    ]
    private static let shortcutDefaultsKey = "studio.editKeys"
    private static var shortcuts: [String: String] {
        UserDefaults.standard.dictionary(forKey: shortcutDefaultsKey) as? [String: String] ?? [:]
    }

    private static func action(for key: String) -> String {
        let mappings = shortcuts
        if let action = mappings.first(where: { $0.value == key })?.key { return action }
        if mappings[key] != nil || (key == "r" && mappings["c"] != nil) { return "" }
        return key
    }

    private func editShortcut() {
        let dialog = NSAlert()
        dialog.messageText = "Editing shortcuts"
        dialog.informativeText = "Choose an action and enter a single letter. Assigning a key already in use swaps the two shortcuts."
        let action = NSPopUpButton(frame: NSRect(x: 0, y: 0, width: 255, height: 26), pullsDown: false)
        var keys = Self.shortcuts
        for (key, name) in Self.shortCommands {
            action.addItem(withTitle: "\(name)    \((keys[key] ?? key).uppercased())")
        }
        let field = NSTextField(frame: NSRect(x: 266, y: 1, width: 54, height: 24))
        field.placeholderString = "Key"
        field.setAccessibilityLabel("New shortcut")
        let controls = NSView(frame: NSRect(x: 0, y: 0, width: 320, height: 29))
        controls.addSubview(action)
        controls.addSubview(field)
        dialog.accessoryView = controls
        dialog.addButton(withTitle: "Assign")
        dialog.addButton(withTitle: "Cancel")
        dialog.addButton(withTitle: "Restore Defaults")
        switch dialog.runModal() {
        case .alertFirstButtonReturn:
            let new = field.stringValue.lowercased()
            guard new.utf8.count == 1, let letter = new.utf8.first, (97...122).contains(letter) else {
                store.errorMessage = "Choose a single letter from A to Z."
                return
            }
            let key = Self.shortCommands[action.indexOfSelectedItem].0
            if let conflict = Self.shortCommands.first(where: { (keys[$0.0] ?? $0.0) == new }) {
                keys[conflict.0] = keys[key] ?? key
            }
            keys[key] = new
            UserDefaults.standard.set(keys, forKey: Self.shortcutDefaultsKey)
            store.statusMessage = "Assigned \(new.uppercased()) to \(Self.shortCommands[action.indexOfSelectedItem].1)"
        case .alertThirdButtonReturn:
            UserDefaults.standard.removeObject(forKey: Self.shortcutDefaultsKey)
            store.statusMessage = "Restored editing shortcuts"
        default: break
        }
    }

    var body: some Scene {
        WindowGroup("OVP Studio") {
            StudioRootView(store: store)
                .onOpenURL { url in
                    if url.isFileURL && url.pathExtension.lowercased() == "ovp" { store.bootEngine(); store.openProject(at: url) }
                }
                .preferredColorScheme(appearance == "System" ? nil : (appearance == "Light" ? .light : .dark))
                .frame(minWidth: 1180, minHeight: 740)
                .onAppear {
                    appDelegate.onTerminate = { [store] in
                        MainActor.assumeIsolated { store.shutdownEngine() }
                    }
                    if appDelegate.keyMonitor == nil {
                        appDelegate.keyMonitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [store] ev in
                            // Never steal keys from file panels, sheets, alerts, or text editing.
                            if NSApp.modalWindow != nil { return ev }
                            if let key = NSApp.keyWindow {
                                if key is NSPanel { return ev }
                                if key.attachedSheet != nil { return ev }
                                if let fr = key.firstResponder,
                                   (fr is NSText || fr is NSTextField) {
                                    return ev
                                }
                            }
                            if store.showPairingSheet || store.showExportSheet || store.showNewBranchSheet
                                || store.showAddTitleSheet || store.showLossReportSheet || store.showSuiteSheet
                                || store.rejectTargetProposalId != nil { return ev }
                            let mods = ev.modifierFlags.intersection([.command, .control, .option])
                            guard mods.isEmpty else { return ev }

                            if ev.keyCode == 53 && store.dragPreview != nil {
                                store.dragCancelled = true
                                store.dragPreview = nil
                                return nil
                            }
                            // Arrow keys (frame stepping)
                            if ev.keyCode == 123 { // Left
                                let step: Int64 = ev.modifierFlags.contains(.shift) ? 10 : 1
                                MainActor.assumeIsolated {
                                    store.stopTransport()
                                    store.seek(to: store.currentFrame - step)
                                }
                                return nil
                            }
                            if ev.keyCode == 124 { // Right
                                let step: Int64 = ev.modifierFlags.contains(.shift) ? 10 : 1
                                MainActor.assumeIsolated {
                                    store.stopTransport()
                                    store.seek(to: store.currentFrame + step)
                                }
                                return nil
                            }

                            guard let ch = ev.charactersIgnoringModifiers?.lowercased() else { return ev }
                            switch Self.action(for: ch) {
                            case " ":
                                MainActor.assumeIsolated { store.togglePlayPause() }; return nil
                            case "k":
                                MainActor.assumeIsolated { store.stopTransport() }; return nil
                            case "j":
                                MainActor.assumeIsolated { store.jog(direction: -1) }; return nil
                            case "l":
                                MainActor.assumeIsolated { store.jog(direction: 1) }; return nil
                            case "v":
                                MainActor.assumeIsolated { store.activeTool = .select }; return nil
                            case "b":
                                MainActor.assumeIsolated { store.activeTool = .trim }; return nil
                            case "c", "r":
                                MainActor.assumeIsolated { store.activeTool = .razor }; return nil
                            case "y":
                                MainActor.assumeIsolated { store.activeTool = .slip }; return nil
                            case "s":
                                MainActor.assumeIsolated { store.snapEnabled.toggle() }; return nil
                            case "i":
                                MainActor.assumeIsolated { store.inFrame = store.currentFrame }; return nil
                            case "o":
                                MainActor.assumeIsolated { store.outFrame = store.currentFrame }; return nil
                            case "=", "+":
                                MainActor.assumeIsolated { store.pixelsPerFrame = min(14.0, store.pixelsPerFrame * 1.25) }; return nil
                            case "-":
                                MainActor.assumeIsolated { store.pixelsPerFrame = max(0.005, store.pixelsPerFrame * 0.8) }; return nil
                            default:
                                return ev
                            }
                        }
                    }
                    store.bootEngine()
                }
        }
        .windowStyle(.hiddenTitleBar)
        .defaultSize(width: 1460, height: 900)
        .commands {
            CommandGroup(replacing: .help) {
                Button("OVP Studio Help") {
                    let url = Bundle.main.url(forResource: "Studio-Help", withExtension: "html")
                        ?? URL(string: "https://themarco.github.io/OVP-Studio/manual/")!
                    NSWorkspace.shared.open(url)
                }
                .keyboardShortcut("?", modifiers: .command)
                Button("MCP Editing Guide") {
                    let url = Bundle.main.url(forResource: "MCP-GUIDE", withExtension: "md")
                        ?? URL(string: "https://themarco.github.io/OVP-Studio/assets/MCP-GUIDE.md")!
                    NSWorkspace.shared.open(url)
                }
            }
            CommandGroup(replacing: .saveItem) {
                Button("Save Project") { store.saveProject() }
                    .keyboardShortcut("s", modifiers: .command)
            }
            CommandGroup(replacing: .newItem) {
                Button("New Project…") { store.newProjectPanel() }
                    .keyboardShortcut("n", modifiers: .command)
                Button("Relink Selected Clip…") { store.relinkSelectedClip() }
                    .disabled(store.selectedClip == nil)
                Button("Review Project File…") { store.reviewProjectFile() }
                Button("Collect Project and Media…") { store.collectProject() }
                    .disabled(store.project == nil || store.activeBranch != "main")
                Button("Open Project…") { store.openProjectPanel() }
                    .keyboardShortcut("o", modifiers: .command)
                Button("Reset HD Demo Project") { store.openDemo(reset: true) }
                Divider()
                Button("Import Media Files…") { store.importMediaPanel() }
                    .keyboardShortcut("i", modifiers: [.command, .shift])
                Button("Export Checked Master…") { store.openExportSheet() }
                    .keyboardShortcut("e", modifiers: [.command, .shift])
                Divider()
                Menu("Timeline Interchange (OTIO / FCPXML / EDL / AAF)") {
                    Button("Export OpenTimelineIO (.otio)…") { store.exportInterchangePanel(format: "otio") }
                    Button("Export Final Cut Pro XML (.fcpxml)…") { store.exportInterchangePanel(format: "fcpxml") }
                    Button("Export CMX 3600 EDL (.edl)…") { store.exportInterchangePanel(format: "edl") }
                    Button("Export Linked AAF (.aaf)…") { store.exportInterchangePanel(format: "aaf") }
                    Button("Export AAF Composition Manifest (.aaf.json)…") { store.exportInterchangePanel(format: "aaf-json") }
                    Divider()
                    Button("Import Linked AAF (.aaf)…") { store.importInterchangePanel(format: "aaf") }
                    Button("Import OpenTimelineIO (.otio)…") { store.importInterchangePanel(format: "otio") }
                    Button("Import Final Cut Pro XML (.fcpxml)…") { store.importInterchangePanel(format: "fcpxml") }
                }
            }

            CommandGroup(replacing: .undoRedo) {
                Button("Undo (Restore Previous Revision)") { store.undoLast() }
                    .keyboardShortcut("z", modifiers: .command)
                    .disabled(store.history.isEmpty || store.activeBranch != "main")
                Button("Redo") { store.undoLast(redo: true) }
                    .keyboardShortcut("z", modifiers: [.command, .shift])
                    .disabled(store.history.isEmpty || store.activeBranch != "main")
            }

            CommandMenu("Sequence") {
                Button("Editing Shortcuts…") { editShortcut() }
                Picker("Appearance", selection: $appearance) {
                    Text("System").tag("System")
                    Text("Dark").tag("Dark")
                    Text("Light").tag("Light")
                }
                Button("Remove Selected Clips") { store.removeSelection() }
                    .keyboardShortcut(.delete, modifiers: [])
                    .disabled(store.selectedClip == nil)
                Button("Split Selected Clip at Playhead") {
                    if let cid = store.selectedClipId { store.splitClip(clipId: cid, atFrame: store.currentFrame) }
                }
                .keyboardShortcut("k", modifiers: .command)
                Button("Add Video Track") { store.addTrack(kind: "video") }
                Button("Add Audio Track (48 kHz)") { store.addTrack(kind: "audio") }
                Button("Insert CoreText Vector Title…") { store.showAddTitleSheet = true }
                    .keyboardShortcut("t", modifiers: [.command, .shift])
                Divider()
                Button("Toggle Ripple / Place Mode") { store.rippleMode.toggle() }
                Button("Toggle Cut Snapping") { store.snapEnabled.toggle() }
            }

            CommandMenu("Agent") {
                Button("New Private Branch…") { store.showNewBranchSheet = true }
                Button("Connect Agent…") { store.showPairingSheet = true }
            }

            CommandMenu("Suite") {
                Button("Send Selected Clip to Audacity Studio (48 kHz Stem)…") {
                    if let cid = store.selectedClipId { store.exportAudacityHandoff(clipId: cid) }
                }
                .disabled(store.selectedClipId == nil)
                Button("Send Current Frame to NeuralChroma (Linear Plate)…") {
                    if let target = store.activeVideoClipAtPlayhead {
                        store.exportNeuralChromaHandoff(clipId: target.id)
                    }
                }
                .disabled(store.activeVideoClipAtPlayhead == nil)
                Divider()
                Button("Import Verified Suite Handoff Return…") {
                    store.importHandoffReturnPanel()
                }
                Divider()
                Button("OCIO Color, Local Analysis & Verified Plugins…") {
                    store.openSuiteSheet()
                }
            }

            CommandMenu("Transport") {
                Button(store.playing ? "Pause" : "Play") { store.togglePlayPause() }
                    .keyboardShortcut(.space, modifiers: [])
                Button("Jump to Start") { store.seek(to: 0) }
                Button("Toggle Loop Playback") { store.loopEnabled.toggle() }
            }
        }
    }
}

struct StudioRootView: View {
    @Bindable var store: StudioStore

    var body: some View {
        VStack(spacing: 0) {
            TopToolbarView(store: store)

            if let err = store.errorMessage {
                HStack(spacing: 8) {
                    Image(systemName: "exclamationmark.triangle.fill")
                        .foregroundStyle(StudioTheme.pendingAmber)
                    Text(err)
                        .font(.system(size: 11, weight: .medium))
                        .foregroundStyle(StudioTheme.textPrimary)
                        .lineLimit(2)
                    Spacer()
                    Button { store.errorMessage = nil } label: {
                        Image(systemName: "xmark").font(.system(size: 10, weight: .bold))
                    }
                    .buttonStyle(.plain)
                }
                .padding(.horizontal, 12)
                .padding(.vertical, 6)
                .background(StudioTheme.dangerRed.opacity(0.28))
                .overlay(alignment: .bottom) { Rectangle().fill(StudioTheme.dangerRed.opacity(0.6)).frame(height: 1) }
            }

            // Main Pro Studio Layout: Upper [Media Sidebar | Metal Program Monitor | Inspector & Agent Review] + Lower [Multitrack Timeline]
            VSplitView {
                HSplitView {
                    if store.showLeftSidebar {
                        SidebarPanelsView(store: store)
                            .frame(minWidth: 236, idealWidth: 268, maxWidth: 340)
                    }

                    ProgramMonitorView(store: store)
                        .frame(minWidth: 420, maxWidth: .infinity, maxHeight: .infinity)

                    if store.showRightSidebar {
                        InspectorReviewView(store: store)
                            .frame(minWidth: 290, idealWidth: 340, maxWidth: 430)
                    }
                }
                .frame(minHeight: 300, idealHeight: 460)

                MultitrackTimelineView(store: store)
                    .frame(minHeight: 200, idealHeight: store.workspaceMode == .color ? 220 : 320)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)

            if store.workspaceMode == .color {
                ColorGradingDockView(store: store)
            }

            BottomTransportView(store: store)
        }
        .background(StudioTheme.bgVoid)
        .sheet(isPresented: $store.showExportSheet) {
            ExportStudioSheetView(store: store)
        }
        .sheet(isPresented: $store.showPairingSheet) {
            PairingSheetView(store: store)
        }
        .sheet(isPresented: $store.showNewBranchSheet) {
            NewBranchSheetView(store: store)
        }
        .sheet(isPresented: $store.showAddTitleSheet) {
            AddTitleSheetView(store: store)
        }
        .sheet(isPresented: $store.showLossReportSheet) {
            if let rep = store.lastLossReport {
                LossReportSheetView(report: rep)
            }
        }
        .sheet(isPresented: $store.showSuiteSheet) {
            SuitePipelineSheetView(store: store)
        }
        .sheet(isPresented: Binding(
            get: { store.rejectTargetProposalId != nil },
            set: { if !$0 { store.rejectTargetProposalId = nil } }
        )) {
            if let pid = store.rejectTargetProposalId {
                RejectProposalSheetView(store: store, proposalId: pid)
            }
        }
    }
}
