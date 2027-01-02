import SwiftUI
import AppKit
#if canImport(NeuralHub)
import NeuralHub
import NeuralHubC
import COvpEngine
#endif

final class OvpStudioAppDelegate: NSObject, NSApplicationDelegate {
    var onTerminate: (() -> Void)?
    var keyMonitor: Any?

    func applicationDidFinishLaunching(_ notification: Notification) {
        #if canImport(NeuralHub)
        ovp_mcp_install_hub(hub_agent_call, hub_string_free, hub_intake)
        #endif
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
    @State private var workspace = StudioWorkspace()
    private var store: StudioStore { workspace.current }
    @AppStorage("studio.appearance") private var appearance = "Dark"

    private func editShortcut() {
        let dialog = NSAlert()
        dialog.messageText = "Editing shortcuts"
        let view = NSHostingView(rootView: KeyboardEditor(keys: EditShortcuts.load()))
        view.frame = NSRect(x:0,y:0,width:400,height:428)
        dialog.accessoryView = view
        dialog.addButton(withTitle:"Done")
        dialog.runModal()
    }

    var body: some Scene {
        Window("OVP Studio", id: "studio") {
            ProjectWorkspaceView(workspace: workspace)
                .onOpenURL { workspace.openFromFinder($0) }
                .preferredColorScheme(appearance == "System" ? nil : (appearance == "Light" ? .light : .dark))
                .frame(minWidth: 1180, minHeight: 740)
                .onAppear {
                    appDelegate.onTerminate = { [workspace] in
                        MainActor.assumeIsolated { workspace.shutdown() }
                    }
                    if appDelegate.keyMonitor == nil {
                        appDelegate.keyMonitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [workspace] ev in
                            // Never steal keys from file panels, sheets, alerts, or text editing.
                            if workspace.showingHelp || NSApp.modalWindow != nil { return ev }
                            if let key = NSApp.keyWindow {
                                if key is NSPanel { return ev }
                                if key.attachedSheet != nil { return ev }
                                if let fr = key.firstResponder,
                                   (fr is NSText || fr is NSTextField) {
                                    return ev
                                }
                            }
                            let mods = ev.modifierFlags.intersection([.command, .control, .option])
                            if mods == .control, ev.keyCode == 48, !workspace.tabs.isEmpty {
                                workspace.cycle(ev.modifierFlags.contains(.shift) ? -1 : 1)
                                return nil
                            }
                            guard let store = workspace.active else { return ev }
                            if mods == .command, ev.charactersIgnoringModifiers == "w" {
                                workspace.close(store)
                                return nil
                            }
                            if store.showPairingSheet || store.showSettingsSheet || store.showExportSheet || store.showShaderSheet || store.showNewBranchSheet
                                || store.showAddTitleSheet || store.showLossReportSheet || store.showSuiteSheet
                                || store.rejectTargetProposalId != nil { return ev }
                            if mods == .command, let ch = ev.charactersIgnoringModifiers?.lowercased() {
                                if ch == "c", store.selectedClip != nil { store.copyClips(); return nil }
                                if ch == "v", !store.sourceViewer.copied.isEmpty { store.pasteClips(); return nil }
                                if ch == "d", store.selectedClip != nil { store.duplicateSelection(); return nil }
                            }
                            guard mods.isEmpty else { return ev }

                            if ev.keyCode == 53 && store.dragPreview != nil {
                                store.dragCancelled = true
                                store.dragPreview = nil
                                return nil
                            }
                            // Arrow keys (frame stepping)
                            if ev.keyCode == 123 { // Left
                                if store.sourceViewer.key("arrowleft",store:store) {return nil}
                                let step: Int64 = ev.modifierFlags.contains(.shift) ? 10 : 1
                                MainActor.assumeIsolated {
                                    store.stopTransport()
                                    store.seek(to: store.currentFrame - step)
                                }
                                return nil
                            }
                            if ev.keyCode == 124 { // Right
                                if store.sourceViewer.key("arrowright",store:store) {return nil}
                                let step: Int64 = ev.modifierFlags.contains(.shift) ? 10 : 1
                                MainActor.assumeIsolated {
                                    store.stopTransport()
                                    store.seek(to: store.currentFrame + step)
                                }
                                return nil
                            }

                            guard let ch = ev.charactersIgnoringModifiers?.lowercased() else { return ev }
                            let action = EditShortcuts.action(for: ch, mappings: EditShortcuts.load())
                            if store.sourceViewer.key(action, store: store) { return nil }
                            switch action {
                            case "m": store.markNote(); return nil
                            case "f" where store.selectedClip != nil: store.editAction("matchFrame"); return nil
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
                                if let cid = store.selectedClipId {store.splitClip(clipId:cid, atFrame:store.currentFrame)}
                                return nil
                            case "t":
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
                    workspace.start()
                }
        }
        .windowStyle(.hiddenTitleBar)
        .defaultSize(width: 1460, height: 900)
        .commands {
            CommandGroup(replacing: .appInfo) {
                Button("About OVP Studio") { AboutStudioPanel.shared.present() }
            }
            CommandGroup(replacing: .help) {
                Button("Ask Studio…") {
                    // Key and main can both be nil while focus changes.
                    guard NSApp.modalWindow == nil,
                          !NSApp.windows.contains(where: { $0.attachedSheet != nil }) else { return }
                    workspace.showingHelp = true
                }
                .keyboardShortcut("j", modifiers: .command)
                Button("OVP Studio Help") {
                    #if canImport(NeuralHub)
                    HubManual.ovp.open()
                    #else
                    let url = Bundle.main.url(forResource: "Studio-Help", withExtension: "html")
                        ?? URL(string: "https://themarco.github.io/OVP-Studio/manual/")!
                    NSWorkspace.shared.open(url)
                    #endif
                }
                .keyboardShortcut("?", modifiers: .command)
                Button("MCP Editing Guide") {
                    let url = Bundle.main.url(forResource: "MCP-GUIDE", withExtension: "md")
                        ?? URL(string: "https://themarco.github.io/OVP-Studio/assets/MCP-GUIDE.md")!
                    NSWorkspace.shared.open(url)
                }
            }
            #if canImport(NeuralHub)
            HubConnectionCommands()
            #endif
            // Menu shortcuts bypass the local key monitor. While the sheet
            // is open, let AppKit route Undo and Redo to the text editor.
            if !workspace.showingHelp {
                CommandGroup(replacing: .saveItem) {
                    Button("Save Project") { store.saveProject() }
                        .keyboardShortcut("s", modifiers: .command)
                        .disabled(workspace.active == nil)
                }
                CommandGroup(replacing: .newItem) {
                    Button("New Project…") { workspace.newPanel() }
                        .keyboardShortcut("n", modifiers: .command)
                    Button("Open Project…") { workspace.openPanel() }
                        .keyboardShortcut("o", modifiers: .command)
                    Button("Recent Projects") { workspace.select(nil) }
                    Button("Open Demo") { workspace.openDemo() }
                    Button("Close Project") { if let tab = workspace.active { workspace.close(tab) } }
                        .disabled(workspace.active == nil)
                    Divider()
                    Button("Project Settings…") { store.openProjectSettings() }
                        .keyboardShortcut(",", modifiers: [.command, .shift])
                        .disabled(workspace.active == nil)
                    Button("Relink Selected Clip…") { store.relinkSelectedClip() }
                        .disabled(store.selectedClip == nil)
                    Button("Review Project File…") { store.reviewProjectFile() }
                        .disabled(workspace.active == nil)
                    Button("Collect Project and Media…") { store.collectProject() }
                        .disabled(store.project == nil || store.activeBranch != "main")
                    if store.isDemo {
                        Button("Reset HD Demo Project") { store.openDemo(reset: true) }
                    }
                    Divider()
                    Button("Import Media Files…") { store.importMediaPanel() }
                        .keyboardShortcut("i", modifiers: [.command, .shift])
                        .disabled(workspace.active == nil)
                    Button("Create in Neural Hub…") {
                        let target = store
                        target.receiveHub(existing: false) { workspace.active === target }
                    }.disabled(workspace.active == nil)
                    Button("Import from Neural Hub…") {
                        let target = store
                        target.receiveHub(existing: true) { workspace.active === target }
                    }.disabled(workspace.active == nil)
                    #if canImport(NeuralHub)
                    HubConnectionsButton()
                    #endif
                    Button("Export Checked Master…") { store.openExportSheet() }
                        .keyboardShortcut("e", modifiers: [.command, .shift])
                        .disabled(workspace.active == nil)
                    Divider()
                    Menu("Timeline Interchange") {
                        Button("Export OpenTimelineIO (.otio)…") { store.exportInterchangePanel(format: "otio") }
                        Button("Export Final Cut Pro XML (.fcpxml)…") { store.exportInterchangePanel(format: "fcpxml") }
                        Button("Export CMX 3600 EDL (.edl)…") { store.exportInterchangePanel(format: "edl") }
                        Button("Export Linked AAF (.aaf)…") { store.exportInterchangePanel(format: "aaf") }
                        Button("Export AAF Composition Manifest (.aaf.json)…") { store.exportInterchangePanel(format: "aaf-json") }
                        Divider()
                        Button("Import Linked AAF (.aaf)…") { workspace.importTimeline("aaf") }
                        Button("Import Premiere Pro Project (.prproj)…") { workspace.importTimeline("prproj") }
                        Button("Import OpenTimelineIO (.otio)…") { workspace.importTimeline("otio") }
                        Button("Import Final Cut Pro XML (.fcpxml)…") { workspace.importTimeline("fcpxml") }
                    }.disabled(workspace.active == nil)
                }

                CommandGroup(replacing: .undoRedo) {
                    Button("Undo (Restore Previous Revision)") { store.undoLast() }
                        .keyboardShortcut("z", modifiers: .command)
                        .disabled(store.history.isEmpty)
                    Button("Redo") { store.undoLast(redo: true) }
                        .keyboardShortcut("z", modifiers: [.command, .shift])
                        .disabled(store.history.isEmpty)
                }

                CommandMenu("Sequence") {
                    Button("Editing Shortcuts…") { editShortcut() }
                    Picker("Appearance", selection: $appearance) {
                        Text("System").tag("System")
                        Text("Dark").tag("Dark")
                        Text("Light").tag("Light")
                    }
                    if workspace.active != nil {
                    Button("Editing Tools") { store.showLeftSidebar = true; store.activeSidebarTab = .tools }
                    Button("Subtitles and Captions") { store.showLeftSidebar = true; store.activeSidebarTab = .captions }
                    Button("Add Marker") { store.markNote() }
                    Button("Match Frame") { store.editAction("matchFrame") }.disabled(store.selectedClip == nil)
                    Button("Duplicate Selection") { store.duplicateSelection() }.disabled(store.selectedClip == nil)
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
                }

                CommandMenu("Cuts") {
                    Button("Show Cuts") { store.showCuts() }.disabled(workspace.active == nil)
                    Button("New Alternate Cut…") { store.showNewBranchSheet = true }
                        .disabled(workspace.active == nil)
                    Divider()
                    ForEach(store.inspect?.branches ?? [], id: \.self) { cut in
                        Button(CutName.display(cut)) { store.switchBranch(cut) }
                            .disabled(cut == store.activeBranch)
                    }
                }

                CommandMenu("Agent") {
                    Button("Connect Agent…") { store.showPairingSheet = true }.disabled(workspace.active == nil)
                }

                CommandMenu("Suite") {
                    Button("Send Selected Clip to Audacity Studio (48 kHz Stem)…") {
                        if let cid = store.selectedClipId { store.exportAudacityHandoff(clipId: cid) }
                    }
                    .disabled(store.selectedClipId == nil)
                    Button("Send Current Frame to NeuralChroma (sRGB PNG)…") {
                        if let target = store.visibleVideoClipAtPlayhead {
                            store.exportNeuralChromaHandoff(clipId: target.id)
                        }
                    }
                    .disabled(store.visibleVideoClipAtPlayhead == nil)
                    Divider()
                    Button("Import Verified Suite Handoff Return…") {
                        store.importHandoffReturnPanel()
                    }.disabled(workspace.active == nil)
                    Divider()
                    Button("OCIO Color, Local Analysis & Verified Plugins…") {
                        store.openSuiteSheet()
                    }.disabled(workspace.active == nil)
                }

                CommandMenu("Transport") {
                    Button(store.playing ? "Pause" : "Play") { store.togglePlayPause() }
                        .keyboardShortcut(.space, modifiers: []).disabled(workspace.active == nil)
                    Button("Jump to Start") { store.seek(to: 0) }.disabled(workspace.active == nil)
                    Button("Toggle Loop Playback") { store.loopEnabled.toggle() }.disabled(workspace.active == nil)
                }
            }
        }
    }
}

struct StudioRootView: View {
    @Bindable var store: StudioStore
    var guideBar: HelpGuideBar?

    private func guide(at dock: GuidedHelp.Dock) -> HelpGuideBar? {
        guard let guideBar, guideBar.guide.dock(in: store) == dock else { return nil }
        return guideBar
    }

    var body: some View {
        VStack(spacing: 0) {
            guide(at: .toolbar)
            TopToolbarView(store: store)
            CollaborationBar(participants: store.participants, onControl: store.controlParticipant,
                             showPreviews: store.showAgentPreviews,
                             onTogglePreviews: { store.showAgentPreviews.toggle() })
                .helpSpotlight("agent-live")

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
                        SidebarPanelsView(store: store, guideBar: guide(at: .left))
                            .frame(minWidth: 236, idealWidth: 268, maxWidth: 340)
                    }

                    ProgramMonitorView(store: store)
                        .frame(minWidth: 420, maxWidth: .infinity, maxHeight: .infinity)

                    if store.showRightSidebar {
                        InspectorReviewView(store: store, guideBar: guide(at: .right))
                            .frame(minWidth: 290, idealWidth: 340, maxWidth: 430)
                    }
                }
                .frame(minHeight: store.workspaceMode == .color ? 210 : 300, idealHeight: 460)

                VStack(spacing: 0) {
                    guide(at: .timeline)
                    MultitrackTimelineView(store: store).helpSpotlight("timeline")
                }
                .frame(minHeight: store.workspaceMode == .color ? 140 : 200, idealHeight: store.workspaceMode == .color ? 220 : 320)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)

            if store.workspaceMode == .color {
                guide(at: .color)
                ColorGradingDockView(store: store)
            }

            BottomTransportView(store: store)
        }
        .background(StudioTheme.bgVoid)
        .sheet(item: $store.shaderToReview) { request in
            ShaderStudioSheet(store: store, initialImport: request.url)
        }
        .sheet(isPresented: $store.showSettingsSheet) {
            ProjectSettingsView(store: store, guideBar: guide(at: .settings))
        }
        .sheet(isPresented: $store.showShaderSheet) {
            ShaderStudioSheet(store: store, guideBar: guide(at: .shader))
        }
        .sheet(isPresented: $store.showExportSheet) {
            ExportStudioSheetView(store: store, guideBar: guide(at: .export))
        }
        .sheet(isPresented: $store.showPairingSheet) {
            PairingSheetView(store: store, guideBar: guide(at: .pairing))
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
