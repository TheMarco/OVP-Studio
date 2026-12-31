import SwiftUI

@MainActor
struct AskStudioView: View {
    let store: StudioStore?
    @State private var session: AskStudioModel
    @FocusState private var writing: Bool
    @Environment(\.dismiss) private var dismiss
    private var context: HelpContext { HelpContext(store) }

    init(store: StudioStore?, model: AskStudioModel? = nil) {
        self.store = store
        _session = State(initialValue: model ?? AskStudioModel())
    }

    var body: some View {
        VStack(spacing: 0) {
            header
            Divider()
            if session.setup, let info = session.info {
                ScrollView { modelSetup(info).padding(24) }
            } else {
                conversation
            }
            if let problem = session.problem {
                Text(problem).foregroundStyle(StudioTheme.pendingAmber)
                    .frame(maxWidth: .infinity, alignment: .leading).padding(12)
            }
            if let busy = session.busy { progress(busy) }
            Divider()
            footer
        }
        .frame(width: 600, height: 590)
        .foregroundStyle(StudioTheme.textPrimary)
        .background(StudioTheme.bgPanel)
        .interactiveDismissDisabled(session.busy != nil)
        .task {
            if !session.setup { writing = true }
            await session.load()
        }
        .onChange(of: session.setup) { if !session.setup { writing = true } }
        .onChange(of: session.busy) { if session.busy == nil && !session.setup { writing = true } }
        .onDisappear { session.close() }
    }

    private var header: some View {
        HStack(spacing: 14) {
            Text("Ask Studio").font(.system(size: 16, weight: .semibold))
            Spacer()
            if !session.setup {
                Button(session.useModel ? "LFM3 · On device" : "Local model") { session.toggleSetup() }
                    .foregroundStyle(StudioTheme.studioCyan)
                    .disabled(session.busy != nil || session.info == nil)
            }
            Button("Manual ↗") {
                let url = Bundle.main.url(forResource: "Studio-Help", withExtension: "html")
                    ?? URL(string: "https://themarco.github.io/OVP-Studio/manual/")!
                NSWorkspace.shared.open(url)
            }
            if session.busy == nil {
                Button { dismiss() } label: { Image(systemName: "xmark").frame(width: 20, height: 20) }
                    .accessibilityLabel("Close help").keyboardShortcut(.cancelAction)
            }
        }
        .buttonStyle(.plain)
        .padding(.horizontal, 20).frame(height: 56)
    }

    private var conversation: some View {
        ScrollViewReader { reader in
            ScrollView {
                VStack(alignment: .leading, spacing: 20) {
                    if session.turns.isEmpty && session.pending.isEmpty { welcome }
                    ForEach(session.turns) { turn in
                        let current = session.turns.last?.id == turn.id && turn.context == context && session.busy == nil
                        VStack(alignment: .leading, spacing: 14) {
                            question(turn.text)
                            HelpReply(answer: turn.answer, current: current) { panel in
                                if let store, AskStudioModel.reveal(panel, in: store) { dismiss() }
                            }
                        }.id(turn.id)
                    }
                    if !session.pending.isEmpty { question(session.pending).id("pending") }
                }
                .frame(maxWidth: .infinity, alignment: .leading).padding(24)
            }
            .onChange(of: session.turns.last?.id) {
                if let id = session.turns.last?.id { reader.scrollTo(id, anchor: .top) }
            }
            .onChange(of: session.pending) {
                if !session.pending.isEmpty { reader.scrollTo("pending", anchor: .bottom) }
            }
        }
    }

    private func question(_ text: String) -> some View {
        Text(verbatim: text).textSelection(.enabled)
            .padding(.vertical, 10).padding(.horizontal, 14)
            .background(StudioTheme.studioCyan.opacity(0.11), in: RoundedRectangle(cornerRadius: 12))
            .frame(maxWidth: .infinity, alignment: .trailing)
    }

