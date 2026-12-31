import SwiftUI

struct InspectorReviewView: View {
    @Bindable var store: StudioStore
    var guideBar: HelpGuideBar?
    @State private var showEntityJson: Bool = false

    var body: some View {
        VStack(spacing: 0) {
            // Right Sidebar Tab Strip [ Inspector | Agent Review ]
            HStack(spacing: 2) {
                ForEach(RightPanelTab.allCases) { tab in
                    let active = store.activeRightTab == tab
                    Button {
                        store.activeRightTab = tab
                    } label: {
                        HStack(spacing: 5) {
                            Image(systemName: tab.icon)
                                .font(.system(size: 11, weight: .semibold))
                            Text(tab.rawValue)
                                .font(.system(size: 10.5, weight: .semibold))
                            if tab == .review && store.pendingProposalCount > 0 {
                                Text("\(store.pendingProposalCount)")
                                    .font(.system(size: 9, weight: .bold, design: .monospaced))
                                    .padding(.horizontal, 5)
                                    .padding(.vertical, 1)
                                    .background(StudioTheme.pendingAmber, in: Capsule())
                                    .foregroundStyle(StudioTheme.bgVoid)
                            }
                        }
                        .frame(maxWidth: .infinity)
                        .padding(.vertical, 8)
                        .foregroundStyle(active ? StudioTheme.studioCyan : StudioTheme.textSecondary)
                        .background(active ? StudioTheme.bgPanel : Color.clear)
                        .overlay(alignment: .top) {
                            if active { Rectangle().fill(StudioTheme.studioCyan).frame(height: 2) }
                        }
                    }
                    .buttonStyle(.plain)
                }
            }
            .background(StudioTheme.bgVoid)
            .overlay(alignment: .bottom) { Rectangle().fill(StudioTheme.border).frame(height: 1) }

            if let guideBar { guideBar.card() }
            Group {
                switch store.activeRightTab {
                case .inspector: inspectorBody.helpViewport()
                case .motion: MotionPanel(store: store).helpViewport().helpSpotlight("motion")
                case .review:    agentReviewBody.helpSpotlight("review")
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .background(StudioTheme.bgPanel)
        .overlay(alignment: .leading) { Rectangle().fill(StudioTheme.border).frame(width: 1) }
    }

    // MARK: - 1. Schema-Driven Clip Inspector (schemas/inspector.json)

    private var inspectorBody: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 10) {
                if let cid = store.selectedClipId, let clip = store.selectedClip, let seq = store.sequence {
                    let tr = seq.tracks[clip.trackId]
                    let isAudio = tr?.kind == "audio"

                    // Clip Header & Rational Metadata
                    VStack(alignment: .leading, spacing: 6) {
                        HStack {
                            Text(cid)
                                .font(.system(size: 12, weight: .bold, design: .monospaced))
                                .foregroundStyle(StudioTheme.textPrimary)
                            Spacer()
                            Text(isAudio ? "AUDIO (48 kHz)" : "VIDEO (FPS)")
                                .font(.system(size: 9, weight: .bold, design: .monospaced))
                                .foregroundStyle(isAudio ? StudioTheme.studioCyan : StudioTheme.studioBlue)
                                .padding(.horizontal, 6)
                                .padding(.vertical, 2)
                                .background((isAudio ? StudioTheme.studioCyan : StudioTheme.studioBlue).opacity(0.16), in: Capsule())
                        }

                        Text(clip.name)
                            .font(.system(size: 13, weight: .semibold))
                            .foregroundStyle(StudioTheme.textPrimary)

                        metaRow("Track", "\(clip.trackId) (\(tr?.name ?? ""))")
                        metaRow("Start / Len", "\(clip.start) / \(clip.length) \(isAudio ? "smp" : "f")")
                        metaRow("Source In", "\(String(format: "%.3fs", clip.sourceIn.seconds)) (\(clip.sourceIn.n)/\(clip.sourceIn.d))")
                        metaRow("Speed", "\(clip.speed.n)/\(clip.speed.d)×")
                        metaRow("Link Group", clip.linkGroup ?? "unlinked")
                        if store.project?.schemaVersion == "5.0.0-draft.1" {
                            if isAudio {
                                Menu("Track Routing") {
                                    ForEach(["master", "dialogue", "music", "effects"], id: \.self) { bus in
                                        Button("Route to " + bus.capitalized) { store.routeAudio(clip.trackId, bus: bus) }
                                    }
                                    Divider()
                                    Button("Fold to Mono") { store.routeAudio(clip.trackId, layout: "mono") }
                                    Button("Stereo") { store.routeAudio(clip.trackId, layout: "stereo") }
                                    Button("Swap Left and Right") { store.routeAudio(clip.trackId, swap: true) }
                                    Button("Reset Channel Matrix") { store.routeAudio(clip.trackId, swap: false) }
                                }.controlSize(.small)
                            } else if tr?.kind == "video" && ["asset","sequence"].contains(clip.source.kind) {
                                HStack {
                                    Button(clip.speed.n == 0 ? "Resume 1×" : (clip.speed.n < 0 ? "Play Forward" : "Reverse Video")) {
                                        store.setClipPlayback(cid, freeze: false)
                                    }.helpSpotlight("reverse")
                                    Button("Freeze at Playhead") { store.setClipPlayback(cid, freeze: true) }.helpSpotlight("freeze")
                                }.controlSize(.small).helpSpotlight("playback-speed")
                            }
                        }

                        HStack(spacing: 6) {
                            Button(clip.enabled ? "Enabled" : "Disabled") {
                                store.commitOperations(description: "Toggle clip \(cid)", operations: [[
                                    "op": "clip.enable", "sequenceId": store.project?.mainSequenceId ?? "main",
                                    "clipId": cid, "enabled": !clip.enabled,
                                ]])
                            }
                            .buttonStyle(.bordered)
                            .tint(clip.enabled ? StudioTheme.studioCyan : .gray)
                            .helpSpotlight("clip-enable")
                            .controlSize(.small)

                            Button(showEntityJson ? "Hide JSON" : "Entity JSON") {
                                showEntityJson.toggle()
                            }
                            .buttonStyle(.bordered)
                            .controlSize(.small)
                        }

                        if showEntityJson,
                           let data = try? JSONEncoder().encode(clip),
                           let pretty = String(data: data, encoding: .utf8) {
                            Text(pretty)
                                .font(.system(size: 9.5, design: .monospaced))
                                .foregroundStyle(StudioTheme.textSecondary)
                                .padding(6)
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .background(StudioTheme.bgVoid, in: RoundedRectangle(cornerRadius: 4))
                                .textSelection(.enabled)
                        }
                    }
                    .padding(10)
                    .background(StudioTheme.bgElevated, in: RoundedRectangle(cornerRadius: 6))
                    .overlay(RoundedRectangle(cornerRadius: 6).stroke(StudioTheme.border, lineWidth: 0.75))

                    if !store.otherSelectedClips.isEmpty {
                        MultiSelectionInspectorCard(store: store)
                    }

                    ClipTimingEditorCard(store: store, clipId: cid, clip: clip, seq: seq, track: tr, isAudio: isAudio)
                        .helpSpotlight("timing")

                    // Inline CoreText Vector Title Editor when selected clip is a Text clip
                    if clip.source.kind == "text", let sid = clip.source.styleId {
                        TitleClipEditorCard(
                            store: store,
                            clipId: cid,
                            initialText: clip.source.text ?? "",
                            styleId: sid,
                            style: store.project?.styles?[sid] ?? TextStyleModel(
                                family: "HelveticaNeue-Bold",
                                fontHash: String(repeating: "a", count: 64),
                                sizePx: 64,
                                rgba: "#FFFFFFFF",
                                align: "center"
                            )
                        )
                    }

                    // Schema-driven Effect Controls
                    VStack(alignment: .leading, spacing: 8) {
                        HStack {
                            Text("EFFECTS (INSPECTOR.JSON)")
                                .font(.system(size: 9.5, weight: .bold))
                                .foregroundStyle(StudioTheme.textMuted)
                                .tracking(0.6)
                            Spacer()
                            Menu("+ Add FX") {
                                let eligible = store.registry.filter { isAudio ? $0.value.target == "audio" : $0.value.target == "video" }
                                ForEach(eligible.keys.sorted(), id: \.self) { fxType in
                                    Button(fxType) { store.addEffect(clipId: cid, effectType: fxType) }
                                }
                            }
                            .controlSize(.mini)
                            .fixedSize()
                        }.helpSpotlight("effects")

                        if clip.effectOrder.isEmpty {
                            Text("No effects attached. Add a linear-light video or audio effect above.")
                                .font(.system(size: 11))
                                .foregroundStyle(StudioTheme.textMuted)
                        } else {
                            ForEach(clip.effectOrder, id: \.self) { fxId in
                                if let fx = clip.effects[fxId], let spec = store.registry[fx.type] {
                                    effectControlCard(clipId: cid, effectId: fxId, effect: fx, spec: spec)
                                }
                            }
                        }
                    }
                    .padding(10)
                    .background(StudioTheme.bgElevated, in: RoundedRectangle(cornerRadius: 6))
                    .overlay(RoundedRectangle(cornerRadius: 6).stroke(StudioTheme.border, lineWidth: 0.75))
                } else {
                    VStack(spacing: 8) {
                        Image(systemName: "slider.horizontal.3")
                            .font(.system(size: 24))
                            .foregroundStyle(StudioTheme.textMuted)
                        Text("Select a clip on the timeline to edit linear exposure, opacity, transform, crop, or audio gain.")
                            .font(.system(size: 11.5))
                            .foregroundStyle(StudioTheme.textSecondary)
                            .multilineTextAlignment(.center)
                    }
                    .padding(24)
                    .frame(maxWidth: .infinity)
                }
            }
            .padding(10)
        }
    }

