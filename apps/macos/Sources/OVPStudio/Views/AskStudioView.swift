#if canImport(NeuralHub)
import NeuralHub
#endif
import SwiftUI

@MainActor
struct AskStudioView: View {
    let store: StudioStore?
    let onGuide: ((GuidedHelp) -> Void)?
    @State private var session: AskStudioModel
    @FocusState private var writing: Bool
    @State private var browsing = false
    @Environment(\.dismiss) private var dismiss
    private var context: HelpContext { HelpContext(store) }

    init(store: StudioStore?, model: AskStudioModel? = nil, resuming: GuidedHelp? = nil,
         onGuide: ((GuidedHelp) -> Void)? = nil) {
        self.onGuide = onGuide
        self.store = store
        _session = State(initialValue: model ?? AskStudioModel(resuming: resuming))
    }

    var body: some View {
        VStack(spacing: 0) {
            header
            Divider()
            if session.setup {
                #if canImport(NeuralHub)
                ScrollView {
                    LocalHelpControls(session.local, editor: "OVP Studio").padding(24)
                }
                #endif
            } else if browsing, let info = session.info {
                LessonBrowser(lessons: info.lessons, glossary: info.glossary, projectOpen: context.projectOpen) { question in
                    browsing = false
                    submit(question)
                }
            } else {
                if let guide = pinned, let store, let onGuide {
                    HStack(spacing: 12) {
                        Image(systemName: "scope").foregroundStyle(StudioTheme.studioCyan)
                        VStack(alignment: .leading, spacing: 3) {
                            Text(guide.step.label).fontWeight(.semibold)
                            Text(guide.preparation(in: store) ?? guide.step.instruction)
                                .font(.callout).foregroundStyle(StudioTheme.textSecondary)
                                .fixedSize(horizontal: false, vertical: true)
                            if guide.target.lesson != nil {
                                LazyVGrid(columns: [GridItem(.adaptive(minimum: 128), alignment: .leading)], spacing: 5) {
                                    ForEach(["Where is it?", "Why this step?", "That didn’t work", "What’s next?"], id: \.self) { prompt in
                                        Button(prompt) { submit(prompt, aboutGuide: true) }
                                    }
                                }
                                .buttonStyle(.link).controlSize(.small)
                                .padding(.top, 3).disabled(session.busy != nil)
                            }
                        }
                        Spacer()
                        Button("Resume guide") {
                            guard AskStudioModel.reveal(guide.panel, in: store) else { return }
                            onGuide(guide)
                            dismiss()
                        }
                        .disabled(session.busy != nil).fixedSize()
                    }
                    .padding(.vertical, 10).padding(.horizontal, 20)
                    .background(StudioTheme.bgHeader)
                }
                conversation
            }
            if let problem = session.problem {
                Text(problem).foregroundStyle(StudioTheme.pendingAmber)
                    .frame(maxWidth: .infinity, alignment: .leading).padding(12)
            }
            if session.busy != nil { ProgressView("Searching the manual…").controlSize(.small).padding(8) }
            #if canImport(NeuralHub)
            if session.local.choosing {
                HStack {
                    ProgressView().controlSize(.small)
                    Text("Finding the best step on this Mac…")
                    Spacer()
                    Button("Stop") { session.stop() }
                }.padding(.horizontal, 20).padding(.vertical, 8)
            }
            #endif
            Divider()
            footer
        }
        .frame(width: 600, height: 610)
        .foregroundStyle(StudioTheme.textPrimary)
        .background(StudioTheme.bgPanel)
        .interactiveDismissDisabled(session.busy != nil)
        .task {
            if !session.setup { writing = true }
            await session.load()
        }
        .onChange(of: browsing) { _, open in writing = !open }
        .onChange(of: session.setup) { if !session.setup { writing = true } }
        .onChange(of: session.busy) { if session.busy == nil && !session.setup { writing = true } }
        #if canImport(NeuralHub)
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
            Task { await session.local.refresh() }
        }
        #endif
        .onChange(of: context) { session.stop() }
        .onChange(of: store?.project?.projectId) { session.clear() }
        .onChange(of: store?.activeBranch) { session.clear() }
        .onDisappear { session.close() }
    }

    private var header: some View {
        HStack(spacing: 14) {
            Text("Ask Studio").font(.system(size: 16, weight: .semibold))
            Spacer()
            if !session.setup {
                Button {
                    browsing.toggle()
                } label: {
                    Label(browsing ? "Back to chat" : "Guides", systemImage: browsing ? "arrow.left" : "list.bullet.rectangle")
                }
                .disabled(session.busy != nil || session.info?.lessons.isEmpty != false)
                .help("Browse step-by-step guides")
            }
            #if canImport(NeuralHub)
            if !session.setup && !browsing {
                Button(session.local.title) { session.toggleSetup() }
                    .foregroundStyle(StudioTheme.studioCyan)
                    .disabled(session.busy != nil || session.info == nil)
            }
            #endif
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
                        let latest = session.turns.last?.id == turn.id && session.busy == nil
                        VStack(alignment: .leading, spacing: 14) {
                            question(turn.text)
                            HelpReply(answer: turn.answer, current: latest && turn.context == context
                                      && turn.answer.applies(to: pinned?.preparation(in: store)),
                                      canGuide: latest && onGuide != nil && context.projectOpen, guide: { target in
                                guard let onGuide, let store,
                                      AskStudioModel.reveal(target.panel, in: store) else { return }
                                onGuide(GuidedHelp(target: target, chat: session))
                                dismiss()
                            }) { panel in
                                if let store, AskStudioModel.reveal(panel, in: store) { dismiss() }
                            }
                        }.id(turn.id)
                    }
                    if !session.pending.isEmpty { question(session.pending).id("pending") }
                    #if canImport(NeuralHub)
                    if session.local.invite, !session.inviteDismissed,
                       session.busy == nil, session.turns.count <= 1 {
                        invitation
                    }
                    #endif
                }
                .frame(maxWidth: .infinity, alignment: .leading).padding(24)
            }
            .onAppear {
                if let id = session.turns.last?.id { reader.scrollTo(id, anchor: .top) }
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
            Text("What would you like to make?").font(.system(size: 24, weight: .semibold))
            Text("Describe what you want to do or browse Guides. Choose Show me in a project to follow along at each control.")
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
        }
        .frame(maxWidth: 470, alignment: .leading)
        .frame(maxWidth: .infinity)
    }

    private var invitation: some View {
        return VStack(alignment: .leading, spacing: 7) {
            Text("Let AI help find the right step").font(.body.weight(.semibold))
            Text("Neural Hub can highlight a relevant step in longer answers. Your question stays on this Mac.")
                .foregroundStyle(StudioTheme.textSecondary)
            HStack(spacing: 15) {
                Button("Explore local AI…") { session.toggleSetup() }
                Button("Maybe later") { session.inviteDismissed = true }
                    .buttonStyle(.plain).foregroundStyle(StudioTheme.textSecondary)
            }.padding(.top, 5)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(15)
        .background(StudioTheme.studioCyan.opacity(0.075), in: RoundedRectangle(cornerRadius: 10))
        .overlay(RoundedRectangle(cornerRadius: 10).stroke(StudioTheme.border))
        .frame(maxWidth: 470).frame(maxWidth: .infinity)
    }

    private var pinned: GuidedHelp? {
        guard let saved = session.bookmark else { return nil }
        return GuidedHelp(target: saved.target, chat: session, startingAt: saved.index)
    }

    private func submit(_ prompt: String, aboutGuide: Bool = false) {
        let snapshot = context
        let preparation = pinned?.preparation(in: store)
        Task { await session.ask(prompt, context: snapshot, aboutGuide: aboutGuide, preparation: preparation) }
    }

    private var footer: some View {
        VStack(alignment: .leading, spacing: 8) {
            if browsing {
                Button("Back to chat") { browsing = false }
            } else if session.setup {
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

}

private struct HelpReply: View {
    let answer: HelpAnswer
    let current: Bool
    let canGuide: Bool
    let guide: (HelpDestination) -> Void
    let reveal: (String) -> Void
    @State private var scope: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 11) {
            if let notice = answer.notice { Text(notice).foregroundStyle(StudioTheme.textSecondary) }
            if let source = answer.source {
                Text(answer.definition != nil ? "STUDIO GLOSSARY" : answer.stepReply != nil ? "STEP-BY-STEP GUIDE" : answer.mode == "local" ? "LFM3 · LOCAL SELECTION" : "STUDIO MANUAL")
                    .font(.caption.weight(.semibold)).tracking(0.7).foregroundStyle(StudioTheme.studioCyan)
                Text(answer.definition?.term ?? answer.stepReply?.title ?? source.title).font(.title2.weight(.semibold))
                if let word = answer.definition {
                    Text(word.meaning).textSelection(.enabled)
                    Text(word.example).textSelection(.enabled)
                        .padding(.leading, 12)
                        .overlay(alignment: .leading) { Rectangle().fill(StudioTheme.studioCyan).frame(width: 2) }
                }
                if current, let local = answer.localHint { Text(local).textSelection(.enabled) }
                if current, let hint = answer.hint { Text(hint).foregroundStyle(StudioTheme.studioCyan) }
                if canGuide, !answer.destinations.isEmpty {
                    ForEach(answer.destinations) { target in
                        Button { guide(target) } label: {
                            Label(answer.guideButton(current: current) ?? ("Show me · " + target.label + (target.steps.count > 1 ? " · \(target.steps.count) steps" : "")), systemImage: "scope")
                        }
                    }
                } else if current, answer.destinations.isEmpty, let panel = answer.panel {
                    Button("Open \(panel == "Captions" ? "CC" : panel) ↗") { reveal(panel) }
                }
                if answer.definition != nil && !answer.excerpts.isEmpty {
                    DisclosureGroup(answer.mode == "local" ? "In Studio · selected by LFM3" : "In Studio") {
                        VStack(alignment: .leading, spacing: 8) {
                            excerpts
                        }
                        .padding(.vertical, 7)
                    }
                } else {
                    excerpts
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
                citation(source, primary: true)
                ForEach(answer.related) { topic in citation(topic, primary: false) }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var excerpts: some View {
        ForEach(Array(answer.excerpts.enumerated()), id: \.offset) { index, line in
            Text(verbatim: line).textSelection(.enabled).lineSpacing(3)
                .padding(.leading, index == answer.highlight ? 12 : 0)
                .overlay(alignment: .leading) {
                    if index == answer.highlight { Rectangle().fill(StudioTheme.studioCyan).frame(width: 2) }
                }
        }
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


private struct LessonBrowser: View {
    let lessons: [HelpInfo.Lesson]
    let glossary: [HelpInfo.Entry]
    let projectOpen: Bool
    let choose: (String) -> Void
    private enum Filter { case all, guides, glossary }
    @State private var section = Filter.all
    @State private var filter = ""
    @FocusState private var searching: Bool

    private var definitions: [HelpInfo.Entry] {
        guard section != .guides else { return [] }
        let words = filter.split(whereSeparator: \.isWhitespace)
        return glossary.filter { entry in
            let text = ([entry.term] + entry.aliases).joined(separator: " ")
            return words.allSatisfy { text.localizedCaseInsensitiveContains(String($0)) }
        }
    }

    private var results: [HelpInfo.Lesson] {
        guard section != .glossary else { return [] }
        let words = filter.split(whereSeparator: \.isWhitespace)
        return lessons.filter { item in
            let text = [item.label, item.group, item.question].joined(separator: " ")
            return words.allSatisfy { text.localizedCaseInsensitiveContains(String($0)) }
        }
    }

    var body: some View {
        let found = results, terms = definitions
        var groups: [String] { found.reduce(into: []) { if !$0.contains($1.group) { $0.append($1.group) } } }
        VStack(alignment: .leading, spacing: 10) {
            Text("Guides and glossary").font(.title2.weight(.semibold))
            Text(projectOpen ? "Choose a topic, then Show me to follow along. You make every edit."
                 : "Choose a topic to read the instructions. Open a project to follow along in the editor.")
                .foregroundStyle(StudioTheme.textSecondary)
            Picker("Browse", selection: $section) {
                Text("All").tag(Filter.all)
                Text("Guides").tag(Filter.guides)
                Text("Glossary").tag(Filter.glossary)
            }
            .pickerStyle(.segmented).labelsHidden()
            TextField("Find a guide or a word", text: $filter)
                .textFieldStyle(.roundedBorder).focused($searching)
                .onAppear { searching = true }
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 2) {
                    if found.isEmpty && terms.isEmpty {
                        Text("No match in this list. Try one word, or ask in your own words in chat.")
                            .foregroundStyle(StudioTheme.textSecondary).padding(.vertical, 12)
                    }
                    ForEach(groups, id: \.self) { group in
                        Text(group).font(.headline).foregroundStyle(StudioTheme.studioCyan)
                            .padding(.top, 12).padding(.bottom, 4)
                        ForEach(found.filter { $0.group == group }) { item in
                            Button { choose(item.question) } label: {
                                HStack {
                                    Text(item.label).multilineTextAlignment(.leading)
                                    Spacer()
                                    Text("\(item.count) steps").font(.caption).foregroundStyle(StudioTheme.textSecondary)
                                    Image(systemName: "chevron.right").font(.caption)
                                }
                                .padding(10)
                                .background(StudioTheme.bgElevated, in: RoundedRectangle(cornerRadius: 7))
                                .contentShape(Rectangle())
                            }.buttonStyle(.plain).help(item.question)
                        }
                    }
                    if !terms.isEmpty {
                        Text("Glossary").font(.headline).foregroundStyle(StudioTheme.studioCyan)
                            .padding(.top, 12).padding(.bottom, 4)
                        ForEach(terms) { entry in
                            Button { choose("Explain “\(entry.term)”") } label: {
                                HStack {
                                    Text(entry.term)
                                    Spacer()
                                    Text("Definition and example").font(.caption).foregroundStyle(StudioTheme.textSecondary)
                                    Image(systemName: "chevron.right").font(.caption)
                                }
                                .padding(10)
                                .background(StudioTheme.bgElevated, in: RoundedRectangle(cornerRadius: 7))
                                .contentShape(Rectangle())
                            }.buttonStyle(.plain)
                        }
                    }
                }.padding(.trailing, 8)
            }.id(section)
        }.padding(.horizontal, 24).padding(.vertical, 16)
    }
}
