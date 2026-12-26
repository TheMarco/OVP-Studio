import SwiftUI
import AppKit
import UniformTypeIdentifiers

// ============================================================================
// 1. Checked Master Export Sheet (Metal RGBA16F + 48 kHz PCM + ffprobe Check)
// ============================================================================

struct ExportStudioSheetView: View {
    @Bindable var store: StudioStore
    @Environment(\.dismiss) private var dismiss
    @State private var preset: String = "master-sdr"
    @State private var outPath: String = NSHomeDirectory() + "/Desktop/OVP-Master-Export.mov"

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack {
                Label("Checked Master Export", systemImage: "film.stack")
                    .font(.system(size: 15, weight: .bold))
                    .foregroundStyle(StudioTheme.textPrimary)
                Spacer()
                Button("Close") { dismiss() }
                    .keyboardShortcut(.cancelAction)
            }

            if let pf = store.preflight {
                VStack(alignment: .leading, spacing: 6) {
                    HStack {
                        Image(systemName: "checkmark.seal.fill")
                            .foregroundStyle(StudioTheme.studioCyan)
                        Text("Preflight Passed — SHA-256 Verified & Zero Placeholders")
                            .font(.system(size: 11.5, weight: .semibold))
                            .foregroundStyle(StudioTheme.studioCyan)
                    }
                    Text("Frames: \(pf.totalFrames)  •  Audio: \(pf.totalAudioSamples) samples @ 48 kHz  •  Assets: \(pf.verifiedAssets.joined(separator: ", "))")
                        .font(.system(size: 10.5, design: .monospaced))
                        .foregroundStyle(StudioTheme.textSecondary)
                    Text("Render Digest: \(pf.renderDigest.prefix(24))…")
                        .font(.system(size: 10, design: .monospaced))
                        .foregroundStyle(StudioTheme.textMuted)
                }
                .padding(10)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(StudioTheme.bgVoid, in: RoundedRectangle(cornerRadius: 6))
                .overlay(RoundedRectangle(cornerRadius: 6).stroke(StudioTheme.studioCyan.opacity(0.45), lineWidth: 1))
            }

            VStack(alignment: .leading, spacing: 6) {
                Text("Delivery Preset")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(StudioTheme.textSecondary)
                Picker("Preset", selection: $preset) {
                    Text("Master SDR — H.264 Rec.709 1-1-1 + 48 kHz AAC (.mov)").tag("master-sdr")
                    Text("Apple ProRes 422 HQ Mezzanine + 48 kHz PCM24 (.mov)").tag("prores-mezzanine")
                    Text("Experimental HDR10 PQ — HEVC 10-bit BT.2020 ST 2084 + 48 kHz AAC (.mov)").tag("master-hdr-pq10")
                    Text("Experimental HDR HLG — HEVC 10-bit BT.2020 ARIB STD-B67 + 48 kHz AAC (.mov)").tag("master-hdr-hlg10")
                    Text("Lossless PNG-in-MOV Verification Oracle (.mov)").tag("lossless-png-mov")
                }
                .pickerStyle(.radioGroup)
                .labelsHidden()
            }

            VStack(alignment: .leading, spacing: 6) {
                Text("Output File (Atomic Write + ffprobe Verification)")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(StudioTheme.textSecondary)
                HStack {
                    TextField("Output Path", text: $outPath)
                        .textFieldStyle(.roundedBorder)
                        .font(.system(size: 11.5, design: .monospaced))
                    Button("Choose…") {
                        let panel = NSSavePanel()
                        panel.allowedContentTypes = [.quickTimeMovie, .mpeg4Movie]
                        panel.nameFieldStringValue = URL(fileURLWithPath: outPath).lastPathComponent
                        if panel.runModal() == .OK, let u = panel.url {
                            outPath = u.path
                        }
                    }
                }
            }