    private var welcome: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("OFFLINE HELP · READ ONLY").font(.caption.weight(.semibold)).tracking(0.8)
                .foregroundStyle(StudioTheme.studioCyan)
            Text("What are you working on?").font(.system(size: 24, weight: .semibold))
            Text("Ask about a tool or describe an edit. Every answer links back to the Studio manual.")
                .foregroundStyle(StudioTheme.textSecondary).padding(.bottom, 10)
            ForEach(context.suggestions, id: \.self) { prompt in
                Button { submit(prompt) } label: {
                    HStack {
                        Text(prompt).multilineTextAlignment(.leading)
                        Spacer()
                        Image(systemName: "arrow.up.right").foregroundStyle(StudioTheme.studioCyan)
                    }
                    .padding(12)
                    .background(StudioTheme.bgElevated, in: RoundedRectangle(cornerRadius: 8))
                    .overlay(RoundedRectangle(cornerRadius: 8).stroke(StudioTheme.border))
                    .contentShape(Rectangle())
                }.buttonStyle(.plain)
            }
            if let status = session.info?.status, !status.installed && status.unavailable == nil {
                Button("Set up optional on-device help with LFM3") { session.toggleSetup() }
                    .buttonStyle(.plain).foregroundStyle(StudioTheme.textSecondary).padding(.top, 5)
            }
        }
        .frame(maxWidth: 470, alignment: .leading).padding(.top, 15)
        .frame(maxWidth: .infinity)
    }

    private func submit(_ prompt: String) {
        let snapshot = context
        Task { await session.ask(prompt, context: snapshot) }
    }

    private var footer: some View {
        VStack(alignment: .leading, spacing: 8) {
            if session.setup {
                Button("Back to chat") { session.toggleSetup() }
            } else {
                HStack(spacing: 12) {
                    TextField(session.turns.isEmpty ? "How do I…" : "Ask a follow-up…", text: $session.text)
                        .accessibilityLabel("Ask a question")
                        .textFieldStyle(.plain).focused($writing).onSubmit { submit(session.text) }
                        .padding(10).background(StudioTheme.bgVoid, in: RoundedRectangle(cornerRadius: 7))
                        .overlay(RoundedRectangle(cornerRadius: 7).stroke(writing ? StudioTheme.studioCyan : StudioTheme.border))
                    Button("Ask") { submit(session.text) }
                        .buttonStyle(.borderedProminent).controlSize(.large)
                        .disabled(session.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
                HStack {
                    Text("Local to this device · Chat clears when closed")
                    Spacer()
                    if !session.turns.isEmpty {
                        Button("Clear chat") { session.clear(); writing = true }.buttonStyle(.plain)
                    }
                }.font(.caption).foregroundStyle(StudioTheme.textSecondary)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 20).padding(.vertical, 14).background(StudioTheme.bgElevated)
        .disabled(session.busy != nil)
    }

    private func progress(_ busy: String) -> some View {
        let work = session.info?.status.work
        let stage = work?.stage ?? busy
        let label = ["download": "Downloading model", "verify": "Verifying model",
                     "answer": "Choosing a passage", "remove": "Removing model",
                     "install": "Starting download", "ask": "Searching manual"][stage]
        return HStack(spacing: 12) {
            Text(session.stopping ? "Stopping…" : (label ?? "Working…"))
            Spacer()
            if let work, work.stage != "answer", let model = session.info?.model {
                ProgressView(value: Double(work.bytes), total: Double(model.bytes))
                    .frame(width: 175).accessibilityLabel(label ?? "Progress")
            } else {
                ProgressView().controlSize(.small)
            }
            if busy != "remove" {
                Button("Cancel") { session.stop() }.keyboardShortcut(.cancelAction).disabled(session.stopping)
            }
        }.padding(12).background(StudioTheme.bgHeader)
    }

    private func modelSetup(_ info: HelpInfo) -> some View {
        let size = String(format: "%.2f GB", Double(info.model.bytes) / 1e9)
        return VStack(alignment: .leading, spacing: 14) {
            Text("OPTIONAL · \(size)").font(.caption.weight(.semibold)).tracking(0.8).foregroundStyle(StudioTheme.studioCyan)
            Text(info.model.name).font(.title2.weight(.semibold))
            Text("Use the model to pick relevant passages from the built-in manual. Questions stay on this device. The manual works without the model.")
            if let message = info.status.unavailable {
                Text(message).foregroundStyle(StudioTheme.pendingAmber)
            }
            if info.status.installed {
                Toggle("Use LFM3 for this chat", isOn: Binding(
                    get: { session.useModel }, set: { session.manualOnly = !$0 }))
                    .disabled(info.status.unavailable != nil)
                Text("Installed on this computer. Removing the model keeps the manual and your projects.")
            } else {
                Text("Download directly from \(info.model.licensor) on Hugging Face. Only the download needs a connection.")
            }
            Text(info.model.summary).foregroundStyle(StudioTheme.textSecondary).textSelection(.enabled)
            DisclosureGroup(info.model.license + " · Full terms") {
                Text(verbatim: info.licenseText).font(.body).textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading).padding(10)
                    .background(StudioTheme.bgCanvas)
            }
            if info.status.incomplete {
                Text("An interrupted download is on disk. A new download starts from the beginning.")
            }
            if !info.status.installed && info.status.unavailable == nil {
                Toggle("I have read and accept the \(info.model.license) and am eligible to use this model.",
                       isOn: $session.accepted)
                Button("Download model · \(size)") { Task { await session.install() } }
                    .buttonStyle(.borderedProminent).disabled(!session.accepted)
            }
            if info.status.installed || info.status.incomplete {
                HStack {
                    if session.confirmRemoval {
                        Button("Keep files") { session.confirmRemoval = false }
                        Button("Confirm removal", role: .destructive) { Task { await session.remove() } }
                    } else {
                        Button(info.status.installed ? "Remove model…" : "Clear partial download…") { session.confirmRemoval = true }
                    }
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .fixedSize(horizontal: false, vertical: true)
        .disabled(session.busy != nil)
    }
}

private struct HelpReply: View {
    let answer: HelpAnswer
    let current: Bool
    let reveal: (String) -> Void
    @State private var scope: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 11) {
            if let notice = answer.notice { Text(notice).foregroundStyle(StudioTheme.textSecondary) }
            if let source = answer.source {
                Text(answer.mode == "local" ? "LFM3 · LOCAL SELECTION" : "STUDIO MANUAL")
                    .font(.caption.weight(.semibold)).tracking(0.7).foregroundStyle(StudioTheme.studioCyan)
                Text(source.title).font(.title2.weight(.semibold))
                if current, let hint = answer.hint { Text(hint).foregroundStyle(StudioTheme.studioCyan) }
                ForEach(Array(answer.excerpts.enumerated()), id: \.offset) { index, line in
                    Text(verbatim: line).textSelection(.enabled).lineSpacing(3)
                        .padding(.leading, index == answer.highlight ? 12 : 0)
                        .overlay(alignment: .leading) {
                            if index == answer.highlight { Rectangle().fill(StudioTheme.studioCyan).frame(width: 2) }
                        }
                }
                if !answer.scopes.isEmpty {
                    Text("Which instructions do you want to see?").foregroundStyle(StudioTheme.textSecondary)
                    ForEach(answer.scopes, id: \.label) { choice in
                        DisclosureGroup(choice.label, isExpanded: Binding(
                            get: { scope == choice.label },
                            set: { if $0 { scope = choice.label } else if scope == choice.label { scope = nil } }
                        )) {
                            Text(verbatim: choice.instructions).textSelection(.enabled)
                                .frame(maxWidth: .infinity, alignment: .leading).padding(.vertical, 6)
                        }
                    }
                }
                if current, let panel = answer.panel {
                    Button("Open \(panel == "Captions" ? "CC" : panel) ↗") { reveal(panel) }
                }
                citation(source, primary: true)
                ForEach(answer.related) { topic in citation(topic, primary: false) }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func citation(_ topic: HelpAnswer.Topic, primary: Bool) -> some View {
        VStack(alignment: .leading) {
            Divider()
            DisclosureGroup((primary ? "Source · " : "Related · ") + topic.title) {
                VStack(alignment: .leading, spacing: 9) {
                    if topic.chapter != topic.title { Text(topic.chapter).font(.caption) }
                    ForEach(Array(topic.passages.enumerated()), id: \.offset) { _, line in
                        Text(verbatim: line).textSelection(.enabled).lineSpacing(2)
                    }
                }.padding(.vertical, 7)
            }
        }
    }
}
