import SwiftUI

struct ProjectWorkspaceView: View {
    @State private var guide: GuidedHelp?
    @Bindable var workspace: StudioWorkspace

    private var guideBar: HelpGuideBar? {
        guard let guide, !workspace.showingHelp, let store = workspace.active else { return nil }
        let away = !guide.isShowing(in: store)
        return HelpGuideBar(guide: guide,
                            preparation: away ? "Return to \(guide.panel) to follow this step." : guide.preparation(in: store),
                            observation: guide.step.checks == nil || store.playing ? nil : store.sequence.flatMap {
                                guide.playbackCheck(in: $0, frame: store.currentFrame)
                            },
                            move: { offset in
                                self.guide?.move(by: offset)
                                if let next = self.guide, next.panel != guide.panel || !next.isShowing(in: store) {
                                    AskStudioModel.reveal(next.panel, in: store)
                                }
                            },
                            back: { workspace.showingHelp = true }, done: { self.guide = nil },
                            showPanel: away ? { AskStudioModel.reveal(guide.panel, in: store) } : nil)
    }

    private var spotlight: String? {
        guard !workspace.showingHelp, let guide, let store = workspace.active, guide.isShowing(in: store) else { return nil }
        return guide.spotlight(in: store)
    }

    var body: some View {
        VStack(spacing: 0) {
            if !workspace.tabs.isEmpty {
                ProjectTabs(workspace: workspace)
            }
            if let message = workspace.message {
                HStack {
                    Image(systemName: "exclamationmark.triangle").foregroundStyle(StudioTheme.pendingAmber)
                    Text(message).lineLimit(3)
                    Spacer()
                    Button { workspace.message = nil } label: { Image(systemName: "xmark") }
                        .buttonStyle(.plain).accessibilityLabel("Dismiss message")
                }
                .padding(10).background(StudioTheme.dangerRed.opacity(0.2))
            }
            if let store = workspace.active {
                StudioRootView(store: store, guideBar: guideBar)
                    .id(ObjectIdentifier(store))
                    .onChange(of: store.activeBranch) { workspace.rememberCut() }
            } else {
                RecentProjectsView(workspace: workspace)
            }
        }
        .background(StudioTheme.bgVoid)
        .environment(\.helpSpot, spotlight)
        .sheet(isPresented: $workspace.showingHelp) {
            AskStudioView(store: workspace.active, resuming: guide) { next in guide = next }
                .onAppear { guide = nil }
        }
        .onChange(of: workspace.active?.showSettingsSheet) { _, open in
            if open == true { guide?.didOpenSheet("settings") }
        }
        .onChange(of: workspace.active?.showExportSheet) { _, open in
            if open == true { guide?.didOpenSheet("export") }
        }
        .onChange(of: workspace.active?.showPairingSheet) { _, open in
            // Help stays out of every live permission decision.
            if open == true, workspace.active?.agentRequests.isEmpty == true {
                guide?.didOpenSheet("connect")
            }
        }
        .onChange(of: workspace.active?.showShaderSheet) { _, open in
            if open == true { guide?.didOpenSheet("shaders") }
        }
        .onChange(of: workspace.active?.workspaceMode) { _, mode in
            if (guide?.panel == "Color" && mode != .color)
                || (guide?.target.control == "edit-mode" && mode == .edit) {
                guide = nil
            }
        }
        .onChange(of: workspace.active?.selfID) { guide = nil; workspace.showingHelp = false }
        .onChange(of: workspace.active?.activeBranch) { guide = nil; workspace.showingHelp = false }
    }
}

private struct ProjectTabs: View {
    @Bindable var workspace: StudioWorkspace