            if let rep = store.exportReport {
                VStack(alignment: .leading, spacing: 5) {
                    HStack {
                        Image(systemName: "checkmark.circle.fill")
                            .foregroundStyle(StudioTheme.meterGreen)
                        Text("Export Verified (\(rep.verifiedDecodedFrames)/\(rep.frames) frames in \(rep.elapsedMs) ms)")
                            .font(.system(size: 11.5, weight: .bold))
                            .foregroundStyle(StudioTheme.meterGreen)
                    }
                    Text("\(rep.outputPath) • \(rep.gpuDevice)")
                        .font(.system(size: 10, design: .monospaced))
                        .foregroundStyle(StudioTheme.textSecondary)
                        .lineLimit(2)
                    Button("Reveal in Finder") {
                        NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: rep.outputPath)])
                    }
                    .controlSize(.small)
                }
                .padding(10)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(StudioTheme.meterGreen.opacity(0.12), in: RoundedRectangle(cornerRadius: 6))
            }

            Spacer(minLength: 4)

            HStack {
                if store.isExporting {
                    ProgressView(value: Double(store.exportProgress), total: 100).frame(width: 100)
                    Button("Cancel export") { store.cancelExport() }
                    Text(store.exportProgress == 100 ? "Verifying…" : "\(store.exportProgress)%")
                        .font(.system(size: 11))
                        .foregroundStyle(StudioTheme.textSecondary)
                }
                Spacer()
                Button("Render Checked Master") {
                    store.runExport(preset: preset, outPath: outPath)
                }
                .buttonStyle(.borderedProminent)
                .tint(StudioTheme.studioBlue)
                .disabled(store.isExporting || store.preflight == nil)
            }
        }
        .padding(18)
        .frame(width: 540, height: 470)
        .background(StudioTheme.bgPanel)
    }
}

// ============================================================================
// 2. MCP Agent Pairing & Token Revocation Sheet
// ============================================================================

struct PairingSheetView: View {
    @Bindable var store: StudioStore
    @Environment(\.dismiss) private var dismiss
    @State private var actor: String = "claude-editor"
    @State private var ttlMinutes: Int = 60

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Label("MCP Agent Pairing & Grants", systemImage: "key.horizontal.fill")
                    .font(.system(size: 15, weight: .bold))
                Spacer()
                HStack(spacing: 4) {
                    Circle()
                        .fill(store.externalWalSyncActive ? StudioTheme.studioCyan : StudioTheme.textMuted)
                        .frame(width: 6, height: 6)
                    Text("WAL Live Sync")
                        .font(.system(size: 9.5, weight: .semibold, design: .monospaced))
                        .foregroundStyle(StudioTheme.studioCyan)
                }
                .padding(.horizontal, 7)
                .padding(.vertical, 3)
                .background(StudioTheme.studioCyan.opacity(0.12), in: Capsule())
                Button("Done") { dismiss() }
            }

            Text("Pair a trusted local client with \(store.project?.name ?? "this project"). It may read, preview, stage proposals and edit private branches. Keychain stores its credentials. Confirm in the adapter within five minutes.")
                .font(.system(size: 11.5))
                .foregroundStyle(StudioTheme.textSecondary)

            HStack(spacing: 8) {
                TextField("Agent Actor", text: $actor)
                    .textFieldStyle(.roundedBorder)
                Stepper("TTL: \(ttlMinutes)m", value: $ttlMinutes, in: 5...1440, step: 15)
                    .fixedSize()
                Button("Start Pairing") {
                    if !actor.trimmingCharacters(in: .whitespaces).isEmpty {
                        store.createAgentGrant(actor: actor.trimmingCharacters(in: .whitespaces), ttlMinutes: Int64(ttlMinutes))
                    }
                }
                .buttonStyle(.borderedProminent)
                .tint(StudioTheme.studioCyan)
            }

            ScrollView {
                VStack(spacing: 8) {
                    ForEach(store.grants) { g in
                        VStack(alignment: .leading, spacing: 4) {
                            HStack {
                                Text(g.actor)
                                    .font(.system(size: 12, weight: .bold, design: .monospaced))
                                Spacer()
                                Text(g.revoked ? "Revoked" : (g.pending ? "Awaiting confirmation" : "Paired Agent"))
                                    .font(.system(size: 9.5, weight: .bold))
                                    .foregroundStyle(g.revoked ? StudioTheme.dangerRed : (g.actor == "human" ? StudioTheme.studioCyan : StudioTheme.pendingAmber))
                                if g.actor != "human" && !g.revoked {
                                    Button {
                                        store.copyMcpConfig(for: g.pairingId)
                                    } label: {
                                        Label("Copy MCP Config", systemImage: "doc.on.doc")
                                            .font(.system(size: 9.5, weight: .semibold))
                                    }
                                    .buttonStyle(.bordered)
                                    .tint(StudioTheme.studioCyan)
                                    .controlSize(.mini)

                                    Button("Revoke", role: .destructive) {
                                        store.revokeAgentGrant(pairingId: g.pairingId)
                                    }
                                    .buttonStyle(.bordered)
                                    .controlSize(.mini)
                                }
                            }
                            if g.pending, let issued = store.newPairing, issued.id == g.id, let code = issued.challenge {
                                Text("Enter \(code) in the trusted adapter within five minutes.")
                                    .font(.system(.callout, design: .monospaced).bold()).textSelection(.enabled)
                                Text("Run ovp-mcp with the copied configuration’s arguments and add --confirm-pairing once.")
                                    .font(.caption)
                                Button("Refresh pairing status") { store.refreshAll() }
                            }
                            Text("Pairing ID \(g.pairingId)")
                                .font(.system(size: 10, design: .monospaced))
                                .foregroundStyle(StudioTheme.textSecondary)
                                .textSelection(.enabled)
                            Text("Capabilities: \(g.capabilities.joined(separator: ", "))")
                                .font(.system(size: 9.5))
                                .foregroundStyle(StudioTheme.textMuted)
                        }
                        .padding(9)
                        .background(StudioTheme.bgElevated, in: RoundedRectangle(cornerRadius: 6))
                    }
                }
            }
        }
        .padding(18)
        .frame(width: 580, height: 420)
        .background(StudioTheme.bgPanel)
    }
}

