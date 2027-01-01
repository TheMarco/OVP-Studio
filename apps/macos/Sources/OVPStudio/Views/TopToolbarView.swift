import SwiftUI

struct TopToolbarView: View {
    @Bindable var store: StudioStore
    @Environment(\.helpSpot) private var helpSpot

    // Leave the name of the highlighted button legible on small displays.
    private func actionLabel(_ text: String, icon: String, control: String) -> some View {
        ViewThatFits(in: .horizontal) {
            Label(text, systemImage: icon).fixedSize()
            Label(text, systemImage: icon).labelStyle(.iconOnly)
        }
        .fixedSize(horizontal: helpSpot == control, vertical: true)
    }

    var body: some View {
        HStack(spacing: 10) {
            // 1. Studio Mode Switcher [ Edit | Color | Agent Review ]
            HStack(spacing: 2) {
                ForEach(WorkspaceMode.allCases) { mode in
                    let active = store.workspaceMode == mode
                    Button {
                        withAnimation(.easeInOut(duration: 0.14)) {
                            store.workspaceMode = mode
                            if mode == .review {
                                store.activeRightTab = .review
                                store.showRightSidebar = true
                            } else if mode == .color {
                                store.activeRightTab = .inspector
                                store.showRightSidebar = true
                            }
                        }
                    } label: {
                        HStack(spacing: 5) {
                            Image(systemName: mode.icon)
                                .font(.system(size: 10.5, weight: .bold))
                            Text(mode.rawValue)
                                .font(.system(size: 11, weight: .semibold))
                            if mode == .review && store.pendingProposalCount > 0 {
                                Text("\(store.pendingProposalCount)")
                                    .font(.system(size: 9.5, weight: .bold, design: .monospaced))
                                    .padding(.horizontal, 5)
                                    .padding(.vertical, 1)
                                    .background(active ? StudioTheme.bgVoid.opacity(0.25) : StudioTheme.pendingAmber, in: Capsule())
                                    .foregroundStyle(active ? StudioTheme.bgVoid : StudioTheme.bgVoid)
                            }
                        }
                        .padding(.horizontal, 9)
                        .frame(height: 24)
                        .foregroundStyle(active ? StudioTheme.bgVoid : StudioTheme.textSecondary)
                        .background(active ? StudioTheme.studioCyan : Color.clear, in: RoundedRectangle(cornerRadius: 4))
                    }
                    .buttonStyle(.plain)
                    .helpSpotlight(mode == .edit ? "edit-mode" : "mode-" + mode.rawValue)
                }
            }
            .padding(3)
            .background(StudioTheme.bgVoid, in: RoundedRectangle(cornerRadius: 6))
            .overlay(RoundedRectangle(cornerRadius: 6).stroke(StudioTheme.border, lineWidth: 1))

            toolbarDivider

            // 2. NLE Tool Palette (Select V, Trim T, Razor C, Slip Y)
            HStack(spacing: 2) {
                ForEach(EditTool.allCases) { tool in
                    let active = store.activeTool == tool
                    Button {
                        store.activeTool = tool
                    } label: {
                        Image(systemName: tool.systemImage)
                            .font(.system(size: 11.5, weight: .semibold))
                            .frame(width: 26, height: 24)
                            .foregroundStyle(active ? StudioTheme.bgVoid : StudioTheme.textSecondary)
                            .background(active ? StudioTheme.studioCyan : Color.clear, in: RoundedRectangle(cornerRadius: 4))
                    }
                    .buttonStyle(.plain)
                    .help("\(tool.rawValue) (\(tool.shortcut))")
                    .accessibilityLabel("\(tool.rawValue) tool")
                    .accessibilityHint("Keyboard shortcut \(tool.shortcut)")
                }
            }
            .padding(2)
            .background(StudioTheme.bgVoid.opacity(0.65), in: RoundedRectangle(cornerRadius: 6))
            .overlay(RoundedRectangle(cornerRadius: 6).stroke(StudioTheme.borderSubtle, lineWidth: 1))

            toolbarDivider

            // 3. Ripple / Snap / Quick Split
            HStack(spacing: 5) {
                Button {
                    store.rippleMode.toggle()
                } label: {
                    Label(store.rippleMode ? "Ripple" : "Place", systemImage: store.rippleMode ? "arrow.left.and.right.righttriangle.left.righttriangle.right" : "rectangle.center.inset.filled")
                        .font(.system(size: 11, weight: .semibold))
                        .padding(.horizontal, 8)
                        .frame(height: 24)
                        .foregroundStyle(store.rippleMode ? StudioTheme.bgVoid : StudioTheme.textPrimary)
                        .background(store.rippleMode ? StudioTheme.studioCyan : StudioTheme.bgElevated, in: RoundedRectangle(cornerRadius: 5))
                        .overlay(RoundedRectangle(cornerRadius: 5).stroke(StudioTheme.border, lineWidth: 0.75))
                }
                .buttonStyle(.plain)
                .help("Toggle Ripple vs Place Edit Mode").helpSpotlight("edit-mode-toggle")

                Button {
                    store.linkSelectionEnabled.toggle()
                } label: {
                    Image(systemName: "link")
                        .font(.system(size: 11, weight: .semibold))
                        .frame(width: 24, height: 24)
                        .foregroundStyle(store.linkSelectionEnabled ? StudioTheme.studioCyan : StudioTheme.textMuted)
                        .background(store.linkSelectionEnabled ? StudioTheme.studioCyan.opacity(0.15) : StudioTheme.bgElevated, in: RoundedRectangle(cornerRadius: 4))
                        .overlay(RoundedRectangle(cornerRadius: 4).stroke(store.linkSelectionEnabled ? StudioTheme.studioCyan.opacity(0.5) : StudioTheme.border, lineWidth: 0.75))
                }
                .buttonStyle(.plain)
                .help("Linked Selection (Move/Trim/Split Video & Audio Together)")
                .accessibilityLabel("Linked selection")
                .accessibilityValue(store.linkSelectionEnabled ? "On" : "Off")
                .accessibilityHint("Move, trim, or split video and audio together").helpSpotlight("linked")

                Button {
                    store.snapEnabled.toggle()
                } label: {
                    Image(systemName: "magnet")
                        .font(.system(size: 11, weight: .semibold))
                        .frame(width: 24, height: 24)
                        .foregroundStyle(store.snapEnabled ? StudioTheme.studioCyan : StudioTheme.textMuted)
                        .background(store.snapEnabled ? StudioTheme.studioCyan.opacity(0.15) : StudioTheme.bgElevated, in: RoundedRectangle(cornerRadius: 4))
                        .overlay(RoundedRectangle(cornerRadius: 4).stroke(store.snapEnabled ? StudioTheme.studioCyan.opacity(0.5) : StudioTheme.border, lineWidth: 0.75))
                }
                .buttonStyle(.plain)
                .help("Snap to Cuts (S)")
                .accessibilityLabel("Snapping")
                .accessibilityValue(store.snapEnabled ? "On" : "Off")
                .accessibilityHint("Snap edits to cuts").helpSpotlight("snap")

                Button {
                    if let cid = store.selectedClipId {
                        store.splitClip(clipId: cid, atFrame: store.currentFrame)
                    }
                } label: {
                    actionLabel("Split", icon: "scissors", control: "split")
                        .font(.system(size: 11, weight: .medium))
                        .padding(.horizontal, 8)
                        .frame(height: 24)
                        .foregroundStyle(store.selectedClipId != nil ? StudioTheme.textPrimary : StudioTheme.textMuted)
                        .background(StudioTheme.bgElevated, in: RoundedRectangle(cornerRadius: 5))
                        .overlay(RoundedRectangle(cornerRadius: 5).stroke(StudioTheme.border, lineWidth: 0.75))
                }
                .buttonStyle(.plain)
                .disabled(store.selectedClipId == nil)
                .help("Split Selected Clip at Playhead (⌘K)").helpSpotlight("split")

                Button {
                    store.showAddTitleSheet = true
                } label: {
                    Label("+ Title", systemImage: "textformat")
                        .font(.system(size: 11, weight: .medium))
                        .padding(.horizontal, 8)
                        .frame(height: 24)
                        .foregroundStyle(StudioTheme.textPrimary)
                        .background(StudioTheme.bgElevated, in: RoundedRectangle(cornerRadius: 5))
                        .overlay(RoundedRectangle(cornerRadius: 5).stroke(StudioTheme.border, lineWidth: 0.75))
                }
                .buttonStyle(.plain)
                .help("Insert CoreText Vector Title Overlay at Playhead")
            }

            Spacer(minLength: 8)

            // Project names live in the tab strip above the editing tools.
            HStack(spacing: 6) {
                Button { store.showCuts() } label: {
                    Label("Cuts", systemImage: "rectangle.stack")
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(StudioTheme.studioCyan)
                }
                .buttonStyle(.plain)
                .help("Open Cuts to create, compare or merge alternate edits")
                Text("r\(store.project?.revision ?? 0)")
                    .font(.system(size: 10.5, weight: .bold, design: .monospaced))
                    .foregroundStyle(StudioTheme.timecodeGreen)
                    .padding(.horizontal, 7)
                    .frame(height: 22)
                    .background(StudioTheme.bgVoid, in: RoundedRectangle(cornerRadius: 4))
                    .overlay(RoundedRectangle(cornerRadius: 4).stroke(StudioTheme.studioCyan.opacity(0.45), lineWidth: 0.75))

                Menu {
                    ForEach(store.inspect?.branches ?? ["main"], id: \.self) { br in
                        Button {
                            store.switchBranch(br)
                        } label: {
                            HStack {
                                Text(CutName.display(br))
                                if br == store.activeBranch { Image(systemName: "checkmark") }
                            }
                        }
                    }
                    Divider()
                    Button("New Alternate Cut…") { store.showNewBranchSheet = true }
                } label: {
                    HStack(spacing: 4) {
                        Text(CutName.display(store.activeBranch))
                            .lineLimit(1).frame(maxWidth: 128)
                            .font(.system(size: 11, weight: .medium))
                    }
                    .padding(.horizontal, 8)
                    .frame(height: 24)
                    .background(StudioTheme.bgElevated, in: RoundedRectangle(cornerRadius: 5))
                    .overlay(RoundedRectangle(cornerRadius: 5).stroke(StudioTheme.border, lineWidth: 0.75))
                }
                .menuStyle(.borderlessButton)
                .frame(minWidth: 100, maxWidth: 148)
                .help("Current cut · " + CutName.display(store.activeBranch)).helpSpotlight("current-cut")
            }

            Spacer(minLength: 8)

            // 5. Undo + Import + Pair Agent + Export + Panel Toggles
            HStack(spacing: 6) {
                Button { store.undoLast() } label: {
                    Image(systemName: "arrow.uturn.backward")
                        .font(.system(size: 11, weight: .semibold))
                        .frame(width: 24, height: 24)
                }
                .buttonStyle(.plain)
                .foregroundStyle(store.history.isEmpty ? StudioTheme.textMuted : StudioTheme.textPrimary)
                .disabled(store.history.isEmpty)
                .help("Undo your last edit (⌘Z)")
                .accessibilityLabel("Undo your last edit").helpSpotlight("undo")

                toolbarDivider

                Button { store.importMediaPanel() } label: {
                    actionLabel("Import", icon: "square.and.arrow.down", control: "import")
                        .font(.system(size: 11, weight: .medium))
                        .padding(.horizontal, 8)
                        .frame(height: 24)
                        .background(StudioTheme.bgElevated, in: RoundedRectangle(cornerRadius: 5))
                        .overlay(RoundedRectangle(cornerRadius: 5).stroke(StudioTheme.border, lineWidth: 0.75))
                }
                .buttonStyle(.plain)
                .help("Import Media Files (⇧⌘I)").helpSpotlight("import")

                Button { store.showPairingSheet = true } label: {
                    actionLabel("Connect Agent", icon: "link", control: "connect")
                        .font(.system(size: 11, weight: .medium))
                        .padding(.horizontal, 8)
                        .frame(height: 24)
                        .background(StudioTheme.bgElevated, in: RoundedRectangle(cornerRadius: 5))
                        .overlay(RoundedRectangle(cornerRadius: 5).stroke(StudioTheme.border, lineWidth: 0.75))
                }
                .buttonStyle(.plain)
                .help("Connect Claude, Cursor or Codex and manage project access (MCP)").helpSpotlight("connect")

                Button { store.openExportSheet() } label: {
                    actionLabel("Export", icon: "square.and.arrow.up", control: "export")
                        .font(.system(size: 11, weight: .semibold))
                        .padding(.horizontal, 10)
                        .frame(height: 24)
                        .foregroundStyle(StudioTheme.bgVoid)
                        .background(StudioTheme.studioBlue, in: RoundedRectangle(cornerRadius: 5))
                }
                .buttonStyle(.plain)
                .help("Checked Master Export (⇧⌘E)").helpSpotlight("export")

                toolbarDivider

                Button {
                    withAnimation(.easeInOut(duration: 0.15)) { store.showLeftSidebar.toggle() }
                } label: {
                    Image(systemName: "sidebar.left")
                        .font(.system(size: 12))
                        .frame(width: 24, height: 24)
                        .foregroundStyle(store.showLeftSidebar ? StudioTheme.studioCyan : StudioTheme.textMuted)
                }
                .buttonStyle(.plain)
                .help("Toggle Media & Effects Sidebar")
                .accessibilityLabel("Media and effects sidebar")
                .accessibilityValue(store.showLeftSidebar ? "Shown" : "Hidden")

                Button {
                    withAnimation(.easeInOut(duration: 0.15)) { store.showRightSidebar.toggle() }
                } label: {
                    Image(systemName: "sidebar.right")
                        .font(.system(size: 12))
                        .frame(width: 24, height: 24)
                        .foregroundStyle(store.showRightSidebar ? StudioTheme.studioCyan : StudioTheme.textMuted)
                }
                .buttonStyle(.plain)
                .help("Toggle Inspector & Agent Review Sidebar")
                .accessibilityLabel("Inspector and agent review sidebar")
                .accessibilityValue(store.showRightSidebar ? "Shown" : "Hidden")
            }
        }
        .padding(.trailing, 12)
        .frame(height: 42)
        .background(StudioTheme.bgHeader)
        .overlay(alignment: .bottom) {
            Rectangle().fill(StudioTheme.border).frame(height: 1)
        }
    }

    private var toolbarDivider: some View {
        Rectangle()
            .fill(StudioTheme.border)
            .frame(width: 1, height: 20)
    }
}
