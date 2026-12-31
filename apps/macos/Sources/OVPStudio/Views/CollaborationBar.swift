import SwiftUI

struct ClipPreview: Decodable, Equatable {
    let clipId: String
    let trackId: String
    let startFrame: Int64
    let endFrame: Int64
}

struct Collaborator: Identifiable, Decodable, Equatable {
    let actor: String
    let runId: String
    let label: String
    let task: String
    let progress: Double?
    let clipIds: [String]
    let startFrame: Int64?
    let endFrame: Int64?
    let paused: Bool
    let reserved: Bool
    var targetsChanged: Bool? = nil
    let colorIndex: Int
    let cancelled: Bool
    let pairingId: String?
    let previewRevision: Int64?
    let preview: [ClipPreview]

    var id: String { runId }

    /// Keep the same color on the task, clip dots and ruler.
    var color: Color {
        let palette = StudioTheme.agentColors
        return palette.indices.contains(colorIndex) ? palette[colorIndex] : StudioTheme.textMuted
    }

    var status: String {
        if cancelled { return "Cancelled" }
        if paused { return "Paused" }
        if targetsChanged == true { return "Targets changed" }
        return "Working"
    }

    var isResumable: Bool { paused || cancelled }

    var detailHelp: String {
        var parts = ["\(actor) \u{2014} \(task)", "Status: \(status)"]
        if let clips = Self.clipTarget(clipIds: clipIds) { parts.append(clips.full) }
        if let frames = Self.frameTarget(startFrame: startFrame, endFrame: endFrame) { parts.append(frames.full) }
        if let progress {
            let pct = Int((min(1, max(0, progress.isFinite ? progress : 0))) * 100)
            parts.append("Progress \(pct) percent")
        }
        if !preview.isEmpty {
            parts.append("\(preview.count) pending preview\(preview.count == 1 ? "" : "s") (no saved changes)")
        }
        if reserved { parts.append("Reserved target") }
        return parts.joined(separator: "\n")
    }

    static func clipTarget(clipIds: [String]) -> (short: String, full: String)? {
        guard !clipIds.isEmpty else { return nil }
        let label = clipIds.count > 1 ? "\(clipIds.count) clips" : clipIds[0]
        return (label, "Target clips: \(clipIds.joined(separator: ", "))")
    }

    static func frameTarget(startFrame: Int64?, endFrame: Int64?) -> (short: String, full: String)? {
        if let start = startFrame, let end = endFrame {
            return ("f\(start)\u{2013}f\(end - 1)", "From frame \(start) up to, but excluding, frame \(end)")
        }
        if let start = startFrame {
            return ("f\(start)", "Target start frame f\(start)")
        }
        if let end = endFrame {
            return ("f\(end)", "Target end frame f\(end)")
        }
        return nil
    }
}

struct CollaborationBar: View {
    let participants: [Collaborator]
    let onControl: (Collaborator, String) -> Void
    let showPreviews: Bool
    let onTogglePreviews: () -> Void

    var body: some View {
        Group {
            if participants.isEmpty {
                EmptyView()
            } else {
                ScrollView(.horizontal, showsIndicators: true) {
                    HStack(spacing: 10) {
                        if hasPreviews {
                            Button(showPreviews ? "Hide previews" : "Show previews") {
                                onTogglePreviews()
                            }
                            .controlSize(.mini)
                            .help(showPreviews
                                ? "Hide pending preview outlines (no saved changes)"
                                : "Show pending preview outlines (no saved changes)")
                            .accessibilityLabel(showPreviews ? "Hide pending preview outlines" : "Show pending preview outlines")
                        }
                        ForEach(participants) { participant in
                            participantRow(participant)
                        }
                    }
                    .padding(.horizontal, 12)
                    .padding(.vertical, 5)
                }
                .frame(maxHeight: 38)
                .background(StudioTheme.bgHeader)
                .overlay(alignment: .top) { Rectangle().fill(StudioTheme.border).frame(height: 1) }
                .accessibilityLabel("Live agent presence")
                .accessibilityValue("\(participants.count) active agents")
            }
        }
    }

    private var hasPreviews: Bool {
        participants.contains { !$0.preview.isEmpty }
    }