// ============================================================================
// 3. New Private Branch & Reject Reason Sheets
// ============================================================================

struct NewBranchSheetView: View {
    @Bindable var store: StudioStore
    @Environment(\.dismiss) private var dismiss
    @State private var branchId: String = "cut-tight-alt"

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Create Private Editorial Branch")
                .font(.system(size: 14, weight: .bold))
            TextField("Branch ID (e.g. cut-tight-alt)", text: $branchId)
                .textFieldStyle(.roundedBorder)
                .font(.system(size: 12, design: .monospaced))
            HStack {
                Spacer()
                Button("Cancel") { dismiss() }
                Button("Create Branch") {
                    let clean = branchId.trimmingCharacters(in: .whitespaces)
                    if !clean.isEmpty {
                        store.createBranch(clean)
                        dismiss()
                    }
                }
                .buttonStyle(.borderedProminent)
                .tint(StudioTheme.studioCyan)
            }
        }
        .padding(18)
        .frame(width: 380)
        .background(StudioTheme.bgPanel)
    }
}

struct RejectProposalSheetView: View {
    @Bindable var store: StudioStore
    let proposalId: String
    @Environment(\.dismiss) private var dismiss
    @State private var reason: String = "Pacing feels tight — keep opening breath intact."

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Reject Proposal \(proposalId)")
                .font(.system(size: 14, weight: .bold))
            Text("Rejection reason (recorded in SQLite WAL audit log):")
                .font(.system(size: 11))
                .foregroundStyle(StudioTheme.textSecondary)
            TextEditor(text: $reason)
                .font(.system(size: 12))
                .frame(height: 76)
                .scrollContentBackground(.hidden)
                .padding(6)
                .background(StudioTheme.bgVoid, in: RoundedRectangle(cornerRadius: 5))
            HStack {
                Spacer()
                Button("Cancel") {
                    store.rejectTargetProposalId = nil
                    dismiss()
                }
                Button("Reject Proposal", role: .destructive) {
                    store.decideProposal(pid: proposalId, decision: "reject", reason: reason)
                    store.rejectTargetProposalId = nil
                    dismiss()
                }
                .buttonStyle(.borderedProminent)
                .tint(StudioTheme.dangerRed)
            }
        }
        .padding(18)
        .frame(width: 420)
        .background(StudioTheme.bgPanel)
    }
}

// ============================================================================
// 4. Insert CoreText Vector Title Sheet (Track #3)
// ============================================================================

struct AddTitleSheetView: View {
    @Bindable var store: StudioStore
    @Environment(\.dismiss) private var dismiss

    @State private var text: String = "OVP STUDIO — LINEAR METAL"
    @State private var family: String = "HelveticaNeue-Bold"
    @State private var sizePx: Double = 64
    @State private var rgbaHex: String = "#FFFFFFFF"
    @State private var align: String = "center"
    @State private var durationFrames: Int = 72

