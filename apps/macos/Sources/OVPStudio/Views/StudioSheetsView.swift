import SwiftUI
import AppKit
import UniformTypeIdentifiers

// ============================================================================
// 1. Checked Master Export Sheet (Metal RGBA16F + 48 kHz PCM + ffprobe Check)
// ============================================================================

struct ExportStudioSheetView: View {
    @Bindable var store: StudioStore
    var guideBar: HelpGuideBar?
    @Environment(\.dismiss) private var dismiss
    @State private var preset: String = "master-sdr"
    @State private var marked = false
    @State private var outPath: String = NSHomeDirectory() + "/Desktop/OVP-Master-Export.mov"

    var body: some View {
        let incompatible = ["master-sdr","review-720","share-1080"].contains(preset) && store.sequence.map { !ProjectFormat($0).supportsH264 } == true
        VStack(alignment: .leading, spacing: 14) {
            HStack {
                Label("Checked Master Export", systemImage: "film.stack")
                    .font(.system(size: 15, weight: .bold))
                    .foregroundStyle(StudioTheme.textPrimary)
                Spacer()
                Button("Close") { dismiss() }
                    .keyboardShortcut(.cancelAction)
            }

            if let guideBar { guideBar.card(inSheet: true) }
            ScrollViewReader { reader in
                ScrollView {
                    options(incompatible: incompatible)
                        .padding(5)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .helpViewport()
                .onChange(of: store.exportReport?.outputPath) { _, path in
                    if path != nil { reader.scrollTo("export-verified", anchor: .bottom) }
                }
            }

            HStack {
                if store.isExporting {
                    ProgressView(value: Double(store.exportProgress), total: 100).frame(width: 100)
                    Button("Cancel export") { store.cancelExport() }
                    Text(store.exportProgress == 100 ? "Verifying…" : "\(store.exportProgress)%")
                        .font(.system(size: 11))
                        .foregroundStyle(StudioTheme.textSecondary)
                }
                Spacer()
                Button("Add to Queue") {
                    store.runExport(preset: preset, outPath: outPath, marked: marked, queueOnly: true)
                }.disabled(store.preflight == nil || incompatible || store.isExporting)
                .helpSpotlight("delivery-add")
                let waiting = store.deliveries.contains(where: { $0.status == "Queued" })
                if waiting || guideBar?.guide.step.control == "delivery-run" {
                    Button("Run Queue") { store.startDeliveries() }.disabled(store.isExporting || !waiting)
                        .helpSpotlight("delivery-run")
                }
                Button("Render Checked Master") {
                    store.runExport(preset: preset, outPath: outPath, marked: marked)
                }
                .buttonStyle(.borderedProminent)
                .tint(StudioTheme.studioBlue)
                .disabled(store.isExporting || store.preflight == nil || incompatible)
                .helpSpotlight("delivery-render")
            }
        }
        .padding(18)
        .frame(width: 540, height: min(630, max(420, (NSScreen.main?.visibleFrame.height ?? 768) - 120)))
        .background(StudioTheme.bgPanel)
    }

    private func options(incompatible: Bool) -> some View {
        VStack(alignment: .leading, spacing: 12) {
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
                    if !pf.warnings.isEmpty {
                        ScrollView {
                            Text(pf.warnings.joined(separator: "\n"))
                                .font(.caption).foregroundStyle(.orange)
                                .frame(maxWidth: .infinity, alignment: .leading)
                        }.frame(maxHeight: 60)
                    }
                    Text("Render Digest: \(pf.renderDigest.prefix(24))…")
                        .font(.system(size: 10, design: .monospaced))
                        .foregroundStyle(StudioTheme.textMuted)
                }
                .padding(10)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(StudioTheme.bgVoid, in: RoundedRectangle(cornerRadius: 6))
                .overlay(RoundedRectangle(cornerRadius: 6).stroke(StudioTheme.studioCyan.opacity(0.45), lineWidth: 1))
            } else if let error = store.exportCheckFailure {
                Text(error).foregroundStyle(StudioTheme.pendingAmber).textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
            } else {
                Text("Checking the timeline and source files…").font(.callout)
            }

            VStack(alignment: .leading, spacing: 6) {
                Text("Delivery Preset")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(StudioTheme.textSecondary)
                Picker("Preset", selection: $preset) {
                    Text("Review · up to 720p · H.264 at 3 Mbps").tag("review-720")
                    Text("Share · up to 1080p · H.264 at 8 Mbps").tag("share-1080")
                    Text("Master SDR — H.264 Rec.709 1-1-1 + 48 kHz AAC (.mov)").tag("master-sdr")
                    Text("Apple ProRes 422 HQ Mezzanine + 48 kHz PCM24 (.mov)").tag("prores-mezzanine")
                    Text("Lossless PNG-in-MOV Verification Oracle (.mov)").tag("lossless-png-mov")
                }
                .pickerStyle(.radioGroup)
                .labelsHidden()
                .helpSpotlight("delivery-preset")
                .padding(.vertical, 3)
                if let pf=store.preflight,let seq=store.sequence,["review-720","share-1080"].contains(preset) {
                    let count = marked ? Double((store.outFrame ?? 0)-(store.inFrame ?? 0)+1) : Double(pf.totalFrames)
                    let bitrate = (preset=="review-720" ? 3.0 : 8.0) + (pf.totalAudioSamples>0 ? 0.256 : 0)
                    let mb = count*Double(seq.fps.d)/Double(seq.fps.n)*bitrate/8
                    Text(String(format:"About %.1f MB at target bitrate. Keeps orientation and never upscales.",mb)).font(.caption)
                }
                if incompatible {
                    Text(ProjectFormat.h264Advice).font(.callout).foregroundStyle(StudioTheme.pendingAmber)
                        .fixedSize(horizontal: false, vertical: true)
                }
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
                    }.helpSpotlight("delivery-file")
                }
            }

            if let lo = store.inFrame, let hi = store.outFrame, hi >= lo {
                Toggle("Export In to Out · frames \(lo)–\(hi) inclusive", isOn: $marked)
                    .helpSpotlight("delivery-range")
            } else if guideBar?.guide.step.control == "delivery-range" {
                Text("No range set. Close Export to mark In and Out.").font(.callout)
                    .helpSpotlight("delivery-range")
            }
            HStack {
                Menu("Queue full WAV…") {
                    Button("Full mix"){ store.queueAudio("mix") }
                    Button("Music and effects"){ store.queueAudio("musicEffects") }
                    if case .object(let routing)=store.sequence?.extensions?["ovp.routing"],
                       case .object(let buses)=routing["buses"] {
                        ForEach(buses.keys.sorted(),id:\.self) { id in
                            Button("Bus · "+id){store.queueAudio("bus",id:id)}
                        }
                    }
                    if let sequence=store.sequence {
                        ForEach(sequence.trackOrder,id:\.self){ id in
                            if let track=sequence.tracks[id],track.kind=="audio" {
                                Button("Track · "+track.name){store.queueAudio("track",id:id)}
                            }
                        }
                    }
                }.fixedSize().disabled(store.isExporting)
                Text("WAV files use the full cut. Video uses your range settings.").font(.caption)
            }.helpSpotlight("delivery-audio")
            if !store.deliveries.isEmpty {
                ScrollView {
                    ForEach(store.deliveries) { job in
                        HStack {
                            Text(URL(fileURLWithPath: job.path).lastPathComponent).lineLimit(1)
                            Text(CutName.display(job.branch) + " · r" + String(job.revision))
                            Spacer()
                            Text(job.status).lineLimit(1).help(job.status)
                            if !["Rendering", "Queued","Verified","Saved"].contains(job.status) {
                                Button("Retry") {
                                    store.startDeliveries(only: job.id, retry: true)
                                }.disabled(store.isExporting)
                            }
                            if job.status != "Rendering" {
                                Button("×") { store.deliveries.removeAll { $0.id == job.id } }
                            }
                        }.font(.caption).controlSize(.small)
                    }
                }.frame(maxHeight: 88).helpSpotlight("delivery-jobs")
            } else if guideBar?.guide.step.control == "delivery-jobs" {
                Text("No jobs in this project’s queue yet.").font(.callout).helpSpotlight("delivery-jobs")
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
                .id("export-verified")
            }
        }
    }
}