    private func participantRow(_ c: Collaborator) -> some View {
        HStack(spacing: 6) {
            Circle()
                .fill(c.color)
                .frame(width: 8, height: 8)
                .accessibilityHidden(true)
                .help("Agent color for \(c.actor)")

            Text(c.label)
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(StudioTheme.textPrimary)
                .lineLimit(1)
                .truncationMode(.tail)
                .frame(maxWidth: 120, alignment: .leading)
                .help(c.actor)

            Text(verbatim: c.task)
                .font(.system(size: 11))
                .foregroundStyle(StudioTheme.textSecondary)
                .lineLimit(1)
                .truncationMode(.tail)
                .frame(maxWidth: 220, alignment: .leading)
                .help(c.task)

            if let progress = c.progress {
                ProgressView(value: clampedProgress(progress))
                    .frame(width: 40)
                    .tint(c.color)
                    .help("Progress \(Int(clampedProgress(progress) * 100)) percent")
                    .accessibilityLabel("Task progress for \(c.actor)")
                    .accessibilityValue("\(Int(clampedProgress(progress) * 100)) percent")
                Text("\(Int(clampedProgress(progress) * 100))%")
                    .font(.system(size: 10, design: .monospaced))
                    .foregroundStyle(StudioTheme.textMuted)
            }

            if let clips = Collaborator.clipTarget(clipIds: c.clipIds) {
                targetPill(clips.short, help: clips.full)
            }

            if let frames = Collaborator.frameTarget(startFrame: c.startFrame, endFrame: c.endFrame) {
                targetPill(frames.short, help: frames.full)
            }

            if c.isResumable || c.targetsChanged == true || c.progress == nil { statusPill(c) }

            if c.reserved {
                Text("Reserved")
                    .font(.system(size: 10, weight: .semibold))
                    .foregroundStyle(StudioTheme.pendingAmber)
                    .padding(.horizontal, 6)
                    .padding(.vertical, 1)
                    .background(StudioTheme.bgElevated, in: RoundedRectangle(cornerRadius: 8))
                    .overlay(RoundedRectangle(cornerRadius: 8).stroke(StudioTheme.pendingAmber, lineWidth: 1))
                    .help("\(c.actor) has reserved this target")
                    .accessibilityLabel("Reserved")
            }

            Button(c.isResumable ? "Resume" : "Pause") {
                onControl(c, c.isResumable ? "resume" : "pause")
            }
            .controlSize(.mini)
            .help(c.isResumable ? "Resume \(c.actor)'s task: \(c.task)" : "Pause \(c.actor)'s task: \(c.task)")
            .accessibilityLabel("\(c.isResumable ? "Resume" : "Pause") task for \(c.actor)")

            if !c.cancelled {
                Button("Cancel") {
                    onControl(c, "cancel")
                }
                .controlSize(.mini)
                .help("End \(c.label)’s task and block further edits on this cut until you resume.")
                .accessibilityLabel("Cancel task for \(c.actor)")
            }

            if c.pairingId != nil {
                Button {
                    onControl(c, "disconnect")
                } label: {
                    Image(systemName: "power")
                }
                .controlSize(.mini)
                .help("Disconnect \(c.label) from this project")
                .accessibilityLabel("Disconnect paired editor for \(c.actor)")
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("\(c.actor): \(c.task)")
        .help(c.detailHelp)
    }

    private func targetPill(_ text: String, help: String) -> some View {
        Text(text)
            .font(.system(size: 10, design: .monospaced))
            .foregroundStyle(StudioTheme.textSecondary)
            .padding(.horizontal, 6)
            .padding(.vertical, 1)
            .background(StudioTheme.bgElevated, in: RoundedRectangle(cornerRadius: 8))
            .overlay(RoundedRectangle(cornerRadius: 8).stroke(StudioTheme.borderSubtle, lineWidth: 1))
            .lineLimit(1)
            .truncationMode(.tail)
            .frame(maxWidth: 160, alignment: .leading)
            .help(help)
    }

    private func statusPill(_ c: Collaborator) -> some View {
        Text(c.status)
            .font(.system(size: 10, weight: .semibold))
            .foregroundStyle(c.cancelled ? StudioTheme.dangerRed : (c.paused || c.targetsChanged == true) ? StudioTheme.pendingAmber : StudioTheme.textSecondary)
            .padding(.horizontal, 6)
            .padding(.vertical, 1)
            .background(StudioTheme.bgElevated, in: RoundedRectangle(cornerRadius: 8))
            .overlay(RoundedRectangle(cornerRadius: 8).stroke(StudioTheme.border, lineWidth: 1))
            .help(c.targetsChanged == true && !c.isResumable
                  ? "The agent needs to recheck its inputs before continuing."
                  : "\(c.actor)'s task is \(c.status.lowercased())")
            .accessibilityLabel(c.status)
    }

    private func clampedProgress(_ value: Double) -> Double {
        guard value.isFinite else { return 0 }
        return min(1, max(0, value))
    }
}
