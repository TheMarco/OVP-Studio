import SwiftUI

struct SidebarPanelsView: View {
    @AppStorage("ovp.mediaPool.layout") private var poolLayout: MediaPoolLayout = .grid
    @State private var visibleAsset: String?
    @Bindable var store: StudioStore
    var guideBar: HelpGuideBar?

    var body: some View {
        VStack(spacing: 0) {
            // Top Audacity-Studio-style Icon + Label Tab Strip
            HStack(spacing: 2) {
                ForEach(SidebarTab.allCases) { tab in
                    let active = store.activeSidebarTab == tab
                    Button {
                        if tab == .media && store.activeSidebarTab == tab { store.sourceViewer.close() }
                        store.activeSidebarTab = tab
                    } label: {
                        VStack(spacing: 2) {
                            Image(systemName: tab.icon)
                                .font(.system(size: 11, weight: .semibold))
                            Text(tab.rawValue)
                                .font(.system(size: 9.5, weight: .semibold)).lineLimit(1).minimumScaleFactor(0.75)
                        }
                        .frame(maxWidth: .infinity)
                        .padding(.vertical, 6)
                        .foregroundStyle(active ? StudioTheme.studioCyan : StudioTheme.textSecondary)
                        .background(active ? StudioTheme.bgPanel : Color.clear)
                        .overlay(alignment: .top) {
                            if active { Rectangle().fill(StudioTheme.studioCyan).frame(height: 2) }
                        }
                    }
                    .buttonStyle(.plain)
                    .help(tab == .captions ? "Subtitles and captions" : tab.rawValue)
                }
            }
            .background(StudioTheme.bgVoid)
            .overlay(alignment: .bottom) { Rectangle().fill(StudioTheme.border).frame(height: 1) }

            if let guideBar, store.activeSidebarTab != .captions { guideBar.card() }
            Group {
                switch store.activeSidebarTab {
                case .media:
                    if let id = store.sourceViewer.asset, store.project?.assets[id] != nil {
                        SourcePanel(store: store, viewer: store.sourceViewer)
                    } else { mediaPoolPanel }
                case .tools:      EditorialPanel(store: store)
                case .captions:   CaptionsPanel(store: store, guideBar: guideBar)
                case .transcript: transcriptPanel
                case .effects:    effectsBrowserPanel
                case .cuts:       CutsPanel(store: store)
                case .history:    historyPanel.helpSpotlight("history")
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .background(StudioTheme.bgPanel)
        .overlay(alignment: .trailing) { Rectangle().fill(StudioTheme.border).frame(width: 1) }
    }

    // MARK: - 1. Media Pool + BS.1770 Loudness Card

    private func usedAssets(_ p: ProjectModel) -> Set<String> {
        var used = Set<String>()
        for sequence in p.sequences.values {
            for clip in sequence.clips.values {
                if let id = clip.source.assetId { used.insert(id) }
                for effect in clip.effects.values where ["motion.mask", "motion.depth"].contains(effect.type) {
                    if let id = effect.params["assetId"]?.stringValue { used.insert(id) }
                }
            }
            for t in sequence.transitions.values {
                if case .object(let kind) = t.kind, case .object(let mask) = kind["mask"],
                   let id = mask["assetId"]?.stringValue { used.insert(id) }
            }
        }
        return used
    }

    private func filteredAssets(_ p: ProjectModel) -> [String] {
        let viewer = store.sourceViewer
        let used = ["Used", "Unused"].contains(viewer.filter) ? usedAssets(p) : []
        return p.assets.keys.filter { id in
            guard let a = p.assets[id] else { return false }
            switch viewer.filter {
            case "Used" where !used.contains(id), "Unused" where used.contains(id),
                 "Favorites" where a.favorites.isEmpty: return false
            default: break
            }
            let fields = [a.name, id, a.bin, a.tags] + a.favorites.map { $0.label }
            return viewer.query.isEmpty || fields.contains { $0.localizedCaseInsensitiveContains(viewer.query) }
        }.sorted { lhs, rhs in
            let order = (p.assets[lhs]?.name ?? lhs).localizedStandardCompare(p.assets[rhs]?.name ?? rhs)
            return order == .orderedSame ? lhs < rhs : order == .orderedAscending
        }
    }

    private var mediaPoolPanel: some View {
        @Bindable var viewer = store.sourceViewer
        return VStack(spacing: 0) {
            if store.inspect?.storageRequired == true {
                Button("Choose history storage (2 GiB)") { store.chooseHistoryStorage() }.padding(6)
            }
            if let offline = store.inspect?.offlineAssets, !offline.isEmpty {
                Button("Locate \(offline.count) offline assets…") { store.recoverFolder() }.padding(6).helpSpotlight("relink")
            }
            HStack {
                Text("MEDIA POOL (\(store.project?.assets.count ?? 0))")
                    .font(.system(size: 10, weight: .bold))
                    .foregroundStyle(StudioTheme.textMuted)
                    .tracking(0.8)
                Spacer()
                Button { store.importMediaPanel() } label: {
                    Label("Import", systemImage: "plus")
                        .font(.system(size: 10, weight: .semibold))
                }
                .buttonStyle(.bordered)
                .controlSize(.mini)
            }
            .padding(8)
            .background(StudioTheme.bgElevated)

            HStack {
                TextField("Find media, bins or tags", text: $viewer.query)
                Picker("Show", selection: $viewer.filter) {
                    ForEach(["All", "Used", "Unused", "Favorites"], id: \.self) { Text($0) }
                }.labelsHidden().frame(width: 90)
            }.padding(6).controlSize(.small).helpSpotlight("media-filter")
            Picker("Media Pool view", selection: $poolLayout) {
                ForEach(MediaPoolLayout.allCases, id: \.self) { mode in
                    Text(mode.rawValue).tag(mode)
                }
            }
            .pickerStyle(.segmented).labelsHidden().controlSize(.small)
            .helpSpotlight("media")
            .padding(.horizontal, 7).padding(.bottom, 4)
            ScrollView {
                VStack(spacing: 8) {
                    if let project = store.project { mediaItems(project) }

                    // BS.1770-4 Loudness Analysis Card
                    if let aud = store.audioAnalysis {
                        VStack(alignment: .leading, spacing: 6) {
                            HStack {
                                Text("AUDIO LOUDNESS (BS.1770-4)")
                                    .font(.system(size: 9.5, weight: .bold))
                                    .foregroundStyle(StudioTheme.studioCyan)
                                Spacer()
                                Text("48 kHz")
                                    .font(.system(size: 9, weight: .bold, design: .monospaced))
                                    .foregroundStyle(StudioTheme.studioBlue)
                                    .padding(.horizontal, 5)
                                    .padding(.vertical, 1)
                                    .background(StudioTheme.studioBlue.opacity(0.16), in: Capsule())
                            }
                            HStack {
                                metricBox("INTEGRATED", aud.integratedLufs.map { String(format: "%.1f LUFS", $0) } ?? "Silence")
                                metricBox("TRUE PEAK", aud.truePeakDbtp.map { String(format: "%.1f dBTP", $0) } ?? "—")
                            }
                            Text("Silence intervals (≥250 ms): \(aud.silence.count)")
                                .font(.system(size: 10, design: .monospaced))
                                .foregroundStyle(StudioTheme.textSecondary)
                        }
                        .accessibilityElement(children: .combine)
                        .accessibilityLabel("Audio loudness: integrated \(aud.integratedLufs.map { String(format: "%.1f LUFS", $0) } ?? "silence"), true peak \(aud.truePeakDbtp.map { String(format: "%.1f dBTP", $0) } ?? "unknown"), \(aud.silence.count) silence intervals")
                        .padding(9)
                        .background(StudioTheme.bgElevated, in: RoundedRectangle(cornerRadius: 6))
                        .overlay(RoundedRectangle(cornerRadius: 6).stroke(StudioTheme.border, lineWidth: 0.75))
                    }

                    if store.isDemo {
                        Button { store.openDemo(reset: true) } label: {
                            Label("Reset Demo", systemImage: "arrow.counterclockwise")
                                .font(.system(size: 10.5, weight: .medium))
                                .frame(maxWidth: .infinity)
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                        .padding(.top, 4)
                    }
                }
                .padding(8)
            }
            .scrollPosition(id: $visibleAsset, anchor: .top)
        }
    }

    @ViewBuilder
    private func mediaItems(_ project: ProjectModel) -> some View {
        let ids = filteredAssets(project)
        if ids.isEmpty {
            if project.assets.isEmpty {
                Label("Import a file, then drag it onto the timeline.", systemImage: "film")
                    .font(.caption).foregroundStyle(StudioTheme.textSecondary)
                    .frame(maxWidth: .infinity, alignment: .leading).padding(.vertical, 8)
            } else {
                Text("No matches. Try another search or filter.")
                    .font(.caption).foregroundStyle(StudioTheme.textSecondary)
            }
        } else {
            let items = ForEach(ids, id: \.self) { id in
                if let asset = project.assets[id] {
                    Group {
                        if poolLayout == .details {
                            assetCard(assetId: id, asset: asset)
                        } else {
                            CompactPoolItem(store: store, assetId: id, asset: asset, grid: poolLayout == .grid)
                        }
                    }
                    .contentShape(Rectangle())
                    .onDrag { store.poolItemProvider(id) } preview: {
                        Label(asset.name, systemImage: "plus.rectangle.on.rectangle")
                            .lineLimit(1).truncationMode(.middle).frame(maxWidth: 180)
                            .padding(8).background(.regularMaterial, in: RoundedRectangle(cornerRadius: 6))
                    }
                    .help("\(asset.name)\nDrag to an empty space on the timeline or use + to append.")
                    .contextMenu {
                        Button("Open in Source") { store.sourceViewer.open(id, store: store) }
                        Button("Append to Timeline") { store.appendAssetToTimeline(assetId: id) }
                        if asset.streams.values.contains(where: { $0.kind == "video" }) {
                            Button("Generate Proxy") { store.generateProxy(assetId: id) }
                                .disabled(store.generatingProxyAssets.contains(id) || store.proxyReadyByAsset[id] == true)
                        }
                        if poolLayout != .details {
                            Button("Show Details") {
                                poolLayout = .details
                                visibleAsset = id
                            }
                        }
                    }
                }
            }
            if poolLayout == .grid {
                LazyVGrid(columns: [GridItem(.adaptive(minimum: 98), spacing: 7)], alignment: .leading, spacing: 10) {
                    items
                }.scrollTargetLayout()
            } else {
                LazyVStack(spacing: poolLayout == .list ? 0 : 8) { items }
                    .scrollTargetLayout()
            }
        }
    }

    private func assetCard(assetId: String, asset: AssetModel) -> some View {
        let videoStream = asset.streams.filter { $0.value.kind == "video" }.min { $0.key < $1.key }
        let visual = videoStream ?? asset.streams.first(where: { $0.value.kind == "still" })
        let thumbKey = visual.map { "\(assetId):\($0.key)" } ?? ""
        let thumb = store.thumbnails[thumbKey]

        return VStack(alignment: .leading, spacing: 6) {
            if let img = thumb {
                Image(nsImage: img)
                    .resizable()
                    .aspectRatio(contentMode: .fit)
                    .frame(maxWidth: .infinity, maxHeight: 82)
                    .background(Color.black)
                    .clipped()
                    .clipShape(RoundedRectangle(cornerRadius: 4))
                    .overlay(alignment: .topTrailing) {
                        Text(asset.provenance.origin.uppercased())
                            .font(.system(size: 8.5, weight: .bold, design: .monospaced))
                            .foregroundStyle(StudioTheme.textPrimary)
                            .padding(.horizontal, 5)
                            .padding(.vertical, 2)
                            .background(Color.black.opacity(0.75), in: RoundedRectangle(cornerRadius: 3))
                            .padding(4)
                    }
            }

            HStack {
                Image(systemName: videoStream != nil ? "film.fill" : visual != nil ? "photo" : "waveform")
                    .font(.system(size: 11))
                    .foregroundStyle(visual != nil ? StudioTheme.studioBlue : StudioTheme.studioCyan)
                Text(asset.name)
                    .font(.system(size: 11.5, weight: .semibold))
                    .foregroundStyle(StudioTheme.textPrimary)
                    .lineLimit(1)
                Spacer()
                Button("Source") { store.sourceViewer.open(assetId, store: store) }
                    .controlSize(.small).help("View this source and mark a range").helpAction("open-source")
                Button {
                    store.appendAssetToTimeline(assetId: assetId)
                } label: {
                    Image(systemName: "plus.square.fill")
                        .font(.system(size: 13))
                        .foregroundStyle(StudioTheme.studioCyan)
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Append \(asset.name) to timeline")
                .accessibilityHint("Adds this asset to the end of a compatible track")
                .help("Append Asset to Timeline").helpAction("append")
            }

            if asset.assumedColor {
                Label("Color assumed from incomplete tags", systemImage: "exclamationmark.triangle")
                    .font(.caption).foregroundStyle(StudioTheme.pendingAmber)
            }
            ForEach(asset.streams.keys.sorted(), id: \.self) { sid in
                if let st = asset.streams[sid] {
                    Text(
                        st.kind == "still" ? "\(st.width ?? 0)×\(st.height ?? 0) • Still • \(st.color ?? "")" : st.kind == "video"
                            ? "\(st.width ?? 0)×\(st.height ?? 0) • \((st.cadence ?? "cfr").uppercased()) • \(st.color ?? "")"
                            : "\(st.sampleRate ?? 48000) Hz • \(st.layout ?? "stereo") • \(String(format: "%.1fs", st.duration?.seconds ?? 0))"
                    )
                    .font(.system(size: 9.5, design: .monospaced))
                    .foregroundStyle(StudioTheme.textSecondary)
                    .lineLimit(1)
                }
            }

            HStack {
                Text("sha256: \(asset.sha256.prefix(14))…")
                    .font(.system(size: 9, design: .monospaced))
                    .foregroundStyle(StudioTheme.textMuted)
                Spacer()
                if videoStream != nil {
                    if store.generatingProxyAssets.contains(assetId) {
                        HStack(spacing: 4) {
                            ProgressView().controlSize(.mini)
                            Text("ProRes…")
                                .font(.system(size: 8.5, weight: .semibold))
                                .foregroundStyle(StudioTheme.pendingAmber)
                        }
                    } else if store.proxyReadyByAsset[assetId] == true {
                        Text("PRORES PROXY")
                            .font(.system(size: 8, weight: .bold, design: .monospaced))
                            .foregroundStyle(StudioTheme.studioCyan)
                            .padding(.horizontal, 5)
                            .padding(.vertical, 2)
                            .background(StudioTheme.studioCyan.opacity(0.14), in: Capsule())
                    } else {
                        Button("Gen Proxy") {
                            store.generateProxy(assetId: assetId)
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.mini)
                        .help("Generate background VideoToolbox Apple ProRes 422 Proxy")
                    }
                }
            }
        }
        .padding(8)
        .background(StudioTheme.bgElevated, in: RoundedRectangle(cornerRadius: 6))
        .overlay(RoundedRectangle(cornerRadius: 6).stroke(StudioTheme.border, lineWidth: 0.75))
    }

    private func metricBox(_ label: String, _ value: String) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(label)
                .font(.system(size: 8, weight: .bold))
                .foregroundStyle(StudioTheme.textMuted)
            Text(value)
                .font(.system(size: 11, weight: .bold, design: .monospaced))
                .foregroundStyle(StudioTheme.timecodeGreen)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(6)
        .background(StudioTheme.bgVoid, in: RoundedRectangle(cornerRadius: 4))
    }

    // MARK: - 1B. On-Device Transcript & Silence Editor (Track #2)

    private var transcriptPanel: some View {
        let fps = store.sequence?.fps ?? WireRational(n: 24000, d: 1001)
        let filtered = store.filteredWords
        let fillerCount = store.transcriptIndex.fillers

        return VStack(spacing: 0) {
            VStack(spacing: 6) {
                HStack {
                    Text("SCRIPT & SILENCE EDITOR")
                        .font(.system(size: 10, weight: .bold))
                        .foregroundStyle(StudioTheme.textMuted)
                        .tracking(0.8)
                    Spacer()
                    if store.isTranscribing {
                        ProgressView().controlSize(.mini)
                    } else if !store.transcriptWords.isEmpty {
                        Text("\(store.transcriptWords.count)w")
                            .font(.system(size: 9.5, weight: .bold, design: .monospaced))
                            .foregroundStyle(StudioTheme.studioCyan)
                    }
                }

                HStack(spacing: 5) {
                    Button {
                        store.transcribeCurrentSequence()
                    } label: {
                        Label("Transcribe", systemImage: "waveform.badge.mic")
                            .font(.system(size: 10, weight: .semibold))
                            .frame(maxWidth: .infinity)
                    }
                    .buttonStyle(.borderedProminent)
                    .tint(StudioTheme.studioBlue)
                    .controlSize(.small)
                    .disabled(store.isTranscribing)
                    .helpSpotlight("script-record")

                    Button {
                        store.importTranscriptPanel()
                    } label: {
                        Label(".SRT/.VTT", systemImage: "doc.text")
                            .font(.system(size: 10, weight: .semibold))
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                    .helpSpotlight("script-file")
                }

                Button {
                    store.stageTightenSilences(minDurationMs: 350)
                } label: {
                    let count = store.audioAnalysis?.silence.filter { ($0.endSample - $0.startSample) >= 350 * 48 }.count ?? 0
                    Label("Stage Tighten Silences (≥350 ms • \(count))", systemImage: "scissors.badge.ellipsis")
                        .font(.system(size: 10, weight: .semibold))
                        .frame(maxWidth: .infinity)
                }
                .buttonStyle(.bordered)
                .tint(StudioTheme.pendingAmber)
                .controlSize(.small)

                if !store.transcriptWords.isEmpty {
                    TextField("Filter words…", text: $store.transcriptSearch)
                        .textFieldStyle(.roundedBorder)
                        .helpSpotlight("script-find")
                        .font(.system(size: 10.5))
                }
            }
            .padding(8)
            .background(StudioTheme.bgElevated)
            .overlay(alignment: .bottom) { Rectangle().fill(StudioTheme.borderSubtle).frame(height: 1) }

            ScrollView {
                LazyVStack(alignment: .leading, spacing: 6) {
                    if store.transcriptWords.isEmpty {
                        VStack(alignment: .leading, spacing: 8) {
                            Text("Click Transcribe to bounce the 48 kHz sequence mix through macOS on-device Speech Recognition, or import an .SRT / .VTT subtitle file.")
                                .font(.system(size: 11))
                                .foregroundStyle(StudioTheme.textSecondary)
                            Text("Click any word to jump the playhead. Click Cut on any word or filler ('um', 'uh', 'like') to stage a linked ripple removal proposal for human approval.")
                                .font(.system(size: 10.5))
                                .foregroundStyle(StudioTheme.textMuted)
                        }
                        .padding(10)
                        .background(StudioTheme.bgElevated, in: RoundedRectangle(cornerRadius: 6))
                    } else {
                        if fillerCount > 0 {
                            HStack {
                                Image(systemName: "exclamationmark.bubble.fill")
                                    .foregroundStyle(StudioTheme.pendingAmber)
                                    .font(.system(size: 10))
                                Text("\(fillerCount) filler word(s) highlighted in amber")
                                    .font(.system(size: 10, weight: .medium))
                                    .foregroundStyle(StudioTheme.pendingAmber)
                            }
                            .padding(.horizontal, 4)
                        }

                        // Bound SwiftUI identity work to small lazy batches, even for long transcripts.
                        ForEach(0..<((filtered.count + 31) / 32), id: \.self) { batch in
                            let first = batch * 32
                            TranscriptRows(store: store, fps: fps,
                                words: filtered[first..<min(first + 32, filtered.count)])
                        }
                    }
                }
                .padding(8)
            }
        }
    }

    // MARK: - 2. Effects Browser (from schemas/inspector.json)

    private var effectsBrowserPanel: some View {
        VStack(spacing: 0) {
            HStack {
                Text("BUILT-IN LINEAR & AUDIO FX")
                    .font(.system(size: 10, weight: .bold))
                    .foregroundStyle(StudioTheme.textMuted)
                    .tracking(0.8)
                Spacer()
            }
            .padding(8)
            .background(StudioTheme.bgElevated)

            ScrollView {
                VStack(spacing: 6) {
                    ForEach(store.registry.keys.sorted(), id: \.self) { fxType in
                        if let spec = store.registry[fxType] {
                            HStack(spacing: 8) {
                                Image(systemName: spec.target == "audio" ? "speaker.wave.3.fill" : "sparkles")
                                    .foregroundStyle(spec.target == "audio" ? StudioTheme.studioCyan : StudioTheme.studioBlue)
                                    .frame(width: 18)
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(fxType)
                                        .font(.system(size: 11, weight: .semibold, design: .monospaced))
                                        .foregroundStyle(StudioTheme.textPrimary)
                                    Text("\(spec.target.uppercased()) • v\(spec.version) • \(spec.controls.keys.sorted().joined(separator: ", "))")
                                        .font(.system(size: 9.5))
                                        .foregroundStyle(StudioTheme.textMuted)
                                        .lineLimit(1)
                                }
                                Spacer()
                                Button("Apply") {
                                    if let cid = store.selectedClipId {
                                        store.addEffect(clipId: cid, effectType: fxType)
                                        store.activeRightTab = .inspector
                                        store.showRightSidebar = true
                                    }
                                }
                                .buttonStyle(.bordered)
                                .controlSize(.mini)
                                .disabled(store.selectedClipId == nil)
                            }
                            .padding(8)
                            .background(StudioTheme.bgElevated, in: RoundedRectangle(cornerRadius: 6))
                            .overlay(RoundedRectangle(cornerRadius: 6).stroke(StudioTheme.borderSubtle, lineWidth: 1))
                        }
                    }
                }
                .padding(8)
            }
        }
    }

    // MARK: - 3. Revision History

    private var historyPanel: some View {
        VStack(spacing: 0) {
            VStack(alignment: .leading, spacing: 5) {
                Text("Edit history · \(CutName.display(store.activeBranch))")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(StudioTheme.textPrimary)
                Button("Undo last agent edit…") { store.recoverHistory(.latest) }
                    .controlSize(.small)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(9)
            .background(StudioTheme.bgElevated)

            ScrollView {
                VStack(spacing: 6) {
                    if store.history.isEmpty {
                        Text("Edits to this cut will appear here.")
                            .font(.system(size: 11))
                            .foregroundStyle(StudioTheme.textMuted)
                            .padding(12)
                    } else {
                        ForEach(store.history) { rc in
                            VStack(alignment: .leading, spacing: 4) {
                                HStack {
                                    Text("r\(rc.revision) • \(rc.actor)")
                                        .font(.system(size: 11, weight: .bold, design: .monospaced))
                                        .foregroundStyle(rc.runId != nil ? StudioTheme.pendingAmber : StudioTheme.studioCyan)
                                    Spacer()
                                    if (rc.branchId ?? "main") != store.activeBranch {
                                        Text("Inherited from \(CutName.display(rc.branchId ?? "main"))")
                                            .font(.system(size: 10))
                                            .foregroundStyle(StudioTheme.textSecondary)
                                    } else {
                                        Menu("History…") {
                                            if (rc.actor != "human" && rc.actor != "imported") || (rc.approvedBy == "human" && rc.runId != nil) {
                                                Button("Undo r\(rc.revision)…") { store.recoverHistory(.revision, revision: rc.revision) }
                                                if rc.runId != nil {
                                                    Divider()
                                                    Button("Compare task") { store.recoverHistory(.compare, revision: rc.revision) }
                                                    Button("Revert mix…") { store.recoverHistory(.audio, revision: rc.revision) }
                                                    Button("Revert task…") { store.recoverHistory(.run, revision: rc.revision) }
                                                    Button("Restore checkpoint…") { store.recoverHistory(.checkpoint, revision: rc.revision) }
                                                }
                                                Divider()
                                            }
                                            Button("Restore r\(rc.previousRevision)…") {
                                                store.recoverHistory(.restore, revision: rc.previousRevision)
                                            }
                                        }
                                        .fixedSize()
                                        .controlSize(.mini)
                                        .helpAction("history-options")
                                    }
                                }
                                Text(rc.transactionId)
                                    .font(.system(size: 9.5, design: .monospaced))
                                    .foregroundStyle(StudioTheme.textSecondary)
                                    .lineLimit(1)
                                if !rc.paths.isEmpty {
                                    Text(rc.paths.prefix(3).joined(separator: ", "))
                                        .font(.system(size: 9, design: .monospaced))
                                        .foregroundStyle(StudioTheme.textMuted)
                                        .lineLimit(1)
                                }
                            }
                            .padding(8)
                            .background(StudioTheme.bgElevated, in: RoundedRectangle(cornerRadius: 6))
                            .overlay(RoundedRectangle(cornerRadius: 6).stroke(StudioTheme.borderSubtle, lineWidth: 1))
                        }
                    }
                }
                .padding(8)
            }
        }
    }
}

// Only visible batches observe the changing playhead.
private struct TranscriptRows: View {
    let store: StudioStore
    let fps: WireRational
    let words: ArraySlice<TranscriptWord>
    @Environment(\.accessibilityDifferentiateWithoutColor) private var differentiateWithoutColor

    var body: some View {
        VStack(spacing: 6) {
            ForEach(words) { w in
                let isAtPlayhead = store.currentFrame >= w.startFrame && store.currentFrame <= w.endFrame
                HStack(spacing: 6) {
                    Button {
                        store.seek(to: w.startFrame)
                    } label: {
                        HStack(spacing: 6) {
                            Text(formatSmpte(w.startFrame, fps: fps, format: .smpte))
                                .font(.system(size: 9, weight: .semibold, design: .monospaced))
                                .foregroundStyle(isAtPlayhead ? StudioTheme.timecodeGreen : StudioTheme.textMuted)
                            Text(w.text)
                                .font(.system(size: 11.5, weight: isAtPlayhead ? .bold : .medium))
                                .foregroundStyle(w.isFiller ? StudioTheme.pendingAmber : StudioTheme.textPrimary)
                                .lineLimit(1)
                            if w.isFiller {
                                Text("FILLER")
                                    .font(.system(size: 7.5, weight: .black))
                                    .foregroundStyle(.black)
                                    .padding(.horizontal, 4)
                                    .padding(.vertical, 1)
                                    .background(StudioTheme.pendingAmber, in: Capsule())
                            }
                            if isAtPlayhead && differentiateWithoutColor {
                                Text("NOW")
                                    .font(.system(size: 7.5, weight: .black))
                                    .foregroundStyle(.black)
                                    .padding(.horizontal, 4)
                                    .padding(.vertical, 1)
                                    .background(Color.white, in: Capsule())
                            }
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .accessibilityLabel("\(w.text), starts at \(formatSmpte(w.startFrame, fps: fps, format: .smpte))")
                        .accessibilityHint("Jumps the playhead to this word")
                    }
                    .buttonStyle(.plain)

                    Button("Cut") {
                        store.stageRemoveTranscriptRange(
                            startFrame: w.startFrame,
                            endFrame: w.endFrame,
                            label: "Cut word '\(w.text)'"
                        )
                    }
                    .buttonStyle(.bordered)
                    .tint(w.isFiller ? StudioTheme.pendingAmber : StudioTheme.dangerRed)
                    .controlSize(.mini)
                    .accessibilityLabel("Cut word \(w.text)")
                    .accessibilityHint("Stages a linked ripple cut proposal for review")
                    .help("Stage linked ripple cut proposal for '\(w.text)'")
                }
                .padding(.horizontal, 7)
                .padding(.vertical, 5)
                .background(
                    isAtPlayhead
                        ? StudioTheme.studioCyan.opacity(0.16)
                        : (w.isFiller ? StudioTheme.pendingAmber.opacity(0.08) : StudioTheme.bgElevated),
                    in: RoundedRectangle(cornerRadius: 5)
                )
                .overlay(
                    RoundedRectangle(cornerRadius: 5)
                        .stroke(isAtPlayhead ? StudioTheme.studioCyan.opacity(0.6) : StudioTheme.borderSubtle, lineWidth: 0.75)
                )
            }
        }
    }
}

/// Separate alternate edits from the chronological record in History.
private struct CutsPanel: View {
    @Bindable var store: StudioStore

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 10) {
                Text("Cuts").font(.system(size: 15, weight: .semibold))
                Text("Viewing " + CutName.display(store.activeBranch)).bold().helpSpotlight("cut-view")
                Text(store.originalAgentAccess
                     ? "Agents with permission can work on Original and their own drafts."
                     : "Original access is paused. If an agent created this cut, it can keep working here.")
                    .fixedSize(horizontal: false, vertical: true)
                if store.activeBranch != "main" {
                    Button(store.originalAgentAccess ? "Pause agents on Original" : "Allow agents on Original") {
                        store.setOriginalAgentAccess(!store.originalAgentAccess)
                    }
                    Button("View Original Cut") { _ = store.switchBranch("main") }
                }
                Text("Try another edit of this project. Each cut keeps its own timeline.")
                    .foregroundStyle(StudioTheme.textSecondary)
                    .fixedSize(horizontal: false, vertical: true)
                Button { store.showNewBranchSheet = true } label: {
                    Label("New Alternate Cut…", systemImage: "plus")
                        .font(.system(size: 11, weight: .semibold))
                        .frame(maxWidth: .infinity).padding(.vertical, 7)
                        .foregroundStyle(StudioTheme.bgVoid)
                        .background(StudioTheme.studioCyan, in: RoundedRectangle(cornerRadius: 5))
                }.buttonStyle(.plain).helpSpotlight("cut-create")

                VStack(alignment: .leading, spacing: 10) {
                    cutRow("main")
                    let alternates = (store.inspect?.branches ?? []).filter { $0 != "main" }
                    if !alternates.isEmpty {
                        VStack(alignment: .leading, spacing: 10) {
                            ForEach(alternates, id: \.self) { cut in
                                cutRow(cut)
                            }
                        }.helpSpotlight("cut-alternates")
                    }
                }.helpSpotlight("cut-versions")
            }
            .font(.system(size: 11))
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(11)
        }.helpViewport()
    }

    private func cutRow(_ cut: String) -> some View {
        let selected = store.activeBranch == cut
        let name = CutName.display(cut)
        return VStack(alignment: .leading, spacing: 8) {
            Button { if !selected { store.switchBranch(cut) } } label: {
                HStack(spacing: 7) {
                    Image(systemName: cut == "main" ? "film" : "rectangle.stack")
                    Text(name).fontWeight(.semibold).lineLimit(2)
                    Spacer(minLength: 2)
                    if selected { Image(systemName: "checkmark.circle.fill") }
                }
                .foregroundStyle(selected ? StudioTheme.studioCyan : StudioTheme.textPrimary)
                .frame(maxWidth: .infinity).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(name)
            .accessibilityValue(selected ? "Current cut" : "Switch to cut")
            .help("Switch to \(name)")
            if cut != "main" {
                Button("Compare Cuts") { store.compareBranch(cut) }
                    .help("Compare \(name) with the Original Cut")
                if let comparison = store.branchCompare, comparison.branchId == cut {
                    Text("Compared with Original Cut · r\(comparison.targetHeadRevision)")
                        .foregroundStyle(StudioTheme.textSecondary)
                    if comparison.summary.isEmpty {
                        Text("The cuts match.").foregroundStyle(StudioTheme.studioCyan)
                    } else {
                        ForEach(comparison.summary, id: \.self) { line in
                            Text(line).fixedSize(horizontal: false, vertical: true)
                        }
                    }
                }
                Button("Merge into Original Cut") { store.stageBranchSquashMerge(cut) }
                    .disabled(store.branchCompare?.branchId == cut && store.branchCompare?.summary.isEmpty == true)
                    .help("Send changes to Agent Review. The Original Cut stays unchanged until you approve.")
                Text("You’ll review the changes before applying them.")
                    .foregroundStyle(StudioTheme.textSecondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .controlSize(.small)
        .padding(10)
        .background(StudioTheme.bgElevated, in: RoundedRectangle(cornerRadius: 7))
        .overlay(RoundedRectangle(cornerRadius: 7).stroke(selected ? StudioTheme.studioCyan : StudioTheme.border))
    }
}

enum MediaPoolLayout: String, CaseIterable {
    case grid = "Grid"
    case list = "List"
    case details = "Details"
}

private struct CompactPoolItem: View {
    let store: StudioStore
    let assetId: String
    let asset: AssetModel
    let grid: Bool

    private var visual: String? {
        asset.streams.keys.filter { asset.streams[$0]?.kind == "video" }.min()
            ?? asset.streams.keys.filter { asset.streams[$0]?.kind == "still" }.min()
    }

    private var duration: String {
        guard let seconds = asset.streams.values.compactMap({ $0.duration?.seconds }).max(),
              let total = Int(exactly: seconds.rounded()), total >= 0 else {
            return asset.streams.values.contains { $0.kind == "still" } ? "Still" : "–"
        }
        if seconds < 10 { return String(format: "%.1fs", seconds) }
        return total >= 3600
            ? String(format: "%ld:%02ld:%02ld", total / 3600, total / 60 % 60, total % 60)
            : String(format: "%ld:%02ld", total / 60, total % 60)
    }

    private var icon: String {
        guard let visual else { return "waveform" }
        return asset.streams[visual]?.kind == "still" ? "photo" : "film"
    }

    private var thumbnail: some View {
        Color.black.opacity(0.86)
            .aspectRatio(16/9, contentMode: .fit)
            .overlay {
                if let visual, let image = store.thumbnails["\(assetId):\(visual)"] {
                    Image(nsImage: image).resizable().scaledToFit()
                } else {
                    Image(systemName: icon)
                        .font(.system(size: grid ? 18 : 11))
                        .foregroundStyle(visual == nil ? Color.mint : Color.white.opacity(0.7))
                }
            }
            .overlay(alignment: .bottomTrailing) {
                if grid {
                    Text(duration).font(.system(size: 9, weight: .medium, design: .monospaced))
                        .foregroundStyle(.white).padding(.horizontal, 4).padding(.vertical, 2)
                        .background(.black.opacity(0.78), in: RoundedRectangle(cornerRadius: 3)).padding(3)
                }
            }
            .clipShape(RoundedRectangle(cornerRadius: grid ? 4 : 2))
            .accessibilityHidden(true)
    }

    private var name: some View {
        Text(verbatim: asset.name)
            .lineLimit(1).truncationMode(.middle)
            .font(.system(size: 10.5, weight: .medium))
            .foregroundStyle(StudioTheme.textPrimary)
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityLabel("\(asset.name), \(duration)")
    }

    @ViewBuilder private var status: some View {
        if asset.assumedColor {
            Image(systemName: "exclamationmark.triangle.fill")
                .foregroundStyle(StudioTheme.pendingAmber)
                .help("Color assumed from incomplete tags")
                .accessibilityLabel("Color assumed")
        }
        if store.generatingProxyAssets.contains(assetId) {
            ProgressView().controlSize(.mini).accessibilityLabel("Generating proxy")
        } else if store.proxyReadyByAsset[assetId] == true {
            Image(systemName: "checkmark.circle.fill").foregroundStyle(StudioTheme.studioCyan)
                .accessibilityLabel("Proxy ready").help("ProRes proxy ready")
        }
    }

    private var actions: some View {
        HStack(spacing: 2) {
            Button { store.sourceViewer.open(assetId, store: store) } label: {
                Image(systemName: "play.rectangle").frame(width: 19, height: 20).contentShape(Rectangle())
            }
            .foregroundStyle(grid ? Color.white : StudioTheme.textSecondary)
            .help("Open in Source").helpAction("open-source").accessibilityLabel("Open \(asset.name) in Source")
            Button { store.appendAssetToTimeline(assetId: assetId) } label: {
                Image(systemName: "plus.square.fill").frame(width: 19, height: 20).contentShape(Rectangle())
            }
            .foregroundStyle(grid ? Color.mint : StudioTheme.studioCyan)
            .help("Append to timeline").helpAction("append").accessibilityLabel("Append \(asset.name) to timeline")
        }
        .font(.system(size: 12, weight: .semibold)).buttonStyle(.plain)
    }

    var body: some View {
        if grid {
            VStack(alignment: .leading, spacing: 4) {
                thumbnail
                    .overlay(alignment: .topLeading) {
                        if asset.assumedColor || store.generatingProxyAssets.contains(assetId) || store.proxyReadyByAsset[assetId] == true {
                            HStack(spacing: 3) { status }
                                .font(.caption).padding(2)
                                .background(StudioTheme.bgPanel, in: RoundedRectangle(cornerRadius: 3)).padding(3)
                        }
                    }
                    .overlay(alignment: .topTrailing) {
                        actions.background(.black.opacity(0.76), in: RoundedRectangle(cornerRadius: 4)).padding(3)
                    }
                name
            }
        } else {
            HStack(spacing: 5) {
                thumbnail.frame(width: 34)
                name
                status
                Text(duration).monospacedDigit().foregroundStyle(StudioTheme.textSecondary)
                    .fixedSize()
                actions
            }
            .font(.system(size: 10))
            .frame(height: 29)
            .overlay(alignment: .bottom) { Divider() }
        }
    }
}