// ============================================================================
// 2. Agent setup and project access
// ============================================================================

struct PairingSheetView: View {
    @Bindable var store: StudioStore
    var guideBar: HelpGuideBar? = nil
    @Environment(\.dismiss) private var dismiss
    @State private var minutes = 0
    @State private var accessMode: AgentAccessMode = .trusted
    @State private var mediaFolder: String? = nil
    @State private var copied = false

    private var firstPrompt: String {
        "Make a short reel from the best shots in OVP Studio. Put it on the timeline using Original Cut if you have Autonomous access, or a new alternate cut otherwise. Export a review movie when finished."
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            if let request = store.agentRequests.first, let files = request.files {
                mediaApproval(request, files: files).id(request.id)
            } else if let request = store.agentRequests.first, let cut = request.exportCut {
                VStack(alignment: .leading, spacing: 14) {
                    Text("Allow \(request.name) to export a movie?").font(.title2.bold())
                    Text("\(store.agentProjectName) · \(cut) · r\(request.revision ?? 0) · \(request.preset ?? "master-sdr")")
                    Text("Studio will save a new movie in the project’s Exports folder.")
                    HStack {
                        Spacer()
                        Button("Decline") { store.decideAgent(request, allow: false, minutes: 0) }
                        Button("Export") { store.decideAgent(request, allow: true, minutes: 0) }
                    }
                }.id(request.id)
            } else if let request = store.agentRequests.first {
                approval(request)
                    .id(request.id)
                    .onAppear { minutes = 0; accessMode = .trusted; mediaFolder = nil }
            } else if let guideBar {
                // Permission requests above never host a tour or change a
                // default. Only the user-opened setup page can show help.
                setupHeader
                guideBar.card(inSheet: true, prerequisite: store.bridgeError == nil ? nil : "Check the connection error and choose Try Again before installing.")
                ScrollView {
                    setup.padding(4)
                }
                .frame(height: 360)
                .helpViewport()
                .environment(\.helpSpot, guideBar.guide.step.control)
            } else {
                setup
            }
            if let error = store.agentError {
                Label(error, systemImage: "exclamationmark.triangle")
                    .foregroundStyle(StudioTheme.pendingAmber)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(22)
        .frame(width: 540, alignment: .leading)
        .foregroundStyle(StudioTheme.textPrimary)
        .background(StudioTheme.bgPanel)
        .onAppear { store.checkAgentSetup() }
        .onDisappear { store.agentError = nil; store.agentFeedback = nil }
        .interactiveDismissDisabled(!store.agentRequests.isEmpty || store.reviewingImport != nil)
    }

    private func mediaApproval(_ request: AgentRequest, files: [String]) -> some View {
        VStack(alignment: .leading, spacing: 14) {
            Label("Import \(files.count) \(files.count == 1 ? "file" : "files") into \(store.agentProjectName)?", systemImage: "square.and.arrow.down")
                .font(.title2.bold())
                .fixedSize(horizontal: false, vertical: true)
            Text("\(request.name) wants to copy these files into your media pool. Your original files and timeline will stay unchanged.")
                .fixedSize(horizontal: false, vertical: true)
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 10) {
                    ForEach(files, id: \.self) { path in
                        let url = URL(fileURLWithPath: path, isDirectory: false)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(verbatim: url.lastPathComponent).fontWeight(.medium)
                            Text(verbatim: url.deletingLastPathComponent().path)
                                .foregroundStyle(StudioTheme.textSecondary).font(.caption)
                        }
                        .fixedSize(horizontal: false, vertical: true)
                        .textSelection(.enabled)
                    }
                }.padding(12)
            }
            .frame(height: min(250, CGFloat(files.count) * 53 + 24))
            .background(StudioTheme.bgElevated, in: RoundedRectangle(cornerRadius: 9))
            if store.reviewingImport != nil || request.imported != nil {
                ProgressView("Checking files… \(request.imported ?? 0) of \(files.count)",
                             value: Double(request.imported ?? 0), total: Double(files.count))
            } else {
                HStack {
                    Text("Only these files, this time.").foregroundStyle(StudioTheme.textSecondary)
                    Spacer()
                    Button("Decline") { store.reviewMediaImport(request, allow: false) }
                        .keyboardShortcut(.cancelAction)
                    Button { store.reviewMediaImport(request, allow: true) } label: {
                        Text("Import").fontWeight(.semibold)
                            .foregroundStyle(StudioTheme.bgVoid)
                            .padding(.horizontal, 15).frame(height: 26)
                            .background(StudioTheme.studioCyan, in: RoundedRectangle(cornerRadius: 7))
                    }
                    .buttonStyle(.plain)
                }
            }
        }
    }

    private func approval(_ request: AgentRequest) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    Image(systemName: "person.badge.key.fill")
                        .font(.system(size: 26))
                        .foregroundStyle(StudioTheme.studioCyan)
                    Text("Allow \(request.name) to access \(store.agentProjectName)?")
                        .font(.title2.bold())
                        .fixedSize(horizontal: false, vertical: true)
                    Text("Every mode allows previews and editing on a separate cut.")
                        .fixedSize(horizontal: false, vertical: true)
                    VStack(alignment: .leading, spacing: 4) {
                        Text("Only allow a connection you started.")
                            .font(.callout.weight(.medium))
                        Text(request.launcher)
                            .textSelection(.enabled)
                            .font(.caption)
                            .foregroundStyle(StudioTheme.textSecondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    Divider()
                    Picker("Access mode", selection: $accessMode) {
                        ForEach(AgentAccessMode.allCases) { mode in Text(mode.title).tag(mode) }
                    }
                    .pickerStyle(.segmented)
                    Text(accessMode.blurb).font(.caption).foregroundStyle(StudioTheme.textSecondary)
                        .fixedSize(horizontal: false, vertical: true)
                    if accessMode != .supervised {
                        #if canImport(NeuralHub)
                        Text("Verified Neural Hub results import automatically. Paid requests still need your approval in Hub.")
                            .font(.caption).foregroundStyle(StudioTheme.textSecondary)
                            .fixedSize(horizontal: false, vertical: true)
                        #endif
                        VStack(alignment: .leading, spacing: 6) {
                            Text("Media folder (optional)").font(.system(size: 11, weight: .semibold)).foregroundStyle(StudioTheme.textSecondary)
                            if let folder = mediaFolder {
                                HStack {
                                    Text(verbatim: folder).font(.caption.monospaced()).lineLimit(2).truncationMode(.middle)
                                        .textSelection(.enabled)
                                    Spacer()
                                    Button("Clear") { mediaFolder = nil }.controlSize(.small)
                                }
                            } else {
                                Button("Choose Media Folder…") {
                                    let panel = NSOpenPanel()
                                    panel.canChooseFiles = false
                                    panel.canChooseDirectories = true
                                    panel.allowsMultipleSelection = false
                                    panel.canCreateDirectories = false
                                    panel.prompt = "Allow"
                                    panel.message = "Let the agent copy media automatically from this folder, including subfolders."
                                    if panel.runModal() == .OK { mediaFolder = panel.url?.path }
                                }.controlSize(.small)
                            }
                            Text(mediaFolder == nil
                                ? "Choose a folder to import without stopping. Otherwise Studio asks about each batch."
                                : "Imports from this folder and subfolders run automatically. Other locations still ask.")
                                .font(.caption).foregroundStyle(StudioTheme.textSecondary)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        .padding(10)
                        .background(StudioTheme.bgElevated, in: RoundedRectangle(cornerRadius: 8))
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            Divider()
            HStack {
                Picker("Access for", selection: $minutes) {
                    Text("Until revoked").tag(0)
                    Text("15 minutes").tag(15)
                    Text("1 hour").tag(60)
                    Text("4 hours").tag(240)
                    Text("24 hours").tag(1440)
                }.fixedSize()
                Spacer()
                Button("Don’t Allow") { store.decideAgent(request, allow: false, minutes: minutes, mode: accessMode, mediaFolder: mediaFolder) }
                    .keyboardShortcut(.cancelAction)
                Button {
                    store.decideAgent(request, allow: true, minutes: minutes, mode: accessMode, mediaFolder: mediaFolder)
                } label: {
                    Text(minutes == 0 ? "Allow & Remember" : "Allow")
                        .fontWeight(.semibold)
                        .foregroundStyle(StudioTheme.bgVoid)
                        .padding(.horizontal, 15)
                        .frame(height: 26)
                        .background(StudioTheme.studioCyan, in: RoundedRectangle(cornerRadius: 7))
                }
                .buttonStyle(.plain)
            }
        }
        .frame(height: 470)
    }

    private var setupHeader: some View {
        HStack {
            Label("Connect an agent", systemImage: "link")
                .font(.title2.bold())
            Spacer()
            Button("Done") { dismiss() }
                .keyboardShortcut(.cancelAction)
        }
    }

    private var setup: some View {
        VStack(alignment: .leading, spacing: 14) {
            if guideBar == nil { setupHeader }
            if let error = store.bridgeError {
                Text(error).foregroundStyle(StudioTheme.pendingAmber)
                Button("Try Again") { store.startAgentBridge() }
            } else {
                Text("Click Install next to your agent. You only need to do this once. You choose which projects it can access.")
                    .foregroundStyle(StudioTheme.textSecondary)
                    .fixedSize(horizontal: false, vertical: true)
                VStack(spacing: 0) {
                    ForEach(AgentClient.allCases) { client in
                        if client != .desktop { Divider() }
                        agentRow(client)
                    }
                }
                .padding(.horizontal, 12)
                .background(StudioTheme.bgElevated, in: RoundedRectangle(cornerRadius: 9))

                .helpSpotlight("pair-install")

                if let feedback = store.agentFeedback {
                    Text(feedback)
                        .font(.callout.weight(.medium))
                        .foregroundStyle(StudioTheme.studioCyan)
                        .fixedSize(horizontal: false, vertical: true)
                } else if store.grants.contains(where: { $0.active(at: Date()) }) {
                    Text("Ask your agent for an edit, then open Agent Review to see what it suggests.")
                        .foregroundStyle(StudioTheme.studioCyan)
                        .fixedSize(horizontal: false, vertical: true)
                } else {
                    Text("Restart your agent and send a request in its chat. Check the agent, project and permissions before allowing access.")
                        .foregroundStyle(StudioTheme.textSecondary)
                        .fixedSize(horizontal: false, vertical: true)
                }

                HStack(alignment: .firstTextBaseline) {
                    Text("Try a first edit").font(.headline)
                    Spacer()
                    Button(copied ? "Prompt Copied" : "Copy Prompt") {
                        NSPasteboard.general.clearContents()
                        copied = NSPasteboard.general.setString(firstPrompt, forType: .string)
                    }
                }
                .helpSpotlight("pair-prompt")
                Text(firstPrompt)
                    .font(.callout)
                    .textSelection(.enabled)
                    .foregroundStyle(StudioTheme.textSecondary)
                    .fixedSize(horizontal: false, vertical: true)
                if !store.grants.isEmpty {
                    Divider()
                    Text("Access to \(store.agentProjectName)").font(.headline).lineLimit(1).helpSpotlight("pair-access")
                    Text("To change settings, revoke access and reconnect — the next request will ask again.")
                        .font(.caption).foregroundStyle(StudioTheme.textSecondary)
                        .fixedSize(horizontal: false, vertical: true)
                    ScrollView {
                        VStack(spacing: 8) {
                            ForEach(store.grants) { grant in grantRow(grant) }
                        }
                    }
                    .frame(height: min(94, CGFloat(store.grants.count) * 34))
                } else if guideBar != nil {
                    Text("No agents connected to this project yet.").helpSpotlight("pair-access")
                }
            }
        }
    }

    private func agentRow(_ client: AgentClient) -> some View {
        let installed = store.installedAgents.contains(client)
        return HStack {
            Text(client.name).font(.body.weight(.medium))
            Spacer()
            if installed {
                Label("Installed", systemImage: "checkmark.circle.fill")
                    .font(.callout)
                    .foregroundStyle(StudioTheme.studioCyan)
            }
            Button(installed ? "Reinstall" : "Install") { store.installAgent(client) }
                .accessibilityLabel("\(installed ? "Reinstall" : "Install") Studio for \(client.name)")
                .buttonStyle(.bordered)
                .frame(width: 84)
        }
        .frame(height: 40)
    }

    private func grantRow(_ grant: GrantModel) -> some View {
        let tag = grant.connectionTag(in: store.grants)
        return HStack {
            VStack(alignment: .leading, spacing: 1) {
                HStack(spacing: 6) {
                    Text(grant.displayName).fontWeight(.medium).lineLimit(1)
                    if let tag {
                        Text(verbatim: tag).font(.caption.monospaced()).fixedSize()
                            .foregroundStyle(StudioTheme.textSecondary)
                            .accessibilityLabel("Connection \(tag)")
                    }
                }
                HStack(spacing: 6) {
                    if tag != nil && store.lastRequestPairingId == grant.id {
                        Text("Latest request").foregroundStyle(StudioTheme.studioCyan).fixedSize()
                    }
                    Text(grant.accessSummary).foregroundStyle(StudioTheme.textSecondary).lineLimit(1)
                        .help(grant.effectiveFolder.map { "Media folder: " + $0 } ?? grant.effectiveMode.title)
                }.font(.caption)
            }
            Spacer()
            TimelineView(.periodic(from: .now, by: 30)) { tick in
                if grant.pending {
                    Text("Pending")
                } else if grant.isUntilRevoked {
                    Text("Until revoked")
                } else if let end = grant.expiration {
                    if tick.date < end {
                        Text("Until \(end.formatted(date: .abbreviated, time: .shortened))")
                    } else {
                        Text("Expired")
                    }
                }
            }
            .font(.caption)
            .foregroundStyle(StudioTheme.textSecondary)
            Button("Revoke", role: .destructive) { store.revokeAgentGrant(pairingId: grant.pairingId) }
                .accessibilityLabel("Revoke \(grant.displayName) \(tag ?? "")")
        }
    }
}

// ============================================================================
// 3. New Private Branch & Reject Reason Sheets
// ============================================================================

struct NewBranchSheetView: View {
    @Bindable var store: StudioStore
    @Environment(\.dismiss) private var dismiss
    @State private var name = ""
    @State private var failure: String?
    @FocusState private var naming: Bool

    var body: some View {
        let clean = name.trimmingCharacters(in: .whitespacesAndNewlines)
        let issue = CutName.problem(clean, existing: store.inspect?.branches ?? ["main"])
        VStack(alignment: .leading, spacing: 12) {
            Text("New Alternate Cut").font(.title3.bold())
            Text("Start with a copy of “\(CutName.display(store.activeBranch))”. Edits stay separate until you merge them.")
                .font(.callout).foregroundStyle(StudioTheme.textSecondary)
                .fixedSize(horizontal: false, vertical: true)
            TextField("Cut name", text: $name, prompt: Text("e.g. Short version"))
                .textFieldStyle(.roundedBorder).focused($naming)
                .onChange(of: name) { failure = nil }
            if let warning = failure ?? (clean.isEmpty ? nil : issue) {
                Text(warning).font(.callout).foregroundStyle(StudioTheme.dangerRed)
            }
            HStack {
                Spacer()
                Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction)
                Button("Create Cut") {
                    if store.createBranch(CutName.id(clean)) { dismiss() }
                    else { failure = store.errorMessage; store.errorMessage = nil }
                }
                .disabled(issue != nil)
                .keyboardShortcut(.defaultAction)
            }
        }
        .padding(22).frame(width: 400)
        .background(StudioTheme.bgPanel)
        .onAppear { naming = true }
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
    @State private var family: String = "OVP Manrope"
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
                        Text("OVP Manrope (portable)").tag("OVP Manrope")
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