    var body: some View {
        HStack(spacing: 10) {
            Color.clear.frame(width: 62)
            Button { workspace.select(nil) } label: {
                Label("Projects", systemImage: "square.grid.2x2")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(workspace.active == nil ? StudioTheme.studioCyan : StudioTheme.textSecondary)
                    .frame(height: 30).contentShape(Rectangle())
            }
            .help("Recent Projects")
            ScrollViewReader { reader in
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 3) {
                        ForEach(workspace.tabs, id: \.selfID) { tab in
                            projectTab(tab).id(tab.selfID)
                        }
                        Button { workspace.newPanel() } label: {
                            Image(systemName: "plus").frame(width: 30, height: 30).contentShape(Rectangle())
                        }.help("New Project (⌘N)").accessibilityLabel("New Project").helpSpotlight("project-new")
                    }
                }
                .onChange(of: workspace.active?.selfID, initial: true) { _, value in
                    if let value { reader.scrollTo(value) }
                }
            }
            Button { workspace.openPanel() } label: { Label("Open…", systemImage: "folder") }
                .help("Open Project (⌘O)").accessibilityLabel("Open Project").helpSpotlight("project-open")
            if let store = workspace.active {
                Divider().frame(height: 17)
                Button { store.openProjectSettings() } label: {
                    Label("Project Settings", systemImage: "gearshape")
                }.helpSpotlight("settings")
                Button { workspace.showingHelp = true } label: {
                    Label("Ask Studio", systemImage: "questionmark.circle")
                }.help("Ask Studio (⌘J)")
            }
        }
        .font(.system(size: 11, weight: .medium))
        .buttonStyle(.plain)
        .foregroundStyle(StudioTheme.textSecondary)
        .padding(.horizontal, 11)
        .frame(height: 39)
        .background(StudioTheme.bgVoid)
        .helpSpotlight("project-tabs")
    }

    private func projectTab(_ tab: StudioStore) -> some View {
        let selected = workspace.active === tab
        let name = tab.project?.name ?? "Untitled"
        let repeated = workspace.tabs.contains { $0 !== tab && $0.project?.name == name }
        let url = URL(fileURLWithPath: tab.projectDir)
        return HStack(spacing: 0) {
            Button { workspace.select(tab) } label: {
                HStack(spacing: 7) {
                    Image(systemName: "film")
                        .foregroundStyle(selected ? StudioTheme.studioCyan : StudioTheme.textSecondary)
                    VStack(alignment: .leading, spacing: 0) {
                        Text(name).lineLimit(1).truncationMode(.middle)
                        if repeated {
                            Text(url.deletingLastPathComponent().lastPathComponent + "/" + url.lastPathComponent)
                                .font(.system(size: 9)).lineLimit(1).truncationMode(.middle)
                                .foregroundStyle(StudioTheme.textSecondary)
                        }
                    }
                }
                .padding(.leading, 11)
                .frame(minWidth: 95, maxWidth: 200, minHeight: 31, alignment: .leading)
                .contentShape(Rectangle())
            }
            .accessibilityValue(selected ? "Active project" : "Open project")
            .help(tab.projectDir + " · " + CutName.display(tab.activeBranch))
            Button { workspace.close(tab) } label: {
                Image(systemName: "xmark").font(.system(size: 9, weight: .medium))
                    .frame(width: 28, height: 28).contentShape(Rectangle())
            }
            .accessibilityLabel("Close \(name)").help("Close \(name)")
        }
        .foregroundStyle(selected ? StudioTheme.textPrimary : StudioTheme.textSecondary)
        .background(selected ? StudioTheme.bgHeader : StudioTheme.bgPanel, in: RoundedRectangle(cornerRadius: 5))
        .overlay(alignment: .bottom) {
            if selected { Rectangle().fill(StudioTheme.studioCyan).frame(height: 2).padding(.horizontal, 3) }
        }
    }
}

private extension StudioStore {
    var selfID: ObjectIdentifier { ObjectIdentifier(self) }
}

private struct RecentProjectsView: View {
    @Bindable var workspace: StudioWorkspace

