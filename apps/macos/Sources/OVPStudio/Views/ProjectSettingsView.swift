import SwiftUI

struct ProjectFormatFields: View {
    @Bindable var draft: ProjectFormatDraft

    var body: some View {
        let value = draft.value
        let size = ProjectFormat.sizes.firstIndex { $0.1 == value.width && $0.2 == value.height }
        let rates = ProjectFormat.rates.contains(draft.fps) ? ProjectFormat.rates : [draft.fps] + ProjectFormat.rates
        Grid(alignment: .leading, horizontalSpacing: 16, verticalSpacing: 12) {
            GridRow {
                Text("Resolution")
                Menu {
                    ForEach(ProjectFormat.sizes.indices, id: \.self) { index in
                        let preset = ProjectFormat.sizes[index]
                        Button("\(preset.0) · \(String(preset.1)) × \(String(preset.2))") {
                            draft.width = String(preset.1)
                            draft.height = String(preset.2)
                        }
                    }
                } label: {
                    Text(size.map { ProjectFormat.sizes[$0].0 } ?? "Custom")
                }
                .accessibilityLabel("Resolution preset").helpSpotlight("format-size")
            }
            GridRow {
                Text("Canvas size")
                HStack {
                    TextField("Width", text: $draft.width).accessibilityLabel("Width in pixels")
                    Text("×")
                    TextField("Height", text: $draft.height).accessibilityLabel("Height in pixels")
                    Text("px").foregroundStyle(.secondary)
                    Button {
                        (draft.width, draft.height) = (draft.height, draft.width)
                    } label: { Image(systemName: "arrow.left.arrow.right") }
                        .accessibilityLabel("Swap width and height").help("Swap width and height")
                }.textFieldStyle(.roundedBorder).helpSpotlight("format-canvas")
            }
            GridRow {
                Text("Frame rate")
                Picker("Frame rate", selection: $draft.fps) {
                    ForEach(rates, id: \.self) { rate in
                        let label = rate.d == 1 ? "\(rate.n) fps" : "\(rate.fpsString) fps  (\(String(rate.n))/\(String(rate.d)))"
                        Text(label).tag(rate)
                    }
                }.labelsHidden().helpSpotlight("format-rate")
            }
        }
        .font(.system(size: 13))
    }
}

struct ProjectSettingsView: View {
    @Bindable var store: StudioStore
    @State private var draft: ProjectFormatDraft
    @State private var error: String?
    @Environment(\.dismiss) private var dismiss
    @State private var revision: Int64
    @State private var original: ProjectFormat

    let guideBar: HelpGuideBar?

    init(store: StudioStore, guideBar: HelpGuideBar? = nil) {
        self.guideBar = guideBar
        self.store = store
        _revision = State(initialValue: store.project?.revision ?? -1)
        let current = store.sequence.map(ProjectFormat.init) ?? ProjectFormat()
        _original = State(initialValue: current)
        _draft = State(initialValue: ProjectFormatDraft(current))
    }

    var body: some View {
        let format = draft.value
        let conform = store.sequence?.containsEdits == true && format.fps != original.fps
        let blocked = store.project?.revision == revision ? store.projectFormatRestriction
            : "This cut changed. Reopen Project Settings to use the latest edit."
        VStack(alignment: .leading, spacing: 16) {
            Text("Project Settings").font(.title2.bold())
            Text((store.project?.name ?? "") + "  /  " + CutName.display(store.activeBranch))
                .font(.callout).foregroundStyle(StudioTheme.studioCyan).lineLimit(2)
            Divider()
            if let guideBar { guideBar.card(inSheet: true, prerequisite: blocked) }
            ProjectFormatFields(draft: draft).disabled(blocked != nil)
            if format.valid && !format.supportsH264 {
                Text(ProjectFormat.h264Advice).font(.callout).foregroundStyle(StudioTheme.pendingAmber)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Text("Audio · 48 kHz     /     \(store.project?.blendSpace == "linear" ? "Linear" : "Display") blending")
                .font(.callout).foregroundStyle(StudioTheme.textSecondary)
            if let warning = blocked ?? error ?? (format.valid ? nil : ProjectFormat.invalidMessage) {
                Text(warning).foregroundStyle(StudioTheme.dangerRed).fixedSize(horizontal: false, vertical: true)
            } else if conform {
                Text("Studio will move picture edits, markers and keyframes to the nearest frame. Audio stays at the same sample positions. If an edit won’t fit, nothing changes.")
                    .foregroundStyle(StudioTheme.pendingAmber).fixedSize(horizontal: false, vertical: true)
            } else {
                Text("Changes apply to this cut. Source files and other cuts stay untouched.")
                    .foregroundStyle(StudioTheme.textSecondary).fixedSize(horizontal: false, vertical: true)
            }
            Divider()
            HStack {
                Button("Show in Finder") { NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: store.projectDir)]) }
                Spacer()
                Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction)
                Button(conform ? "Conform & Apply" : "Apply Settings") {
                    if store.applyProjectFormat(format, revision: revision) { dismiss() }
                    else { error = store.errorMessage; store.errorMessage = nil }
                }
                .disabled(!format.valid || blocked != nil || format == original)
                .keyboardShortcut(.defaultAction)
                .helpSpotlight("format-apply")
            }
        }
        .padding(24).frame(width: guideBar == nil ? 455 : 520)
        .background(StudioTheme.bgPanel)
        .onChange(of: draft.value) { error = nil }
    }
}