    private func effectControlCard(clipId: String, effectId: String, effect: EffectModel, spec: InspectorEffectSpec) -> some View {
        let clip = store.selectedClip
        let localF = clip.map { store.localEffectTime($0) } ?? 0

        return VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text(effect.type)
                    .font(.system(size: 11, weight: .bold, design: .monospaced))
                    .foregroundStyle(StudioTheme.studioCyan)
                Spacer()
                if effect.type == "color.lut" {
                    Button("Choose .cube…") {
                        store.applyCubeLutPanel(clipId: clipId)
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.mini)
                }
                Button {
                    store.removeEffect(clipId: clipId, effectId: effectId)
                } label: {
                    Image(systemName: "trash")
                        .font(.system(size: 10.5))
                        .foregroundStyle(StudioTheme.dangerRed)
                }
                .buttonStyle(.plain)
            }

            if effect.type == "color.lut", let lp = effect.params["lutPath"]?.stringValue, !lp.isEmpty {
                Text(URL(fileURLWithPath: lp).lastPathComponent)
                    .font(.system(size: 9.5, design: .monospaced))
                    .foregroundStyle(StudioTheme.pendingAmber)
                    .lineLimit(1)
            }

            ForEach(spec.controls.keys.sorted(), id: \.self) { paramKey in
                if let ctrl = spec.controls[paramKey] {
                    EffectParamSliderRow(
                        store: store,
                        clipId: clipId,
                        effectId: effectId,
                        effectType: effect.type,
                        paramKey: paramKey,
                        rawParam: effect.params[paramKey],
                        ctrl: ctrl,
                        localFrame: localF
                    ).helpSpotlight("parameter:\(effectId):\(paramKey)")
                }
            }
        }
        .padding(8)
        .background(StudioTheme.bgPanel, in: RoundedRectangle(cornerRadius: 5))
        .overlay(RoundedRectangle(cornerRadius: 5).stroke(StudioTheme.borderSubtle, lineWidth: 1))
    }

    private func metaRow(_ label: String, _ value: String) -> some View {
        HStack {
            Text(label)
                .font(.system(size: 10))
                .foregroundStyle(StudioTheme.textMuted)
            Spacer()
            Text(value)
                .font(.system(size: 10, weight: .medium, design: .monospaced))
                .foregroundStyle(StudioTheme.textPrimary)
                .lineLimit(1)
        }
    }

    // MARK: - 1b. Multi-Selection Mixed-Value Inspector

    /// Banner + shared-effect controls for an explicit multi-selection. Params read
    /// "Mixed" while carriers disagree and one edit applies across carrying clips only,
    /// in a single transaction. Single-clip cards below are unchanged.
    private struct MultiSelectionInspectorCard: View {
        @Bindable var store: StudioStore

        var body: some View {
            let ids = store.allSelectedClipIds()
            let shared = store.selectionEffectTypes().filter { $0.carriers > 1 }
            VStack(alignment: .leading, spacing: 8) {
                HStack {
                    Text("\(ids.count) CLIPS SELECTED")
                        .font(.system(size: 9.5, weight: .bold))
                        .foregroundStyle(StudioTheme.studioCyan)
                        .tracking(0.6)
                    Spacer()
                    Text("mixed shown until edited")
                        .font(.system(size: 9))
                        .foregroundStyle(StudioTheme.textMuted)
                }
                Text(ids.joined(separator: " · "))
                    .font(.system(size: 9.5, design: .monospaced))
                    .foregroundStyle(StudioTheme.textSecondary)
                    .lineLimit(2)
                if let first = shared.first, let spec = store.registry[first.type] {
                    Text("SHARED FX · \(first.type) — on \(first.carriers) clips")
                        .font(.system(size: 9.5, weight: .bold))
                        .foregroundStyle(StudioTheme.textMuted)
                        .tracking(0.6)
                    ForEach(spec.controls.keys.sorted(), id: \.self) { key in
                        if let ctrl = spec.controls[key] {
                            MixedParamRow(store: store, effectType: first.type, paramKey: key, ctrl: ctrl)
                        }
                    }
                    if shared.count > 1 {
                        Text("+\(shared.count - 1) more shared effect\(shared.count - 1 == 1 ? "" : "s"): \(shared.dropFirst().map { $0.type }.joined(separator: ", "))")
                            .font(.system(size: 9.5))
                            .foregroundStyle(StudioTheme.textMuted)
                    }
                    Text("One edit applies to the \(first.carriers) carrying clips in a single undo step.")
                        .font(.system(size: 9.5))
                        .foregroundStyle(StudioTheme.textMuted)
                } else if shared.isEmpty {
                    Text("No effect is shared by the selection — inspector edits below stay per clip. Add the same effect to several clips to grade them together.")
                        .font(.system(size: 11))
                        .foregroundStyle(StudioTheme.textMuted)
                } else {
                    Text("Shared effect \(shared.first?.type ?? "") has no inspector controls.")
                        .font(.system(size: 11))
                        .foregroundStyle(StudioTheme.textMuted)
                }
            }
            .padding(10)
            .background(StudioTheme.bgElevated, in: RoundedRectangle(cornerRadius: 6))
            .overlay(RoundedRectangle(cornerRadius: 6).stroke(StudioTheme.studioCyan.opacity(0.45), lineWidth: 0.75))
        }
    }

    /// One registry-driven param across the selection: "Mixed" badge while carriers
    /// disagree; slider or typed entry commits to carrying clips atomically.
    private struct MixedParamRow: View {
        @Bindable var store: StudioStore
        let effectType: String
        let paramKey: String
        let ctrl: InspectorControlSpec

        @State private var draggingValue: Double? = nil
        @State private var typedValue: String?
        @FocusState private var typing: Bool

        var body: some View {
            let uniform = store.selectionEffectParamState(effectType: effectType, param: paramKey).uniform
            let displayVal = draggingValue ?? uniform ?? ctrl.default
            let lo = max(ctrl.min, paramKey == "stops" ? -4.0 : (paramKey == "scale" ? 0.1 : (paramKey == "rotation" ? -180.0 : ctrl.min)))
            let hi = min(ctrl.max, paramKey == "stops" ? 4.0 : (paramKey == "scale" ? 3.0 : (paramKey == "rotation" ? 180.0 : ctrl.max)))
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 5) {
                    Text(paramKey)
                        .font(.system(size: 10.5, weight: .medium))
                        .foregroundStyle(StudioTheme.textSecondary)
                    if uniform == nil && draggingValue == nil {
                        Text("Mixed")
                            .font(.system(size: 8.5, weight: .bold))
                            .foregroundStyle(StudioTheme.pendingAmber)
                            .padding(.horizontal, 5)
                            .padding(.vertical, 1)
                            .background(StudioTheme.pendingAmber.opacity(0.16), in: Capsule())
                            .accessibilityLabel("\(paramKey) has mixed values across the selection")
                    }
                    Spacer()
                    TextField(paramKey, text: Binding(
                        get: { typedValue ?? String(format: "%.4g", displayVal) },
                        set: { typedValue = $0 }
                    ))
                    .focused($typing)
                    .font(.system(size: 11, design: .monospaced))
                    .textFieldStyle(.roundedBorder).frame(width: 68)
                    .accessibilityLabel("\(paramKey) across the selection in \(ctrl.unit)")
                    .onSubmit {
                        guard let text = typedValue else { return }
                        guard let number = Double(text.replacingOccurrences(of: ",", with: ".")),
                              number.isFinite, number >= ctrl.min, number <= ctrl.max else {
                            store.errorMessage = "Enter a value from \(ctrl.min) to \(ctrl.max) \(ctrl.unit)."
                            return
                        }
                        typedValue = nil
                        typing = false
                        store.applyEffectParamAcrossSelection(effectType: effectType, param: paramKey, value: number)
                    }
                    .onChange(of: typing) { _, active in if !active { typedValue = nil } }
                    .onExitCommand { typedValue = nil; typing = false }
                    Text(ctrl.unit).font(.caption2)
                }
                Slider(
                    value: Binding(
                        get: { min(hi, max(lo, displayVal)) },
                        set: { draggingValue = $0 }
                    ),
                    in: lo...hi,
                    step: ctrl.step,
                    onEditingChanged: { editing in
                        if !editing, let finalVal = draggingValue {
                            draggingValue = nil
                            store.applyEffectParamAcrossSelection(effectType: effectType, param: paramKey, value: finalVal)
                        }
                    }
                )
                .controlSize(.small)
                .tint(uniform == nil ? StudioTheme.pendingAmber : StudioTheme.studioBlue)
            }
            .onChange(of: store.project?.revision) { _, _ in draggingValue = nil; typedValue = nil }
        }
    }

    // MARK: - 2. Human-in-the-Loop V4 Agent Review Panel

    private var agentReviewBody: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 10) {
                // Staged Proposals Queue
                VStack(alignment: .leading, spacing: 8) {
                    HStack {
                        Text("PROPOSALS (\(store.proposals.count))")
                            .font(.system(size: 9.5, weight: .bold))
                            .foregroundStyle(StudioTheme.textMuted)
                            .tracking(0.6)
                        Spacer()
                        if store.activeBranch == "main" {
                            Text("Original Cut · r\(store.project?.revision ?? 0)")
                                .font(.system(size: 9.5, weight: .bold, design: .monospaced))
                                .foregroundStyle(StudioTheme.timecodeGreen)
                        }
                    }

                    if store.activeBranch != "main" {
                        Text("Switch to the Original Cut to compare and approve proposals.")
                            .font(.system(size: 11))
                            .foregroundStyle(StudioTheme.textMuted)
                        Button("Review on Original Cut") { store.switchBranch("main") }
                            .controlSize(.small)
                    } else if store.proposals.isEmpty {
                        TimelineView(.periodic(from: .now, by: 30)) { tick in
                            let agent = store.grants.first { $0.active(at: tick.date) }
                            VStack(alignment: .leading, spacing: 8) {
                                if let agent {
                                    Label("\(agent.displayName) has access", systemImage: "checkmark.circle.fill")
                                        .foregroundStyle(StudioTheme.studioCyan)
                                    Text("Play agent edits on the timeline. For a proposed change, choose Preview on Timeline before deciding.")
                                } else {
                                    Text("Connect Claude, Cursor or Codex and ask for a reel. You can play the result on the timeline.")
                                }
                                Button(agent == nil ? "Connect Agent" : "Manage Access") {
                                    store.showPairingSheet = true
                                }
                                .buttonStyle(.bordered)
                                .controlSize(.small)
                            }
                            .font(.callout)
                            .foregroundStyle(StudioTheme.textSecondary)
                            .padding(.vertical, 6)
                        }
                    } else {
                        ForEach(store.proposals) { prop in
                            proposalCard(prop)
                        }
                    }
                }
            }
            .padding(10)
        }
    }

    private func proposalCard(_ prop: ProposalModel) -> some View {
        let curRev = store.project?.revision ?? 0
        let isSelected = store.selectedProposalId == prop.proposalId
        // Only this proposal's own review: a stale activeReview fetched for a
        // previously selected proposal must neither render here nor authorize
        // decisions below (ReviewResultModel.proposalId verified in StudioModels).
        let rv = (isSelected && store.activeReview?.proposalId == prop.proposalId) ? store.activeReview : nil
        let isStale = rv != nil && rv!.expectedRevision != curRev

        let (badgeText, badgeColor): (String, Color) = {
            if prop.status == "accepted" { return ("Accepted", StudioTheme.studioCyan) }
            if prop.status == "rejected" { return ("Rejected", StudioTheme.textMuted) }
            if rv?.conflict != nil { return ("Conflict", StudioTheme.dangerRed) }
            if isStale { return ("Needs Refresh", StudioTheme.dangerRed) }
            if prop.baseRevision != curRev { return ("Rebase r\(prop.baseRevision)→r\(curRev)", StudioTheme.pendingAmber) }
            return ("Awaiting Review", StudioTheme.pendingAmber)
        }()

        return VStack(alignment: .leading, spacing: 7) {
            HStack {
                Button {
                    store.selectAndReviewProposal(prop.proposalId)
                } label: {
                    Text("\(prop.proposalId) • \(prop.runId)")
                        .font(.system(size: 11.5, weight: .bold, design: .monospaced))
                        .foregroundStyle(StudioTheme.textPrimary)
                }
                .buttonStyle(.plain)
                Spacer()
                Text(badgeText)
                    .font(.system(size: 9.5, weight: .bold))
                    .foregroundStyle(badgeColor)
                    .padding(.horizontal, 7)
                    .padding(.vertical, 2)
                    .background(badgeColor.opacity(0.16), in: Capsule())
            }

            Text("Author: \(prop.author) • Staged at r\(prop.baseRevision) • tx \(prop.transactionDigest.prefix(12))…")
                .font(.system(size: 9.5, design: .monospaced))
                .foregroundStyle(StudioTheme.textSecondary)

            if prop.status == "pending" {
                if !isSelected {
                    Button("Inspect & Review") {
                        store.selectAndReviewProposal(prop.proposalId)
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                } else if let rv {
                    VStack(alignment: .leading, spacing: 4) {
                        Text("reviewDigest: \(rv.reviewDigest.prefix(20))… (rev r\(rv.expectedRevision))")
                            .font(.system(size: 9.5, design: .monospaced))
                            .foregroundStyle(StudioTheme.textSecondary)
                        if let conf = rv.conflict {
                            Text("CONFLICT: \(conf)")
                                .font(.system(size: 10, weight: .bold, design: .monospaced))
                                .foregroundStyle(StudioTheme.dangerRed)
                        }
                        if let paths = rv.paths, !paths.isEmpty {
                            Text("Paths (\(paths.count)): \(paths.prefix(3).joined(separator: ", "))")
                                .font(.system(size: 9.5, design: .monospaced))
                                .foregroundStyle(StudioTheme.textMuted)
                                .lineLimit(2)
                        }
                    }
                    .padding(6)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(StudioTheme.bgVoid, in: RoundedRectangle(cornerRadius: 4))

                    HStack(spacing: 6) {
                        Button {
                            store.compareProposalId = (store.compareProposalId == prop.proposalId) ? nil : prop.proposalId
                            store.presentCurrentFrame()
                        } label: {
                            Label(store.compareProposalId == prop.proposalId ? "Comparing" : "Wipe Compare", systemImage: "rectangle.split.2x1")
                                .font(.system(size: 10, weight: .semibold))
                        }
                        .buttonStyle(.bordered)
                        .tint(store.compareProposalId == prop.proposalId ? StudioTheme.pendingAmber : nil)
                        .controlSize(.small)

                        Button(isStale ? "Refresh Rebase" : "Re-check") {
                            store.selectAndReviewProposal(prop.proposalId)
                        }
                        .buttonStyle(.bordered)
                        .tint(isStale ? StudioTheme.pendingAmber : nil)
                        .controlSize(.small)
                    }

                    Button {
                        store.previewOnTimeline(prop.proposalId)
                    } label: {
                        Label("Preview on Timeline", systemImage: "play.rectangle")
                    }
                    .disabled(isStale || rv.conflict != nil)
                    .help("Open a playable alternate. Keep the Original Cut and proposal unchanged.")

                    HStack(spacing: 6) {
                        Button("Approve & Commit") {
                            store.decideProposal(pid: prop.proposalId, decision: "accept", reason: "Approved in OVP Studio macOS")
                        }
                        .buttonStyle(.borderedProminent)
                        .tint(StudioTheme.studioCyan)
                        .controlSize(.small)
                        .disabled(rv.conflict != nil)

                        Button("Reject…", role: .destructive) {
                            store.rejectTargetProposalId = prop.proposalId
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                    }
                }
            } else if prop.status == "accepted", let rc = prop.receipt {
                HStack {
                    Text("Committed r\(rc.revision)" + (rc.rebasedFrom.map { " (rebased from r\($0))" } ?? ""))
                        .font(.system(size: 10, weight: .semibold, design: .monospaced))
                        .foregroundStyle(StudioTheme.studioCyan)
                    Spacer()
                    Button("Selective Revert") {
                        store.recoverHistory(.run, revision: rc.revision)
                    }
                    .buttonStyle(.bordered)
                    .tint(StudioTheme.dangerRed)
                    .controlSize(.mini)
                }
            } else if let rsn = prop.reason {
                Text("Reason: \(rsn)")
                    .font(.system(size: 10))
                    .foregroundStyle(StudioTheme.textMuted)
            }
        }
        .padding(9)
        .background(StudioTheme.bgElevated, in: RoundedRectangle(cornerRadius: 6))
        .overlay(
            RoundedRectangle(cornerRadius: 6)
                .stroke(isSelected ? StudioTheme.pendingAmber : StudioTheme.border, lineWidth: isSelected ? 1.25 : 0.75)
        )
    }
}

// ============================================================================
// Live-Scrubbing Schema-Driven Effect Parameter Row with Keyframe Diamonds (◆)
// ============================================================================

private struct EffectParamSliderRow: View {
    @Bindable var store: StudioStore
    let clipId: String
    let effectId: String
    let effectType: String
    let paramKey: String
    let rawParam: AnyCodable?
    let ctrl: InspectorControlSpec
    let localFrame: Int64

    @State private var draggingValue: Double? = nil
    @State private var typedValue: String?
    @FocusState private var typing: Bool

    var body: some View {
        let evaluated = evaluateParamValue(rawParam, at: localFrame, default: ctrl.default)
        let displayVal = draggingValue ?? evaluated
        let keys = extractKeyframes(from: rawParam)
        let hasKeyAtCurrent = keys.contains { $0.at == localFrame }
        let hasAnyKeys = !keys.isEmpty

        let lo = max(ctrl.min, paramKey == "stops" ? -4.0 : (paramKey == "scale" ? 0.1 : (paramKey == "rotation" ? -180.0 : ctrl.min)))
        let hi = min(ctrl.max, paramKey == "stops" ? 4.0 : (paramKey == "scale" ? 3.0 : (paramKey == "rotation" ? 180.0 : ctrl.max)))

        VStack(alignment: .leading, spacing: 3) {
            HStack(spacing: 5) {
                Text(paramKey)
                    .font(.system(size: 10.5, weight: .medium))
                    .foregroundStyle(StudioTheme.textSecondary)

                Spacer()

                TextField(paramKey, text: Binding(
                    get: { typedValue ?? String(format: "%.4g", displayVal) },
                    set: { typedValue = $0 }
                ))
                .focused($typing)
                .font(.system(size: 11, design: .monospaced))
                .textFieldStyle(.roundedBorder).frame(width: 68)
                .accessibilityLabel("\(paramKey) in \(ctrl.unit)")
                .onSubmit {
                    guard let text = typedValue else { return }
                    guard let number = Double(text.replacingOccurrences(of: ",", with: ".")),
                          number.isFinite, number >= ctrl.min, number <= ctrl.max else {
                        store.errorMessage = "Enter a value from \(ctrl.min) to \(ctrl.max) \(ctrl.unit)."
                        return
                    }
                    typedValue = nil
                    typing = false
                    store.setParamValueSmart(clipId: clipId, effectId: effectId, param: paramKey, value: number)
                }
                .onChange(of: typing) { _, active in if !active { typedValue = nil } }
                .onChange(of: clipId) { _, _ in typedValue = nil }
                .onExitCommand { typedValue = nil; typing = false }
                Text(ctrl.unit).font(.caption2)

                // Keyframe Navigation (< ◆ >)
                HStack(spacing: 2) {
                    if hasAnyKeys {
                        Button {
                            store.jumpToAdjacentKeyframe(clipId: clipId, effectId: effectId, param: paramKey, direction: -1)
                        } label: {
                            Image(systemName: "chevron.left")
                                .font(.system(size: 8.5, weight: .bold))
                                .foregroundStyle(StudioTheme.textSecondary)
                        }
                        .buttonStyle(.plain)
                        .help("Previous Keyframe")
                    }

                    Button {
                        store.toggleKeyframe(clipId: clipId, effectId: effectId, param: paramKey, defaultValue: ctrl.default)
                    } label: {
                        Image(systemName: hasKeyAtCurrent ? "diamond.fill" : "diamond")
                            .font(.system(size: 9.5, weight: .bold))
                            .foregroundStyle(hasKeyAtCurrent ? StudioTheme.studioCyan : (hasAnyKeys ? StudioTheme.pendingAmber : StudioTheme.textMuted))
                    }
                    .buttonStyle(.plain)
                    .help(hasKeyAtCurrent ? "Remove Keyframe at f\(localFrame)" : "Add Keyframe at f\(localFrame)")

                    if hasAnyKeys {
                        Button {
                            store.jumpToAdjacentKeyframe(clipId: clipId, effectId: effectId, param: paramKey, direction: 1)
                        } label: {
                            Image(systemName: "chevron.right")
                                .font(.system(size: 8.5, weight: .bold))
                                .foregroundStyle(StudioTheme.textSecondary)
                        }
                        .buttonStyle(.plain)
                        .help("Next Keyframe")
                    }
                }

                // Reset parameter to schema default
                Button {
                    draggingValue = nil
                    store.setParamValueSmart(clipId: clipId, effectId: effectId, param: paramKey, value: ctrl.default)
                } label: {
                    Image(systemName: "arrow.counterclockwise")
                        .font(.system(size: 8.5))
                        .foregroundStyle(StudioTheme.textMuted)
                }
                .buttonStyle(.plain)
                .help("Reset \(paramKey) to \(ctrl.default)")
            }

            Slider(
                value: Binding(
                    get: { min(hi, max(lo, displayVal)) },
                    set: { next in
                        draggingValue = next
                        store.previewLiveEffect(
                            clipId: clipId,
                            effectType: effectType,
                            effectId: effectId,
                            params: [paramKey: next]
                        )
                    }
                ),
                in: lo...hi,
                step: ctrl.step,
                onEditingChanged: { editing in
                    if !editing, let finalVal = draggingValue {
                        draggingValue = nil
                        store.setParamValueSmart(clipId: clipId, effectId: effectId, param: paramKey, value: finalVal)
                    }
                }
            )
            .controlSize(.small)
            .tint(hasKeyAtCurrent ? StudioTheme.studioCyan : StudioTheme.studioBlue)
        }
    }
}

// ============================================================================
// Inline CoreText Vector Title Editor Card (Track #3)
// ============================================================================

private struct TitleClipEditorCard: View {
    @Bindable var store: StudioStore
    let clipId: String
    let initialText: String
    let styleId: String
    let style: TextStyleModel

    @State private var text: String = ""
    @State private var family: String = "OVP Manrope"
    @State private var sizePx: Double = 64
    @State private var rgba: String = "#FFFFFFFF"
    @State private var align: String = "center"
    @State private var loadedClipId: String = ""

    private let colorSwatches: [(String, Color)] = [
        ("#FFFFFFFF", .white),
        ("#FAC333FF", StudioTheme.pendingAmber),
        ("#26E0B8FF", StudioTheme.studioCyan),
        ("#3CA2F5FF", StudioTheme.studioBlue),
        ("#F54147FF", StudioTheme.dangerRed),
    ]

    var body: some View {
        VStack(alignment: .leading, spacing: 7) {
            HStack {
                Label("CORETEXT VECTOR TITLE", systemImage: "textformat")
                    .font(.system(size: 9.5, weight: .bold))
                    .foregroundStyle(StudioTheme.studioCyan)
                    .tracking(0.6)
                Spacer()
                Button("Update") {
                    let nextStyle = TextStyleModel(
                        family: family,
                        fontHash: style.fontHash,
                        sizePx: sizePx,
                        rgba: rgba,
                        align: align
                    )
                    store.updateTitleClip(clipId: clipId, newText: text, styleId: styleId, style: nextStyle)
                }
                .buttonStyle(.borderedProminent)
                .tint(StudioTheme.studioCyan)
                .controlSize(.mini)
            }

            TextField("Title Text", text: $text, axis: .vertical)
                .textFieldStyle(.roundedBorder)
                .font(.system(size: 12, weight: .semibold))
                .lineLimit(2...4)

            HStack {
                Picker("Font", selection: $family) {
                    Text("OVP Manrope (portable)").tag("OVP Manrope")
                    Text("Helvetica Neue Bold").tag("HelveticaNeue-Bold")
                    Text("SF Pro Display Bold").tag("SFProDisplay-Bold")
                    Text("Avenir Next Heavy").tag("AvenirNext-Heavy")
                    Text("Georgia Bold").tag("Georgia-Bold")
                    Text("Menlo Bold").tag("Menlo-Bold")
                }
                .labelsHidden()
                .controlSize(.small)

                Picker("Align", selection: $align) {
                    Text("L").tag("left")
                    Text("C").tag("center")
                    Text("R").tag("right")
                }
                .pickerStyle(.segmented)
                .controlSize(.mini)
                .frame(width: 82)
            }

            HStack(spacing: 6) {
                Text("Size \(Int(sizePx))px")
                    .font(.system(size: 10, design: .monospaced))
                    .foregroundStyle(StudioTheme.textSecondary)
                Slider(value: $sizePx, in: 20...180, step: 2)
                    .controlSize(.small)
                    .tint(StudioTheme.studioBlue)
            }

            HStack(spacing: 6) {
                Text("Color")
                    .font(.system(size: 10))
                    .foregroundStyle(StudioTheme.textSecondary)
                ForEach(colorSwatches, id: \.0) { hex, col in
                    Button { rgba = hex } label: {
                        Circle()
                            .fill(col)
                            .frame(width: 15, height: 15)
                            .overlay(Circle().stroke(rgba == hex ? StudioTheme.studioCyan : Color.white.opacity(0.25), lineWidth: rgba == hex ? 2 : 1))
                    }
                    .buttonStyle(.plain)
                }
            }
        }
        .padding(10)
        .background(StudioTheme.bgElevated, in: RoundedRectangle(cornerRadius: 6))
        .overlay(RoundedRectangle(cornerRadius: 6).stroke(StudioTheme.studioCyan.opacity(0.45), lineWidth: 0.75))
        .onAppear { syncIfNeeded() }
        .onChange(of: clipId) { _, _ in syncIfNeeded() }
    }

    private func syncIfNeeded() {
        guard loadedClipId != clipId else { return }
        loadedClipId = clipId
        text = initialText
        family = style.family
        sizePx = style.sizePx
        rgba = style.rgba
        align = style.align
    }
}

// ============================================================================
// V4 Typed Timing Entry (§2.2–§2.3): head / tail / length + timecode for video,
// sample-level entry for isolated audio. Drafts commit on Return through the
// linked-edit store methods (store.trimClip); Escape discards the draft and
// focus loss never commits (V4 §2.2).
// ============================================================================

private func parseVideoTimecodeToFrame(_ text: String, fps: WireRational) -> Int64? {
    let t = text.trimmingCharacters(in: .whitespacesAndNewlines)
    if let v = Int64(t), (0...9_007_199_254_740_991).contains(v) { return v }
    let parts = t.split(separator: ":").map(String.init)
    guard parts.count == 3 || parts.count == 4 else { return nil }
    let nums = parts.compactMap { Int64($0) }
    guard nums.count == parts.count, nums[0] >= 0, nums[0] <= 99999 else { return nil }
    let nominal = max(1, Int((Double(fps.n) / Double(max(1, fps.d))).rounded()))
    guard nominal <= 1_000_000 else { return nil }
    if nums.count == 4 {
        guard nums[1] >= 0 && nums[1] < 60 && nums[2] >= 0 && nums[2] < 60 && nums[3] >= 0 && nums[3] < Int64(nominal) else { return nil }
        return ((nums[0] * 3600 + nums[1] * 60 + nums[2]) * Int64(nominal)) + nums[3]
    }
    guard nums[1] >= 0 && nums[1] < 60 && nums[2] >= 0 && nums[2] < Int64(nominal) else { return nil }
    return ((nums[0] * 60 + nums[1]) * Int64(nominal)) + nums[2]
}

private struct ClipTimingEditorCard: View {
    @Bindable var store: StudioStore
    let clipId: String
    let clip: ClipModel
    let seq: SequenceModel
    let track: TrackModel?
    let isAudio: Bool

    @State private var headText = ""
    @State private var tailText = ""
    @State private var lengthText = ""
    @State private var timecodeText = ""
    @State private var localError: String?
    @FocusState private var focused: Field?

    private enum Field: Hashable { case head, tail, length, timecode }

    private var isIsolatedAudio: Bool { isAudio && (clip.linkGroup == nil || !store.linkSelectionEnabled) }
    private var bounds: (start: Int64, end: Int64) { clipFrameBounds(clip, in: seq) }
    private var unitName: String { isIsolatedAudio ? "SAMPLES (48 kHz NATIVE)" : "FRAMES" }

    var body: some View {
        let b = bounds
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text("TIMING (TYPED ENTRY)")
                    .font(.system(size: 9.5, weight: .bold))
                    .foregroundStyle(StudioTheme.textMuted)
                    .tracking(0.6)
                Spacer()
                Text(unitName)
                    .font(.system(size: 8.5, weight: .bold, design: .monospaced))
                    .foregroundStyle(StudioTheme.studioCyan)
                    .padding(.horizontal, 5)
                    .padding(.vertical, 1)
                    .background(StudioTheme.studioCyan.opacity(0.14), in: Capsule())
            }

            if isIsolatedAudio {
                entryRow(label: "Head", text: $headText, field: .head, unit: "smp", help: "Head in native 48 kHz samples — Return commits, Esc discards")
                entryRow(label: "Tail", text: $tailText, field: .tail, unit: "smp excl", help: "Exclusive tail in native samples — Return commits, Esc discards")
                entryRow(label: "Length", text: $lengthText, field: .length, unit: "smp", help: "Length in native samples — Return commits, Esc discards")
                Text("≈ f\(sampleToFrame(clip.start, fps: seq.fps)) → f\(sampleToFrame(clip.start + clip.length, fps: seq.fps)) (frame domain)")
                    .font(.system(size: 9.5, design: .monospaced))
                    .foregroundStyle(StudioTheme.textMuted)
            } else {
                entryRow(label: "Head", text: $headText, field: .head, unit: "f", help: "Head frame — Return commits a linked trim, Esc discards")
                entryRow(label: "Tail", text: $tailText, field: .tail, unit: "f excl", help: "Exclusive tail frame — Return commits a linked trim, Esc discards")
                entryRow(label: "Length", text: $lengthText, field: .length, unit: "f", help: "Length in frames — Return commits a linked tail trim, Esc discards")
                entryRow(label: "Tail TC", text: $timecodeText, field: .timecode, unit: formatSmpte(max(0, b.end - 1), fps: seq.fps), help: "Exclusive tail as SMPTE HH:MM:SS:FF or plain frames — Return commits, Esc discards")
                if isAudio {
                    Text("Linked audio — trims follow video via linked edit (group \(clip.linkGroup ?? "")).")
                        .font(.system(size: 10))
                        .foregroundStyle(StudioTheme.pendingAmber)
                }
            }

            if let err = localError {
                Text(err)
                    .font(.system(size: 10, weight: .medium, design: .monospaced))
                    .foregroundStyle(StudioTheme.dangerRed)
            }

            Text("Return commits via linked edit • Esc discards • focus loss never commits")
                .font(.system(size: 9.5))
                .foregroundStyle(StudioTheme.textMuted)
        }
        .padding(10)
        .background(StudioTheme.bgElevated, in: RoundedRectangle(cornerRadius: 6))
        .overlay(RoundedRectangle(cornerRadius: 6).stroke(StudioTheme.border, lineWidth: 0.75))
        .onAppear { seed(force: true) }
        .onChange(of: clipId) { _, _ in seed() }
        .onChange(of: clip.start) { _, _ in seed() }
        .onChange(of: clip.length) { _, _ in seed() }
    }

    private func entryRow(label: String, text: Binding<String>, field: Field, unit: String, help: String) -> some View {
        HStack(spacing: 6) {
            Text(label)
                .font(.system(size: 10))
                .foregroundStyle(StudioTheme.textSecondary)
                .frame(width: 52, alignment: .leading)
            TextField(unit, text: text)
                .textFieldStyle(.roundedBorder)
                .font(.system(size: 11, design: .monospaced))
                .focused($focused, equals: field)
                .onSubmit { commit(field) }
                .frame(maxWidth: .infinity)
            Text(unit)
                .font(.system(size: 9, weight: .bold, design: .monospaced))
                .foregroundStyle(StudioTheme.textMuted)
        }
        .onKeyPress(.escape) {
            discard()
            return .handled
        }
        .help(help)
        .accessibilityLabel("\(label) timing entry")
        .accessibilityHint(help)
    }

    private func seed(force: Bool = false) {
        guard force || focused == nil else { return }
        let b = bounds
        if isIsolatedAudio {
            headText = "\(clip.start)"
            tailText = "\(clip.start + clip.length)"
            lengthText = "\(clip.length)"
        } else {
            headText = "\(b.start)"
            tailText = "\(b.end)"
            lengthText = "\(b.end - b.start)"
        }
        timecodeText = formatSmpte(max(0, b.end), fps: seq.fps)
        localError = nil
    }

    private func discard() {
        seed(force: true)
        focused = nil
    }

    private func commit(_ field: Field) {
        let b = bounds
        if field == .timecode {
            guard let v = parseVideoTimecodeToFrame(timecodeText, fps: seq.fps) else {
                localError = "Timecode must be HH:MM:SS:FF or frames"
                return
            }
            let delta = v - b.end
            guard delta != 0 else { focused = nil; return }
            store.trimClip(clipId: clipId, edge: "tail", deltaFrames: delta)
            afterCommit()
            return
        }
        let raw: String
        switch field {
        case .head: raw = headText
        case .tail: raw = tailText
        case .length: raw = lengthText
        case .timecode: raw = ""
        }
        guard let v = Int64(raw.trimmingCharacters(in: .whitespacesAndNewlines)), (0...9_007_199_254_740_991).contains(v) else {
            localError = "Must be an integer (\(isIsolatedAudio ? "samples" : "frames"))"
            return
        }
        guard field != .length || v > 0 else { localError = "Length must be positive"; return }
        let edge = field == .head ? "head" : "tail"
        if isIsolatedAudio {
            let to = field == .length ? clip.start + v : v
            store.commitOperations(description: "Trim sound in samples", operations: [[
                "op": "clip.trim", "sequenceId": store.project?.mainSequenceId ?? "main", "clipId": clipId,
                "edge": edge, "to": to, "mode": store.rippleMode ? "ripple" : "place"
            ]])
        } else {
            let delta = v - (field == .head ? b.start : field == .tail ? b.end : b.end - b.start)
            guard delta != 0 else { focused = nil; return }
            store.trimClip(clipId: clipId, edge: edge, deltaFrames: delta)
        }
        afterCommit()
    }

    private func afterCommit() {
        if let err = store.errorMessage, !err.isEmpty {
            localError = err
        } else {
            localError = nil
            focused = nil
        }
    }
}