    private let colorSwatches: [(String, String, Color)] = [
        ("White", "#FFFFFFFF", .white),
        ("Amber", "#FAC333FF", StudioTheme.pendingAmber),
        ("Cyan", "#26E0B8FF", StudioTheme.studioCyan),
        ("Azure", "#3CA2F5FF", StudioTheme.studioBlue),
        ("Red", "#F54147FF", StudioTheme.dangerRed),
    ]

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Label("Insert CoreText Vector Title", systemImage: "textformat")
                    .font(.system(size: 15, weight: .bold))
                Spacer()
                Button("Cancel") { dismiss() }
                    .keyboardShortcut(.cancelAction)
            }

            Text("Rasters anti-aliased Retina typography natively via Apple CoreText and composites in linear RGBA16F Metal on the overlay track.")
                .font(.system(size: 11))
                .foregroundStyle(StudioTheme.textSecondary)

            TextEditor(text: $text)
                .font(.system(size: 13, weight: .bold))
                .frame(height: 68)
                .scrollContentBackground(.hidden)
                .padding(6)
                .background(StudioTheme.bgVoid, in: RoundedRectangle(cornerRadius: 6))

            HStack(spacing: 10) {
                VStack(alignment: .leading, spacing: 4) {
                    Text("Font Family").font(.system(size: 10, weight: .semibold)).foregroundStyle(StudioTheme.textSecondary)
                    Picker("Font", selection: $family) {
                        Text("Helvetica Neue Bold").tag("HelveticaNeue-Bold")
                        Text("SF Pro Display Bold").tag("SFProDisplay-Bold")
                        Text("Avenir Next Heavy").tag("AvenirNext-Heavy")
                        Text("Georgia Bold").tag("Georgia-Bold")
                        Text("Menlo Bold").tag("Menlo-Bold")
                    }
                    .labelsHidden()
                }
                VStack(alignment: .leading, spacing: 4) {
                    Text("Alignment").font(.system(size: 10, weight: .semibold)).foregroundStyle(StudioTheme.textSecondary)
                    Picker("Align", selection: $align) {
                        Text("Left").tag("left")
                        Text("Center").tag("center")
                        Text("Right").tag("right")
                    }
                    .pickerStyle(.segmented)
                    .labelsHidden()
                }
            }

            HStack(spacing: 14) {
                VStack(alignment: .leading, spacing: 4) {
                    Text("Font Size: \(Int(sizePx)) px")
                        .font(.system(size: 10, weight: .semibold, design: .monospaced))
                        .foregroundStyle(StudioTheme.textSecondary)
                    Slider(value: $sizePx, in: 24...160, step: 4)
                        .tint(StudioTheme.studioBlue)
                }
                VStack(alignment: .leading, spacing: 4) {
                    Text("Duration: \(durationFrames) frames")
                        .font(.system(size: 10, weight: .semibold, design: .monospaced))
                        .foregroundStyle(StudioTheme.textSecondary)
                    Stepper("\(durationFrames) f", value: $durationFrames, in: 12...480, step: 12)
                        .labelsHidden()
                }
            }

            HStack(spacing: 8) {
                Text("Color:")
                    .font(.system(size: 10.5, weight: .semibold))
                    .foregroundStyle(StudioTheme.textSecondary)
                ForEach(colorSwatches, id: \.1) { name, hex, col in
                    Button { rgbaHex = hex } label: {
                        HStack(spacing: 4) {
                            Circle().fill(col).frame(width: 11, height: 11)
                            Text(name).font(.system(size: 10))
                        }
                        .padding(.horizontal, 7)
                        .padding(.vertical, 3)
                        .background(rgbaHex == hex ? StudioTheme.studioCyan.opacity(0.22) : StudioTheme.bgElevated, in: Capsule())
                        .overlay(Capsule().stroke(rgbaHex == hex ? StudioTheme.studioCyan : StudioTheme.border, lineWidth: 0.75))
                    }
                    .buttonStyle(.plain)
                }
            }

            Spacer(minLength: 4)

            HStack {
                Spacer()
                Button("Insert Title at Playhead") {
                    store.addTitleClip(
                        text: text,
                        family: family,
                        sizePx: sizePx,
                        rgbaHex: rgbaHex,
                        align: align,
                        durationFrames: Int64(durationFrames)
                    )
                    dismiss()
                }
                .buttonStyle(.borderedProminent)
                .tint(StudioTheme.studioCyan)
                .disabled(text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
        }
        .padding(18)
        .frame(width: 500, height: 350)
        .background(StudioTheme.bgPanel)
    }
}