    var body: some View {
        HStack(spacing: 0) {
            VStack(spacing: 0) {
                ZStack {
                    Canvas { ctx, size in
                        ctx.scaleBy(x: size.width / 640, y: size.width / 640)
                        AboutFilm.draw(in: &ctx, seconds: 1.5)
                    }.frame(width: 360, height: 157).accessibilityHidden(true)
                    Image(nsImage: AboutStudio.icon).resizable().interpolation(.high)
                        .frame(width: 128, height: 128)
                        .shadow(color: .black.opacity(0.5), radius: 12, y: 7)
                        .accessibilityHidden(true)
                }
                .padding(.top, 26)
                Text("OVP Studio").font(.system(size: 31, weight: .bold)).tracking(-1)
                    .foregroundStyle(.white)
                VStack(spacing: 9) {
                    action("New Project", "plus", primary: true) { workspace.newPanel() }
                    action("Open Project", "folder") { workspace.openPanel() }
                    action("Open Demo", "play.rectangle") { workspace.openDemo() }
                    action("Ask Studio", "questionmark.circle") { workspace.showingHelp = true }
                }.padding(.horizontal, 43).padding(.top, 18)
                Spacer()
                Button("About OVP Studio") { AboutStudioPanel.shared.present() }
                    .font(.system(size: 11)).foregroundStyle(.white.opacity(0.68))
                    .padding(.bottom, 28)
            }
            .frame(width: 360)
            .background(LinearGradient(colors: [Color(red: 0.028, green: 0.035, blue: 0.074),
                                                Color(red: 0.067, green: 0.078, blue: 0.125)],
                                       startPoint: .top, endPoint: .bottom))
            VStack(spacing: 0) {
                HStack {
                    Text("Recent Projects").font(.system(size: 21, weight: .semibold)).tracking(-0.45)
                    Spacer()
                    if !workspace.recent.isEmpty {
                        Button("Clear List") { workspace.clearRecent() }
                            .font(.system(size: 11, weight: .medium)).foregroundStyle(StudioTheme.textSecondary)
                            .help("Remove recent entries without deleting project files")
                    }
                }.padding(.top, 31).padding(.bottom, 17)
                Divider()
                if workspace.recent.isEmpty {
                    VStack(spacing: 12) {
                        Image(systemName: "film.stack")
                            .font(.system(size: 32, weight: .light))
                            .foregroundStyle(StudioTheme.studioCyan).padding(.bottom, 4)
                        Text("No recent projects").font(.system(size: 16, weight: .semibold))
                        Text("Create a project or open an existing one.\nYou’ll find it here next time.")
                            .font(.system(size: 13)).lineSpacing(3).multilineTextAlignment(.center)
                            .foregroundStyle(StudioTheme.textSecondary)
                    }.frame(maxWidth: .infinity, maxHeight: .infinity)
                } else {
                    ScrollView {
                        LazyVStack(spacing: 0) {
                            ForEach(workspace.recent) { item in
                                recentRow(item)
                                Divider()
                            }
                        }
                    }
                }
            }
            .padding(.horizontal, 32).padding(.bottom, 18)
            .frame(width: 550)
            .background(StudioTheme.bgPanel)
        }
        .buttonStyle(.plain)
        .foregroundStyle(StudioTheme.textPrimary)
        .frame(height: 488)
        .clipShape(RoundedRectangle(cornerRadius: 16))
        .overlay(RoundedRectangle(cornerRadius: 16).stroke(StudioTheme.border))
        .shadow(color: .black.opacity(0.24), radius: 30, y: 16)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(StudioTheme.bgVoid)
    }

    private func action(_ title: String, _ icon: String, primary: Bool = false,
                        perform: @escaping () -> Void) -> some View {
        Button(action: perform) {
            HStack(spacing: 12) {
                Image(systemName: icon).frame(width: 18)
                Text(title)
                Spacer()
                Image(systemName: "chevron.right").font(.system(size: 10, weight: .semibold)).opacity(0.6)
            }
            .font(.system(size: 13, weight: .semibold))
            .foregroundStyle(primary ? Color.black : .white)
            .padding(.horizontal, 16).frame(height: 42)
            .background(primary ? Color(red: 0.15, green: 0.88, blue: 0.72) : Color.white.opacity(0.09),
                        in: RoundedRectangle(cornerRadius: 8))
            .contentShape(Rectangle())
        }
    }

    private func recentRow(_ item: RecentProject) -> some View {
        HStack(spacing: 12) {
            Button { workspace.open(URL(fileURLWithPath: item.path)) } label: {
                HStack(spacing: 13) {
                    Image(systemName: "film")
                        .font(.system(size: 16)).frame(width: 38, height: 38)
                        .foregroundStyle(StudioTheme.studioCyan)
                        .background(StudioTheme.studioCyan.opacity(0.1), in: RoundedRectangle(cornerRadius: 8))
                    VStack(alignment: .leading, spacing: 4) {
                        Text(item.name).font(.system(size: 13, weight: .semibold)).lineLimit(1)
                        Text((item.path as NSString).abbreviatingWithTildeInPath).lineLimit(1).truncationMode(.middle)
                            .font(.system(size: 11)).foregroundStyle(StudioTheme.textSecondary)
                    }
                    Spacer()
                    Text(CutName.display(item.cut)).font(.system(size: 11, weight: .medium))
                        .foregroundStyle(StudioTheme.textSecondary).lineLimit(1).frame(maxWidth: 112, alignment: .trailing)
                }.frame(height: 65).contentShape(Rectangle())
            }.help(item.path)
            Button { workspace.forget(item) } label: {
                Image(systemName: "xmark").font(.system(size: 10)).frame(width: 24, height: 24)
                    .foregroundStyle(StudioTheme.textSecondary).contentShape(Rectangle())
            }
            .help("Remove from Recent Projects").accessibilityLabel("Remove \(item.name) from Recent Projects")
        }
    }
}
