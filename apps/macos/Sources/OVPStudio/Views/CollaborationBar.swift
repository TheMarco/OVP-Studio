import SwiftUI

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

    var id: String { runId }

    /// Keep the same color on the task, clip dots and ruler.
    var color: Color {
        var hash: UInt32 = 2166136261
        for byte in actor.utf8 {
            hash ^= UInt32(byte)
            hash = hash &* 16777619
        }
        let palette = StudioTheme.trackColors
        guard !palette.isEmpty else { return StudioTheme.textMuted }
        return palette[Int(hash % UInt32(palette.count))]
    }

}

struct CollaborationBar: View {
    let participants: [Collaborator]
    let onControl: (Collaborator, String) -> Void

    var body: some View {
        Group {
            if participants.isEmpty {
                EmptyView()
            } else {
                ScrollView(.horizontal, showsIndicators: true) {
                    HStack(spacing: 10) {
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

            Text(c.task)
                .font(.system(size: 11))
                .foregroundStyle(StudioTheme.textSecondary)
                .lineLimit(1)
                .truncationMode(.tail)
                .frame(maxWidth: 220, alignment: .leading)
                .help(c.task)

            if let progress = c.progress {
                ProgressView(value: clampedProgress(progress))
                    .frame(width: 56)
                    .help("Progress \(Int(clampedProgress(progress) * 100)) percent")
                    .accessibilityLabel("Task progress for \(c.actor)")
                    .accessibilityValue("\(Int(clampedProgress(progress) * 100)) percent")
                Text("\(Int(clampedProgress(progress) * 100))%")
                    .font(.system(size: 10, design: .monospaced))
                    .foregroundStyle(StudioTheme.textMuted)
            }

            if let target = targetText(c) {
                Text(target.short)
                    .font(.system(size: 10, design: .monospaced))
                    .foregroundStyle(StudioTheme.textSecondary)
                    .padding(.horizontal, 6)
                    .padding(.vertical, 1)
                    .background(StudioTheme.bgElevated, in: RoundedRectangle(cornerRadius: 8))
                    .overlay(RoundedRectangle(cornerRadius: 8).stroke(StudioTheme.borderSubtle, lineWidth: 1))
                    .lineLimit(1)
                    .truncationMode(.tail)
                    .frame(maxWidth: 160, alignment: .leading)
                    .help(target.full)
            }

            if c.paused {
                Text("Paused")
                    .font(.system(size: 10, weight: .semibold))
                    .foregroundStyle(StudioTheme.textSecondary)
                    .padding(.horizontal, 6)
                    .padding(.vertical, 1)
                    .background(StudioTheme.bgElevated, in: RoundedRectangle(cornerRadius: 8))
                    .overlay(RoundedRectangle(cornerRadius: 8).stroke(StudioTheme.border, lineWidth: 1))
                    .help("\(c.actor)'s task is paused")
                    .accessibilityLabel("Paused")
            }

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

            Button(c.paused ? "Resume" : "Pause") {
                onControl(c, c.paused ? "resume" : "pause")
            }
            .controlSize(.mini)
            .help(c.paused ? "Resume \(c.actor)'s task: \(c.task)" : "Pause \(c.actor)'s task: \(c.task)")
            .accessibilityLabel("\(c.paused ? "Resume" : "Pause") task for \(c.actor)")

            Button("Cancel") {
                onControl(c, "cancel")
            }
            .controlSize(.mini)
            .help("End \(c.label)’s task and block further edits on this cut until you resume.")
            .accessibilityLabel("Cancel task for \(c.actor)")
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("\(c.actor): \(c.task)")
    }

    private func clampedProgress(_ value: Double) -> Double {
        guard value.isFinite else { return 0 }
        return min(1, max(0, value))
    }

    private func targetText(_ c: Collaborator) -> (short: String, full: String)? {
        if !c.clipIds.isEmpty {
            let extra = c.clipIds.count > 1 ? " +\(c.clipIds.count - 1) more" : ""
            return (c.clipIds[0] + extra, "Target clips: \(c.clipIds.joined(separator: ", "))")
        }
        if let start = c.startFrame, let end = c.endFrame {
            return ("f\(start)\u{2013}f\(end)", "Target frame range f\(start) to f\(end)")
        }
        if let start = c.startFrame {
            return ("f\(start)", "Target start frame f\(start)")
        }
        if let end = c.endFrame {
            return ("f\(end)", "Target end frame f\(end)")
        }
        return nil
    }
}