// ============================================================================
// 5. P5 Timeline Interchange Loss Report Sheet (OTIO / FCPXML / CMX 3600 EDL)
// ============================================================================

struct LossReportSheetView: View {
    let report: LossReportModel
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Label("Interchange Loss Report (\(report.format.uppercased()) \(report.direction))", systemImage: "doc.text.magnifyingglass")
                    .font(.system(size: 14, weight: .bold))
                Spacer()
                Button("Done") { dismiss() }
                    .keyboardShortcut(.cancelAction)
            }

            HStack(spacing: 10) {
                statPill("Tracks", "\(report.preservedTracks)")
                statPill("Clips", "\(report.preservedClips)")
                statPill("Transitions", "\(report.preservedTransitions)")
                statPill("Markers", "\(report.preservedMarkers)")
                statPill("Loss Notices", "\(report.losses.count)", accent: report.losses.isEmpty ? StudioTheme.studioCyan : StudioTheme.pendingAmber)
            }

            if report.losses.isEmpty {
                Text("Zero translation losses — all timeline constructs mapped cleanly.")
                    .font(.system(size: 11.5))
                    .foregroundStyle(StudioTheme.studioCyan)
                    .padding(10)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(StudioTheme.studioCyan.opacity(0.12), in: RoundedRectangle(cornerRadius: 6))
            } else {
                ScrollView {
                    VStack(alignment: .leading, spacing: 6) {
                        ForEach(report.losses) { entry in
                            let col: Color = entry.severity == "dropped"
                                ? StudioTheme.dangerRed
                                : (entry.severity == "approximated" ? StudioTheme.pendingAmber : StudioTheme.studioBlue)
                            VStack(alignment: .leading, spacing: 3) {
                                HStack {
                                    Text(entry.severity.uppercased())
                                        .font(.system(size: 8.5, weight: .black, design: .monospaced))
                                        .foregroundStyle(col)
                                    Text(entry.feature)
                                        .font(.system(size: 10.5, weight: .bold, design: .monospaced))
                                        .foregroundStyle(StudioTheme.textPrimary)
                                    Spacer()
                                    Text(entry.path)
                                        .font(.system(size: 9, design: .monospaced))
                                        .foregroundStyle(StudioTheme.textMuted)
                                        .lineLimit(1)
                                }
                                Text(entry.detail)
                                    .font(.system(size: 10.5))
                                    .foregroundStyle(StudioTheme.textSecondary)
                            }
                            .padding(8)
                            .background(StudioTheme.bgElevated, in: RoundedRectangle(cornerRadius: 5))
                            .overlay(RoundedRectangle(cornerRadius: 5).stroke(col.opacity(0.45), lineWidth: 0.75))
                        }
                    }
                }
            }
        }
        .padding(18)
        .frame(width: 560, height: 390)
        .background(StudioTheme.bgPanel)
    }

    private func statPill(_ label: String, _ value: String, accent: Color = StudioTheme.studioCyan) -> some View {
        VStack(spacing: 2) {
            Text(label).font(.system(size: 8.5, weight: .bold)).foregroundStyle(StudioTheme.textMuted)
            Text(value).font(.system(size: 13, weight: .bold, design: .monospaced)).foregroundStyle(accent)
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 6)
        .background(StudioTheme.bgVoid, in: RoundedRectangle(cornerRadius: 5))
    }
}

// ============================================================================
// 6. Suite Pipeline Sheet (OpenColorIO, local analysis and verified plugins)
// ============================================================================

struct SuitePipelineSheetView: View {
    @Bindable var store: StudioStore
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack {
                Label("OCIO Color, Local Analysis & Verified Plugins", systemImage: "puzzlepiece.extension.fill")
                    .font(.system(size: 14.5, weight: .bold))
                Spacer()
                Button("Done") { dismiss() }
                    .keyboardShortcut(.cancelAction)
            }

            // 1. OpenColorIO Config Card
            VStack(alignment: .leading, spacing: 6) {
                HStack {
                    Text("OPENCOLORIO (OCIO) DISPLAY / VIEW")
                        .font(.system(size: 9.5, weight: .bold))
                        .foregroundStyle(StudioTheme.studioCyan)
                    Spacer()
                    Button("Load .ocio Config…") { store.loadOcioConfigPanel() }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                }
                if let ocio = store.ocioInfo {
                    Text("v\(ocio.profileVersion) • \(ocio.display) / \(ocio.view) • LUT: \(ocio.lutLoaded ? "Active on Metal" : "Pass-through") • sha256: \(ocio.configHash.prefix(16))…")
                        .font(.system(size: 10, design: .monospaced))
                        .foregroundStyle(StudioTheme.timecodeGreen)
                } else {
                    Text("Currently in built-in Linear Rec.709 SDR/HDR pipeline. Load an OpenColorIO .ocio config to bind verified Display/View 3D LUTs.")
                        .font(.system(size: 10.5))
                        .foregroundStyle(StudioTheme.textSecondary)
                }
            }
            .padding(10)
            .background(StudioTheme.bgElevated, in: RoundedRectangle(cornerRadius: 6))

            // 2. Local loudness analysis
            VStack(alignment: .leading, spacing: 7) {
                HStack {
                    Text("LOCAL LOUDNESS ANALYSIS")
                        .font(.system(size: 9.5, weight: .bold))
                        .foregroundStyle(StudioTheme.studioCyan)
                    Spacer()
                    Button("Analyze Loudness") {
                        store.analyzeLoudness()
                    }
                    .buttonStyle(.borderedProminent)
                    .tint(StudioTheme.studioBlue)
                    .controlSize(.small)
                }
                if store.jobRecords.isEmpty {
                    Text("Measure the main sequence on this Mac using ITU-R BS.1770.")
                        .font(.system(size: 10.5))
                        .foregroundStyle(StudioTheme.textMuted)
                } else {
                    ForEach(store.jobRecords.prefix(4)) { j in
                        HStack {
                            Text(j.jobId).font(.system(size: 10, weight: .bold, design: .monospaced))
                            Text(j.state.uppercased())
                                .font(.system(size: 8.5, weight: .bold, design: .monospaced))
                                .foregroundStyle(StudioTheme.studioCyan)
                            Spacer()
                            if let file = j.outputUri, file.hasPrefix("/"), j.state == "completed" {
                                Button("Show report") {
                                    NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: file)])
                                }
                                .controlSize(.small)
                            }
                            Text("key: \(j.idempotencyKey.prefix(12))…")
                                .font(.system(size: 9.5, design: .monospaced))
                                .foregroundStyle(StudioTheme.textMuted)
                        }
                    }
                }
            }
            .padding(10)
            .background(StudioTheme.bgElevated, in: RoundedRectangle(cornerRadius: 6))

            // 3. Verified Sandboxed Out-of-Process Plugins (plugin.schema.json)
            VStack(alignment: .leading, spacing: 6) {
                HStack {
                    Text("VERIFIED SANDBOXED PLUGINS (<project>/plugins/)")
                        .font(.system(size: 9.5, weight: .bold))
                        .foregroundStyle(StudioTheme.studioBlue)
                    Spacer()
                    Button("Rescan & Verify SHA-256") { store.refreshJobsAndPlugins() }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                }
                if store.verifiedPlugins.isEmpty {
                    Text("No external plugin bundles installed in <project>/plugins/. Drop a plugin.json + worker binary to verify and execute out-of-process.")
                        .font(.system(size: 10.5))
                        .foregroundStyle(StudioTheme.textMuted)
                } else {
                    ForEach(store.verifiedPlugins) { p in
                        HStack {
                            Text("\(p.name) (\(p.id) v\(p.version))")
                                .font(.system(size: 10.5, weight: .semibold))
                            Spacer()
                            Text("sha256: \(p.packageHash.prefix(12))… • \(p.license)")
                                .font(.system(size: 9.5, design: .monospaced))
                                .foregroundStyle(StudioTheme.textSecondary)
                        }
                    }
                }
            }
            .padding(10)
            .background(StudioTheme.bgElevated, in: RoundedRectangle(cornerRadius: 6))
        }
        .padding(18)
        .frame(width: 610, height: 450)
        .background(StudioTheme.bgPanel)
    }
}
