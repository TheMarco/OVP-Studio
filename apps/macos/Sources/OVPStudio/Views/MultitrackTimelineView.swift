import SwiftUI
import AppKit
import UniformTypeIdentifiers

/// Option-drag bypasses magnetic snapping (V4 §2.3: "A modifier disables snapping").
private func snapModifierBypassed() -> Bool {
    NSEvent.modifierFlags.contains(.option)
}

// The film moves with the pointer under a fixed timeline window.
func slipDelta(_ translation: CGFloat, pixelsPerFrame: CGFloat) -> Int64 {
    -Int64((translation / pixelsPerFrame).rounded())
}

// The ruler and the scrollable content must start at the same x, even when
// the entire cut is narrower than the viewport on a large display.
func timelineContentWidth(viewport: CGFloat, frames: Int64, pixelsPerFrame: CGFloat) -> CGFloat {
    max(viewport, 1080, (CGFloat(frames) + 72) * pixelsPerFrame)
}

struct MultitrackTimelineView: View {
    @Bindable var store: StudioStore
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.accessibilityDifferentiateWithoutColor) private var differentiateWithoutColor
    @State private var hScrollOffset: CGFloat = 0
    @State private var viewportWidth: CGFloat = 1440
    private var visibleFrames: Range<Int64> {
        let padding: CGFloat = 240
        let left = Int64(max(0, (hScrollOffset - padding) / store.pixelsPerFrame))
        let right = Int64(ceil((hScrollOffset + viewportWidth + padding) / store.pixelsPerFrame))
        return left..<right
    }
    @State private var showClipList = false
    @State private var hoverFrame: Int64?
    @State private var isDropTargeted: Bool = false
    @State private var poolDrop: MediaDropPreview?

    private let headerWidth: CGFloat = 216
    private let rulerHeight: CGFloat = 28

    private var timelineWidth: CGFloat {
        timelineContentWidth(viewport: viewportWidth, frames: store.totalFrames, pixelsPerFrame: store.pixelsPerFrame)
    }

    private var totalLanesHeight: CGFloat {
        guard let seq = store.sequence else { return 240 }
        return max(180, CGFloat(seq.trackOrder.count) * (store.trackHeight + 1) + 48)
    }

    var body: some View {
        VStack(spacing: 0) {
            // Top Row: Track Header Corner + Synchronized Time Ruler
            HStack(spacing: 0) {
                HStack(spacing: 6) {
                    Button { showClipList.toggle() } label: {
                        Image(systemName: "list.bullet")
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(showClipList ? "Hide clip list" : "Show clip list")
                    .help("Toggle the keyboard clip list")
                    .keyboardShortcut("l", modifiers: [.command, .option])
                    Text("TIMELINE")
                        .font(.system(size: 10, weight: .bold))
                        .foregroundStyle(StudioTheme.textMuted)
                        .tracking(0.8)
                    Spacer()
                    Button { store.trackHeight = max(54, store.trackHeight - 10) } label: {
                        Image(systemName: "arrow.down.right.and.arrow.up.left")
                            .font(.system(size: 9.5))
                            .foregroundStyle(StudioTheme.textMuted)
                    }
                    .buttonStyle(.plain)
                    .help("Compact Tracks")
                    .accessibilityLabel("Compact tracks")

                    Button { store.trackHeight = min(116, store.trackHeight + 10) } label: {
                        Image(systemName: "arrow.up.left.and.arrow.down.right")
                            .font(.system(size: 9.5))
                            .foregroundStyle(StudioTheme.textMuted)
                    }
                    .buttonStyle(.plain)
                    .help("Expand Tracks")
                    .accessibilityLabel("Expand tracks")

                    Menu {
                        Button("Add Video Track") { store.addTrack(kind: "video") }
                        Button("Add Audio Track (48 kHz)") { store.addTrack(kind: "audio") }
                    } label: {
                        Image(systemName: "plus.circle.fill")
                            .font(.system(size: 12))
                            .foregroundStyle(StudioTheme.studioCyan)
                    }
                    .menuStyle(.borderlessButton)
                    .fixedSize()
                    .help("Add Track").helpSpotlight("new-track")
                    .accessibilityLabel("Add track")
                }
                .padding(.horizontal, 10)
                .frame(width: headerWidth, height: rulerHeight)
                .background(StudioTheme.bgElevated)
                .overlay(alignment: .trailing) { Rectangle().fill(StudioTheme.border).frame(width: 1) }

                GeometryReader { reader in
                    TimelineRulerCanvas(store: store, width: reader.size.width, height: rulerHeight, offset: hScrollOffset)
                        .onChange(of: reader.size.width, initial: true) { _, width in viewportWidth = width }
                }
                .frame(height: rulerHeight).helpSpotlight("ruler")
                .clipped()
                .background(StudioTheme.bgVoid)
            }
            .overlay(alignment: .bottom) { Rectangle().fill(StudioTheme.border).frame(height: 1) }

            // Scrollable Tracks Body
            if let seq = store.sequence {
                ScrollView(.vertical, showsIndicators: true) {
                    HStack(alignment: .top, spacing: 0) {
                        // Left Track Headers Column
                        VStack(spacing: 0) {
                            ForEach(Array(seq.trackOrder.enumerated()), id: \.element) { idx, tid in
                                if let tr = seq.tracks[tid] {
                                    TrackHeaderRow(
                                        store: store,
                                        trackId: tid,
                                        track: tr,
                                        accent: StudioTheme.trackColor(idx),
                                        height: store.trackHeight,
                                        isDropTargetTrack: store.dragPreview?.targetTrackId == tid
                                    )
                                    Rectangle().fill(StudioTheme.border).frame(height: 1)
                                }
                            }
                            HStack(spacing: 10) {
                                Button { store.addTrack(kind: "video") } label: {
                                    Label("+ Video", systemImage: "film")
                                        .font(.system(size: 10, weight: .medium))
                                        .foregroundStyle(StudioTheme.textSecondary)
                                }
                                .buttonStyle(.plain)
                                Button { store.addTrack(kind: "audio") } label: {
                                    Label("+ Audio", systemImage: "waveform")
                                        .font(.system(size: 10, weight: .medium))
                                        .foregroundStyle(StudioTheme.textSecondary)
                                }
                                .buttonStyle(.plain)
                            }
                            .frame(width: headerWidth, height: 44)
                            .background(StudioTheme.bgPanel.opacity(0.6))
                        }
                        .frame(width: headerWidth)
                        .helpSpotlight("track-lock")
                        .overlay(alignment: .trailing) { Rectangle().fill(StudioTheme.border).frame(width: 1) }

                        // Right Horizontal Scrollable Timeline Lanes
                        ScrollView(.horizontal, showsIndicators: true) {
                            ZStack(alignment: .topLeading) {
                                // Sync Ruler scroll offset
                                GeometryReader { g in
                                    let off = max(0, -g.frame(in: .named("ovpTimelineScroll")).minX)
                                    Color.clear.onChange(of: off, initial: true) { _, next in
                                        if abs(next - hScrollOffset) > 0.25 {
                                            hScrollOffset = next
                                        }
                                    }
                                }
                                .frame(width: 1, height: 1)

                                // Subtle vertical second gridlines
                                TimelineGridCanvas(
                                    offset: hScrollOffset,
                                    ppf: store.pixelsPerFrame,
                                    nominalFps: max(1, Int(seq.fps.seconds.rounded()))
                                )
                                .frame(width: viewportWidth, height: totalLanesHeight)
                                .offset(x: hScrollOffset)
                                .allowsHitTesting(false)

                                // Keep fixed-width lanes on the ruler origin as the dividers expand.
                                VStack(alignment: .leading, spacing: 0) {
                                    ForEach(Array(seq.trackOrder.enumerated()), id: \.element) { idx, tid in
                                        if let tr = seq.tracks[tid] {
                                            TimelineTrackLane(
                                                store: store,
                                                sequence: seq,
                                                trackIndex: idx,
                                                trackId: tid,
                                                track: tr,
                                                accent: StudioTheme.trackColor(idx),
                                                width: timelineWidth,
                                                height: store.trackHeight,
                                                frames: visibleFrames,
                                                scrollOffset: hScrollOffset,
                                                hoverFrame: $hoverFrame
                                            )
                                            Rectangle().fill(StudioTheme.border).frame(height: 1)
                                        }
                                    }
                                    Color.clear.frame(width: timelineWidth, height: 44)
                                }

                                // In/Out Range Highlight
                                if let iF = store.inFrame, let oF = store.outFrame, oF > iF {
                                    let x0 = CGFloat(iF) * store.pixelsPerFrame
                                    let w = max(2, CGFloat(oF - iF) * store.pixelsPerFrame)
                                    Rectangle()
                                        .fill(StudioTheme.studioCyan.opacity(0.10))
                                        .overlay(alignment: .leading) { Rectangle().fill(StudioTheme.studioCyan.opacity(0.6)).frame(width: 1) }
                                        .overlay(alignment: .trailing) { Rectangle().fill(StudioTheme.studioCyan.opacity(0.6)).frame(width: 1) }
                                        .frame(width: w, height: totalLanesHeight)
                                        .offset(x: x0)
                                        .allowsHitTesting(false)
                                }

                                // Magnetic Snap Guide Line across ALL lanes during drag/trim!
                                if let snapF = store.dragPreview?.snapGuideFrame {
                                    Rectangle()
                                        .fill(StudioTheme.studioCyan)
                                        .frame(width: differentiateWithoutColor ? 2.5 : 1.5, height: totalLanesHeight)
                                        .shadow(color: StudioTheme.studioCyan.opacity(0.75), radius: reduceMotion ? 0 : 4)
                                        .offset(x: CGFloat(snapF) * store.pixelsPerFrame)
                                        .allowsHitTesting(false)
                                }

                                // Razor Tool Red Cut Guide
                                if store.activeTool == .razor, let hf = hoverFrame {
                                    Rectangle()
                                        .fill(StudioTheme.dangerRed.opacity(0.85))
                                        .frame(width: 1.5, height: totalLanesHeight)
                                        .offset(x: CGFloat(hf) * store.pixelsPerFrame)
                                        .allowsHitTesting(false)
                                }

                                // Master Playhead Needle
                                let px = CGFloat(store.currentFrame) * store.pixelsPerFrame
                                ZStack(alignment: .top) {
                                    Rectangle()
                                        .fill(StudioTheme.dangerRed)
                                        .frame(width: 1.5, height: totalLanesHeight)
                                        .shadow(color: StudioTheme.dangerRed.opacity(0.55), radius: reduceMotion ? 0 : 3)
                                    PlayheadCapShape()
                                        .fill(StudioTheme.dangerRed)
                                        .frame(width: 11, height: 9)
                                }
                                .offset(x: px - 5.5)
                                .allowsHitTesting(false)
                            }
                            .frame(width: timelineWidth, height: totalLanesHeight, alignment: .topLeading)
                            .contentShape(Rectangle())
                            .overlay(alignment: .topLeading) {
                                if let poolDrop {
                                    MediaDropOverlay(preview: poolDrop, sequence: seq, ppf: store.pixelsPerFrame,
                                                     height: store.trackHeight, scroll: hScrollOffset, viewport: viewportWidth)
                                }
                            }
                            .onDrop(of: [.studioPoolItem], delegate: MediaPoolDrop(store: store, preview: $poolDrop))
                            .onChange(of: store.activeBranch) { poolDrop = nil }
                        }
                        .coordinateSpace(name: "ovpTimelineScroll")
                        .background(StudioTheme.bgCanvas)
                    }
                }
                .onDrop(of: [.fileURL], isTargeted: $isDropTargeted) { providers in
                    handleFinderDrop(providers)
                }
                .overlay {
                    if isDropTargeted {
                        RoundedRectangle(cornerRadius: 8)
                            .strokeBorder(StudioTheme.studioCyan, style: StrokeStyle(lineWidth: 2, dash: [8, 4]))
                            .background(StudioTheme.studioCyan.opacity(0.08))
                            .padding(6)
                            .allowsHitTesting(false)
                    }
                }
            }

            if showClipList { accessibleClipStrip.frame(height: 34) }
        }
        .onKeyPress(.escape) {
            // V4 §2.2: Escape discards the in-progress gesture (ghost cleared, nothing committed).
            if store.dragPreview != nil {
                store.dragCancelled = true
                store.dragPreview = nil
                return .handled
            }
            return .ignored
        }
        .background(StudioTheme.bgCanvas)
        .overlay(alignment: .top) { Rectangle().fill(StudioTheme.border).frame(height: 1) }
    }

    private var sortedClipEntries: [(id: String, clip: ClipModel)] {
        guard let seq = store.sequence else { return [] }
        var out: [(id: String, clip: ClipModel)] = []
        for tid in seq.trackOrder {
            let ids = seq.clips.filter { $0.value.trackId == tid }.sorted { $0.value.start < $1.value.start }
            out.append(contentsOf: ids.map { (id: $0.key, clip: $0.value) })
        }
        return out
    }

    private func focusClipStep(_ direction: Int) {
        let entries = sortedClipEntries
        guard !entries.isEmpty, let seq = store.sequence else { return }
        let current = entries.firstIndex(where: { $0.id == store.selectedClipId }) ?? (direction > 0 ? -1 : entries.count)
        let next = min(max(0, current + direction), entries.count - 1)
        let entry = entries[next]
        store.selectedClipId = entry.id
        store.seek(to: clipFrameBounds(entry.clip, in: seq).start)
    }

    /// Keyboard-selectable clip list (V4 §2.4 accessible list view): Tab + Return,
    /// Left/Right steps selection and follows with the playhead.
    @ViewBuilder
    private var accessibleClipStrip: some View {
        if let seq = store.sequence {
            let entries = sortedClipEntries
            VStack(spacing: 0) {
                Rectangle().fill(StudioTheme.border).frame(height: 1)
                ScrollView(.horizontal, showsIndicators: false) {
                    LazyHStack(spacing: 6) {
                        Text("CLIPS")
                            .font(.system(size: 9, weight: .bold, design: .monospaced))
                            .foregroundStyle(StudioTheme.textMuted)
                            .accessibilityHidden(true)
                        ForEach(entries, id: \.id) { entry in
                            let b = clipFrameBounds(entry.clip, in: seq)
                            let selected = store.isClipSelected(entry.id)
                            Button {
                                store.selectClip(entry.id, extending: NSEvent.modifierFlags.contains(.command))
                                store.seek(to: b.start)
                            } label: {
                                Text("\(entry.clip.name) • \(entry.id)")
                                    .font(.system(size: 10, weight: selected ? .bold : .medium, design: .monospaced))
                                    .foregroundStyle(selected ? StudioTheme.bgVoid : StudioTheme.textSecondary)
                                    .padding(.horizontal, 7)
                                    .padding(.vertical, 3)
                                    .background(selected ? StudioTheme.studioCyan : StudioTheme.bgElevated, in: RoundedRectangle(cornerRadius: 4))
                            }
                            .buttonStyle(.plain)
                            .accessibilityLabel("Clip \(entry.clip.name), track \(entry.clip.trackId), start frame \(b.start), length \(b.end - b.start) frames")
                            .accessibilityHint("Selects the clip and moves the playhead to its start")
                            .accessibilityAddTraits(selected ? [.isSelected] : [])
                            .help("Select \(entry.id) at f\(b.start)")
                        }
                    }
                    .padding(.horizontal, 10)
                    .padding(.vertical, 5)
                }
                .background(StudioTheme.bgPanel)
                .accessibilityElement(children: .contain)
                .accessibilityLabel("Timeline clips, keyboard list")
            }
            .onKeyPress(.leftArrow) { focusClipStep(-1); return .handled }
            .onKeyPress(.rightArrow) { focusClipStep(1); return .handled }
        }
    }

    private func handleFinderDrop(_ providers: [NSItemProvider]) -> Bool {
        for p in providers {
            p.loadObject(ofClass: NSURL.self) { item, _ in
                if let url = item as? URL {
                    Task { @MainActor in store.importMediaURL(url, autoAppend: true) }
                } else if let url = item as? URL {
                    Task { @MainActor in store.importMediaURL(url, autoAppend: true) }
                }
            }
        }
        return true
    }
}

private struct PlayheadCapShape: Shape {
    func path(in rect: CGRect) -> Path {
        var p = Path()
        p.move(to: CGPoint(x: rect.minX, y: rect.minY))
        p.addLine(to: CGPoint(x: rect.maxX, y: rect.minY))
        p.addLine(to: CGPoint(x: rect.maxX, y: rect.midY))
        p.addLine(to: CGPoint(x: rect.midX, y: rect.maxY))
        p.addLine(to: CGPoint(x: rect.minX, y: rect.midY))
        p.closeSubpath()
        return p
    }
}

// ============================================================================
// Pixel-Locked Time Ruler
// ============================================================================

private struct TimelineRulerCanvas: View {
    @Bindable var store: StudioStore
    let width: CGFloat
    let height: CGFloat
    let offset: CGFloat

    var body: some View {
        let fps = store.sequence?.fps ?? WireRational(n: 24000, d: 1001)
        let nominal = max(1, Int(fps.seconds.rounded()))
        let stepFrames = store.pixelsPerFrame >= 5.0 ? (nominal / 2) : nominal

        Canvas { ctx, size in
            let maxF = Int(ceil((size.width + offset) / store.pixelsPerFrame))
            let ranged = store.participants.filter { $0.startFrame != nil && $0.endFrame != nil }
            let stripe = min(3, 12 / CGFloat(max(1, ranged.count)))
            for (row, agent) in ranged.enumerated() {
                guard let lo = agent.startFrame, let hi = agent.endFrame else { continue }
                let x = max(0, CGFloat(lo) * store.pixelsPerFrame - offset)
                let end = min(size.width, CGFloat(hi) * store.pixelsPerFrame - offset)
                if end > x {
                    let rect = CGRect(x: x, y: size.height - CGFloat(row + 1) * stripe,
                                      width: end - x, height: stripe)
                    ctx.fill(Path(rect), with: .color(agent.color.opacity(agent.paused ? 0.45 : 1)))
                }
            }
            for (id, marker) in store.sequence?.markers ?? [:] where !id.hasPrefix("music_beat_") {
                let x = CGFloat(marker.frame) * store.pixelsPerFrame - offset
                let w = max(3, CGFloat(marker.length ?? 0) * store.pixelsPerFrame)
                if x + w >= 0 && x <= size.width {
                    ctx.fill(Path(CGRect(x:x, y:0, width:w, height:5)), with: .color(marker.kind == "chapter" ? .orange : .purple))
                }
            }
            for marker in store.musicMarkers {
                let x = CGFloat(marker.frame) * store.pixelsPerFrame - offset
                if x >= 0 && x <= size.width {
                    let bar = marker.label.hasPrefix("Bar ")
                    let h: CGFloat = bar ? 9 : 4
                    ctx.fill(Path(CGRect(x:x,y:size.height-h,width:bar ? 2 : 1,height:h)), with: .color(StudioTheme.studioCyan.opacity(bar ? 1 : 0.6)))
                }
            }
            let tickStep = max(1, stepFrames)
            var f = max(0, Int((offset - 100) / store.pixelsPerFrame) / tickStep * tickStep)
            while f <= maxF {
                let x = CGFloat(f) * store.pixelsPerFrame - offset
                var tick = Path()
                let isMajor = f % nominal == 0
                tick.move(to: CGPoint(x: x, y: isMajor ? 4 : size.height * 0.55))
                tick.addLine(to: CGPoint(x: x, y: size.height))
                ctx.stroke(tick, with: .color(isMajor ? StudioTheme.border : StudioTheme.borderSubtle), lineWidth: 1)

                if isMajor {
                    let label = formatSmpte(Int64(f), fps: fps)
                    ctx.draw(
                        Text(label)
                            .font(.system(size: 9.5, weight: .medium, design: .monospaced))
                            .foregroundStyle(StudioTheme.textMuted),
                        at: CGPoint(x: x + 4, y: 8),
                        anchor: .topLeading
                    )
                }
                f += max(1, stepFrames)
            }
        }
        .frame(width: width, height: height)
        .contentShape(Rectangle())
        .gesture(
            DragGesture(minimumDistance: 0)
                .onChanged { val in
                    let rawF = Int64(max(0, ((val.location.x + offset) / store.pixelsPerFrame).rounded()))
                    let target = snapModifierBypassed() ? rawF : store.snapFrame(rawF).frame
                    store.seek(to: target)
                }
        )
    }
}

private struct TimelineGridCanvas: View {
    let offset: CGFloat
    let ppf: CGFloat
    let nominalFps: Int

    var body: some View {
        Canvas { ctx, size in
            var f = Int(offset / ppf) / nominalFps * nominalFps
            while f <= Int((offset + size.width) / ppf) {
                let x = CGFloat(f) * ppf - offset
                var p = Path()
                p.move(to: CGPoint(x: x, y: 0))
                p.addLine(to: CGPoint(x: x, y: size.height))
                ctx.stroke(p, with: .color(Color.white.opacity(0.035)), lineWidth: 1)
                f += nominalFps
            }
        }
    }
}

// ============================================================================
// Track Header Row
// ============================================================================

private struct TrackHeaderRow: View {
    @Bindable var store: StudioStore
    let trackId: String
    let track: TrackModel
    let accent: Color
    let height: CGFloat
    let isDropTargetTrack: Bool

    var body: some View {
        HStack(spacing: 0) {
            Rectangle().fill(isDropTargetTrack ? StudioTheme.studioCyan : accent).frame(width: 4)
            VStack(alignment: .leading, spacing: 5) {
                HStack(spacing: 6) {
                    Text(trackId.uppercased())
                        .font(.system(size: 9.5, weight: .heavy, design: .monospaced))
                        .foregroundStyle(accent)
                    Text(track.name)
                        .font(.system(size: 11.5, weight: .semibold))
                        .foregroundStyle(StudioTheme.textPrimary)
                        .lineLimit(1)
                    Spacer()
                    Text(track.kind == "audio" ? "48k" : "fps")
                        .font(.system(size: 9, weight: .semibold, design: .monospaced))
                        .foregroundStyle(StudioTheme.textMuted)
                }

                HStack(spacing: 5) {
                    Button {
                        store.toggleTrack(trackId: trackId, field: "enabled")
                    } label: {
                        Text(track.enabled ? (track.kind == "audio" ? "ON" : "VIS") : "MUTE")
                            .font(.system(size: 9, weight: .bold, design: .monospaced))
                            .padding(.horizontal, 6)
                            .frame(height: 18)
                            .foregroundStyle(!track.enabled ? StudioTheme.bgVoid : StudioTheme.textSecondary)
                            .background(!track.enabled ? StudioTheme.muteOrange : StudioTheme.bgVoid, in: RoundedRectangle(cornerRadius: 3))
                    }
                    .buttonStyle(.plain)

                    Button {
                        store.toggleTrack(trackId: trackId, field: "locked")
                    } label: {
                        Image(systemName: track.locked ? "lock.fill" : "lock.open")
                            .font(.system(size: 9.5, weight: .semibold))
                            .frame(width: 22, height: 18)
                            .foregroundStyle(track.locked ? StudioTheme.bgVoid : StudioTheme.textMuted)
                            .background(track.locked ? StudioTheme.dangerRed : StudioTheme.bgVoid, in: RoundedRectangle(cornerRadius: 3))
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel((track.locked ? "Unlock " : "Lock ") + track.name)
                    .help(track.locked ? "Unlock this track to edit it" : "Lock this track to protect it from edits")

                    if let mix = track.mix {
                        Spacer()
                        Text(String(format: "%+.0f dB", mix.gainDb))
                            .font(.system(size: 9.5, weight: .medium, design: .monospaced))
                            .foregroundStyle(StudioTheme.timecodeGreen)
                            .contextMenu {
                                ForEach([6.0, 3.0, 0.0, -3.0, -6.0, -12.0], id: \.self) { g in
                                    Button(String(format: "Gain %+.0f dB", g)) {
                                        store.setTrackMix(trackId: trackId, gainDb: g, pan: mix.pan)
                                    }
                                }
                            }
                            .help("Right-click to adjust track gain")
                    }
                }
            }
            .padding(.horizontal, 8)
            .padding(.vertical, 6)
        }
        .frame(width: 216, height: height)
        .background(isDropTargetTrack ? StudioTheme.studioCyan.opacity(0.12) : StudioTheme.bgPanel)
    }
}

// ============================================================================
// Interactive Track Lane + Filmstrips + Dissolve Blocks + Keyframe Diamonds
// ============================================================================

private struct TimelineTrackLane: View {
    @Bindable var store: StudioStore
    let sequence: SequenceModel
    let trackIndex: Int
    let trackId: String
    let track: TrackModel
    let accent: Color
    let width: CGFloat
    let height: CGFloat
    let frames: Range<Int64>
    let scrollOffset: CGFloat
    @Binding var hoverFrame: Int64?

    private var visibleClips: [(key: String, value: ClipModel)] {
        let spans = store.timelineIndex.visible(trackId, in: frames)
        var clips: [(key: String, value: ClipModel)] = spans.compactMap { span in
            guard let clip = sequence.clips[span.id] else { return nil }
            return (span.id, clip)
        }
        // The active drag must keep its view identity when it leaves the viewport.
        if let id = store.dragPreview?.activeClipId, let clip = sequence.clips[id],
           clip.trackId == trackId, !spans.contains(where: { $0.id == id }) {
            clips.append((id, clip))
            clips.sort { $0.value.start < $1.value.start }
        }
        return clips
    }

    var body: some View {
        let laneClips = visibleClips

        let laneTransitions = sequence.transitions.filter { _, trn in
            sequence.clips[trn.left]?.trackId == trackId && trn.kind.stringValue != "equalPower"
        }

        let adjacentCuts: [(leftId: String, rightId: String, cutFrame: Int64)] = {
            guard track.kind == "video" && laneClips.count > 1 else { return [] }
            var cuts: [(String, String, Int64)] = []
            for i in 0..<(laneClips.count - 1) {
                let l = laneClips[i]
                let r = laneClips[i + 1]
                if l.value.start + l.value.length == r.value.start {
                    let exists = laneTransitions.values.contains { $0.left == l.key && $0.right == r.key }
                    if !exists {
                        cuts.append((l.key, r.key, r.value.start))
                    }
                }
            }
            return cuts
        }()

        let overlays = store.showDraftOverlay
            ? store.activeDraftOverlays.filter { $0.trackId == trackId }
            : []

        let isDropHighlight = store.dragPreview?.targetTrackId == trackId

        ZStack(alignment: .topLeading) {
            Rectangle()
                .fill(isDropHighlight ? StudioTheme.studioCyan.opacity(0.08) : Color.clear)
                .frame(width: width, height: height)
                .contentShape(Rectangle())
                .onContinuousHover { phase in
                    switch phase {
                    case .active(let pt):
                        hoverFrame = Int64(max(0, (pt.x / store.pixelsPerFrame).rounded()))
                    case .ended:
                        hoverFrame = nil
                    }
                }

            if store.dragPreview == nil && !track.locked {
                ForEach(laneClips, id: \.key) { id,c in
                    if let gap=store.timelineIndex.gapBefore[id], CGFloat(gap)*store.pixelsPerFrame>36 {
                        let start=clipFrameBounds(c,in:sequence).start
                        Button { store.editAction("closeGap",["clipId":id]) } label: {
                            Image(systemName:"arrow.right.and.line.vertical.and.arrow.left")
                                .frame(width:24,height:20).contentShape(Rectangle())
                        }.buttonStyle(.plain).foregroundStyle(.secondary)
                            .help("Close the gap before \(c.name) · \(gap) frames")
                            .accessibilityLabel("Close gap before \(c.name)")
                            .offset(x:CGFloat(start)*store.pixelsPerFrame-31,y:height/2-10)
                    }
                }
            }
            ForEach(laneClips, id: \.key) { clipId, clip in
                InteractiveClipBlock(
                    store: store,
                    sequence: sequence,
                    trackIndex: trackIndex,
                    clipId: clipId,
                    clip: clip,
                    track: track,
                    accent: accent,
                    laneHeight: height,
                    scrollOffset: scrollOffset
                )
            }

            // Quick-Add Dissolve Cut Markers on adjacent video cuts
            ForEach(adjacentCuts, id: \.cutFrame) { cut in
                Button {
                    store.putDissolve(leftClipId: cut.leftId, rightClipId: cut.rightId, before: 6, after: 6)
                } label: {
                    Image(systemName: "plus.diamond.fill")
                        .font(.system(size: 10))
                        .foregroundStyle(StudioTheme.textSecondary.opacity(0.75))
                        .padding(3)
                        .background(StudioTheme.bgVoid.opacity(0.72), in: Circle())
                }
                .buttonStyle(.plain)
                .offset(x: CGFloat(cut.cutFrame) * store.pixelsPerFrame - 8, y: height - 22)
                .help("Add 12-frame Linear Dissolve between \(cut.leftId) & \(cut.rightId)")
                .accessibilityLabel("Add 12-frame dissolve between \(cut.leftId) and \(cut.rightId)")
            }

            // Visual Draggable Dissolve Transition Blocks straddling cuts!
            ForEach(Array(laneTransitions.keys.sorted()), id: \.self) { trId in
                if let trn = laneTransitions[trId], let leftClip = sequence.clips[trn.left] {
                    DissolveTransitionBlock(
                        store: store,
                        transitionId: trId,
                        transition: trn,
                        cutFrame: leftClip.start + leftClip.length,
                        laneHeight: height
                    )
                }
            }

            if store.showAgentPreviews, !store.participants.isEmpty, let revision = store.project?.revision {
                AgentOutlines(agents: store.participants, revision: revision, trackId: trackId,
                              frames: frames, scale: store.pixelsPerFrame, width: width, height: height)
                    .allowsHitTesting(false)
            }

            // Pending Agent Proposal Draft Overlays (Diagonal Hatching + Solid Amber Edge)
            ForEach(overlays) { ov in
                let hx = CGFloat(ov.hatchStartFrame) * store.pixelsPerFrame
                let hw = max(4, CGFloat(ov.hatchEndFrame - ov.hatchStartFrame) * store.pixelsPerFrame)
                let ex = CGFloat(ov.proposedEdgeFrame) * store.pixelsPerFrame

                HatchedRemovalOverlay()
                    .frame(width: hw, height: height - 10)
                    .offset(x: hx, y: 5)
                    .allowsHitTesting(false)

                Rectangle()
                    .fill(StudioTheme.pendingAmber)
                    .frame(width: 3, height: height - 6)
                    .shadow(color: StudioTheme.pendingAmber.opacity(0.6), radius: 3)
                    .offset(x: ex - 1.5, y: 3)
                    .allowsHitTesting(false)
            }
        }
        .frame(width: width, height: height, alignment: .topLeading)
    }
}

// Keep agent hints inside the existing lane. A suggested move must never
// enlarge the timeline, intercept a trim, or move the scroll position.
private struct AgentOutlines: View {
    let agents: [Collaborator]
    let revision: Int64
    let trackId: String
    let frames: Range<Int64>
    let scale: CGFloat
    let width: CGFloat
    let height: CGFloat

    var body: some View {
        let active = agents.filter { $0.previewRevision == revision && !$0.paused }
        ZStack(alignment: .topLeading) {
            ForEach(Array(active.enumerated()), id: \.element.id) { row, agent in
                ForEach(agent.preview, id: \.clipId) { item in
                    if item.trackId == trackId, item.startFrame < frames.upperBound, item.endFrame > frames.lowerBound {
                        let x = CGFloat(item.startFrame) * scale
                        let end = min(width, CGFloat(item.endFrame) * scale)
                        let inset = 2 + CGFloat(row % 6) * 2
                        if end > x {
                            RoundedRectangle(cornerRadius: 4)
                                .fill(agent.color.opacity(0.12))
                                .overlay(RoundedRectangle(cornerRadius: 4).strokeBorder(agent.color,
                                    style: StrokeStyle(lineWidth: 1.5, dash: [5, 3])))
                                .overlay(alignment: .leading) {
                                    if end - x > 66 {
                                        Text("Pending · \(agent.label)")
                                            .font(.system(size: 9, weight: .semibold))
                                            .foregroundStyle(agent.color)
                                            .lineLimit(1)
                                            .padding(.horizontal, 4)
                                            .background(StudioTheme.bgHeader)
                                            .padding(3)
                                    }
                                }
                                .frame(width: end - x, height: max(2, height - 2 * inset))
                                .offset(x: x, y: inset)
                                .accessibilityLabel("Pending \(agent.label) edit to \(item.clipId), frames \(item.startFrame) through \(item.endFrame - 1)")
                        }
                    }
                }
            }
        }.frame(width: width, height: height, alignment: .topLeading).clipped()
    }
}

// ============================================================================
// Draggable Linear Dissolve Block on Cut Boundary
// ============================================================================

private struct DissolveTransitionBlock: View {
    @Bindable var store: StudioStore
    let transitionId: String
    let transition: TransitionModel
    let cutFrame: Int64
    let laneHeight: CGFloat

    @State private var extraBefore: Int64 = 0
    @State private var extraAfter: Int64 = 0

    var body: some View {
        let effBefore = max(1, transition.before + extraBefore)
        let effAfter = max(1, transition.after + extraAfter)
        let startF = cutFrame - effBefore
        let totalF = effBefore + effAfter
        let x = CGFloat(startF) * store.pixelsPerFrame
        let w = max(24, CGFloat(totalF) * store.pixelsPerFrame)

        ZStack {
            // Diagonal crossfade bowtie fill
            Canvas { ctx, size in
                var leftTri = Path()
                leftTri.move(to: .zero)
                leftTri.addLine(to: CGPoint(x: size.width, y: 0))
                leftTri.addLine(to: CGPoint(x: 0, y: size.height))
                leftTri.closeSubpath()
                ctx.fill(leftTri, with: .color(StudioTheme.studioCyan.opacity(0.32)))

                var rightTri = Path()
                rightTri.move(to: CGPoint(x: size.width, y: 0))
                rightTri.addLine(to: CGPoint(x: size.width, y: size.height))
                rightTri.addLine(to: CGPoint(x: 0, y: size.height))
                rightTri.closeSubpath()
                ctx.fill(rightTri, with: .color(StudioTheme.studioBlue.opacity(0.38)))

                var diag = Path()
                diag.move(to: CGPoint(x: 0, y: size.height))
                diag.addLine(to: CGPoint(x: size.width, y: 0))
                ctx.stroke(diag, with: .color(Color.white.opacity(0.65)), lineWidth: 1)
            }
            .clipShape(RoundedRectangle(cornerRadius: 4))
            .overlay(RoundedRectangle(cornerRadius: 4).stroke(StudioTheme.studioCyan, lineWidth: 1))

            Text("✕ \(totalF)f")
                .font(.system(size: 8.5, weight: .heavy, design: .monospaced))
                .foregroundStyle(.white)
                .padding(.horizontal, 4)
                .padding(.vertical, 1)
                .background(Color.black.opacity(0.72), in: RoundedRectangle(cornerRadius: 3))

            // Left / Right duration drag handles
            HStack {
                Rectangle()
                    .fill(Color.white.opacity(0.001))
                    .frame(width: 6)
                    .cursorResize()
                    .gesture(
                        DragGesture(minimumDistance: 2)
                            .onChanged { val in
                                extraBefore = Int64((-val.translation.width / store.pixelsPerFrame).rounded())
                            }
                            .onEnded { _ in
                                let nb = max(1, transition.before + extraBefore)
                                extraBefore = 0
                                store.putDissolve(transitionId: transitionId, leftClipId: transition.left, rightClipId: transition.right, before: nb, after: transition.after)
                            }
                    )
                Spacer()
                Rectangle()
                    .fill(Color.white.opacity(0.001))
                    .frame(width: 6)
                    .cursorResize()
                    .gesture(
                        DragGesture(minimumDistance: 2)
                            .onChanged { val in
                                extraAfter = Int64((val.translation.width / store.pixelsPerFrame).rounded())
                            }
                            .onEnded { _ in
                                let na = max(1, transition.after + extraAfter)
                                extraAfter = 0
                                store.putDissolve(transitionId: transitionId, leftClipId: transition.left, rightClipId: transition.right, before: transition.before, after: na)
                            }
                    )
            }
        }
        .frame(width: w, height: laneHeight - 16)
        .offset(x: x, y: 8)
        .contextMenu {
            if store.project?.schemaVersion == "5.0.0-draft.1" {
                Button("Smooth Dissolve") {
                    store.putDissolve(transitionId: transitionId, leftClipId: transition.left, rightClipId: transition.right, before: transition.before, after: transition.after, smooth: true)
                }
                Button("Linear Dissolve") {
                    store.putDissolve(transitionId: transitionId, leftClipId: transition.left, rightClipId: transition.right, before: transition.before, after: transition.after, smooth: false)
                }
            }
            Button("Set 8-Frame Dissolve (4+4)") {
                store.putDissolve(transitionId: transitionId, leftClipId: transition.left, rightClipId: transition.right, before: 4, after: 4)
            }
            Button("Set 16-Frame Dissolve (8+8)") {
                store.putDissolve(transitionId: transitionId, leftClipId: transition.left, rightClipId: transition.right, before: 8, after: 8)
            }
            Button("Set 24-Frame Dissolve (12+12)") {
                store.putDissolve(transitionId: transitionId, leftClipId: transition.left, rightClipId: transition.right, before: 12, after: 12)
            }
            Divider()
            Button("Remove Dissolve", role: .destructive) {
                store.removeTransition(transitionId: transitionId)
            }
        }
        .help("Linear Dissolve (\(totalF)f) — Drag edges to resize or right-click to edit/remove")
    }
}

// ============================================================================
// Direct-Manipulation Clip Block (Filmstrip, Waveforms, Cross-Track, Linked Ghost, Keyframes)
// ============================================================================

private struct InteractiveClipBlock: View {
    @GestureState private var editingClip = false
    @Bindable var store: StudioStore
    let sequence: SequenceModel
    let trackIndex: Int
    let clipId: String
    let clip: ClipModel
    let track: TrackModel
    let accent: Color
    let laneHeight: CGFloat
    let scrollOffset: CGFloat
    @Environment(\.accessibilityDifferentiateWithoutColor) private var differentiateWithoutColor

    var body: some View {
        let bounds = clipFrameBounds(clip, in: sequence)

        // Check if this clip, its linked partner, or a fellow multi-selected clip is being dragged/trimmed!
        let dp = store.dragPreview
        let isPrimaryDrag = dp?.activeClipId == clipId
        let isLinkedDrag = !isPrimaryDrag && store.linkSelectionEnabled && dp?.linkGroup != nil && dp?.linkGroup == clip.linkGroup
        let isGroupDrag = !isPrimaryDrag && (dp.map { store.isClipSelected(clipId) && store.isClipSelected($0.activeClipId) } == true)
        let inDrag = isPrimaryDrag || isLinkedDrag || isGroupDrag

        let moveDelta = inDrag ? (dp?.moveDeltaFrames ?? 0) : 0
        let headDelta = inDrag ? (dp?.headTrimDeltaFrames ?? 0) : 0
        let tailDelta = inDrag ? (dp?.tailTrimDeltaFrames ?? 0) : 0

        let effStart = max(0, bounds.start + moveDelta + headDelta)
        let effEnd = max(effStart + 4, bounds.end + moveDelta + tailDelta)
        let leftPx = CGFloat(effStart) * store.pixelsPerFrame
        let widthPx = max(18, CGFloat(effEnd - effStart) * store.pixelsPerFrame)

        let isSelected = store.isClipSelected(clipId)
        let isAudio = track.kind == "audio"
        let mediaKey = "\(clip.source.assetId ?? ""):\(clip.source.streamId ?? "")"
        let waveform = isAudio ? store.waveforms[mediaKey] : nil
        let filmstrip = !isAudio ? store.filmstrips[mediaKey] : nil
        let keyframeLocals = allClipKeyframeFrames(clip)
        let clipAgents = store.participants.filter { $0.clipIds.contains(clipId) }

        ZStack(alignment: .topLeading) {
            // 1. Video Filmstrip Tiles (when loaded!) or Audio Tint Card
            if let frames = filmstrip, !frames.isEmpty {
                GeometryReader { g in
                    let tileW = max(56, g.size.height * (16.0 / 9.0))
                    let tileCount = max(1, Int(ceil(g.size.width / tileW)))
                    HStack(spacing: 0) {
                        ForEach(0..<tileCount, id: \.self) { i in
                            let imgIdx = (i * frames.count) / tileCount
                            Image(nsImage: frames[min(imgIdx, frames.count - 1)])
                                .resizable()
                                .aspectRatio(contentMode: .fill)
                                .frame(width: g.size.width / CGFloat(tileCount), height: g.size.height)
                                .clipped()
                        }
                    }
                    // Subtle top/bottom dark studio gradient scrim for crystal-clear clip titles
                    LinearGradient(
                        stops: [
                            .init(color: Color.black.opacity(0.72), location: 0.0),
                            .init(color: Color.black.opacity(0.18), location: 0.35),
                            .init(color: Color.black.opacity(0.18), location: 0.65),
                            .init(color: Color.black.opacity(0.76), location: 1.0),
                        ],
                        startPoint: .top,
                        endPoint: .bottom
                    )
                }
                .clipShape(RoundedRectangle(cornerRadius: 5))
                .overlay(
                    RoundedRectangle(cornerRadius: 5)
                        .stroke(
                            (isSelected || isPrimaryDrag || isLinkedDrag) ? StudioTheme.studioCyan : accent.opacity(0.75),
                            lineWidth: ((isSelected || isPrimaryDrag) ? 1.75 : 1) + (differentiateWithoutColor ? 0.75 : 0)
                        )
                )
            } else {
                RoundedRectangle(cornerRadius: 5)
                    .fill(accent.opacity(isSelected ? 0.28 : 0.17))
                    .overlay(
                        RoundedRectangle(cornerRadius: 5)
                            .stroke(
                                (isSelected || isPrimaryDrag || isLinkedDrag) ? StudioTheme.studioCyan : accent.opacity(0.6),
                                lineWidth: ((isSelected || isPrimaryDrag) ? 1.75 : 1) + (differentiateWithoutColor ? 0.75 : 0)
                            )
                    )
            }

            // 2. Top Clip Header Bar
            HStack(spacing: 4) {
                if clip.source.kind == "text" {
                    Image(systemName: "textformat")
                        .font(.system(size: 9, weight: .bold))
                        .foregroundStyle(StudioTheme.studioCyan)
                }
                Text((store.inspect?.offlineAssets?.contains(clip.source.assetId ?? "") == true ? "Offline · " : "") + clip.name)
                    .font(.system(size: 10.5, weight: .semibold))
                    .foregroundStyle(.white)
                    .shadow(color: .black.opacity(0.8), radius: 2)
                    .lineLimit(1)
                Spacer(minLength: 2)
                if let lg = clip.linkGroup {
                    let delta=store.timelineIndex.linkedOffset(lg,start:bounds.start)
                    Text(delta>0 ? "+\(delta)f" : "Linked")
                        .help("Start relative to the earliest linked clip · \(delta) frames")
                        .font(.system(size: 8.5, weight: .bold, design: .monospaced))
                        .foregroundStyle(StudioTheme.studioCyan)
                        .padding(.horizontal, 4)
                        .padding(.vertical, 1)
                        .background(StudioTheme.bgVoid.opacity(0.8), in: RoundedRectangle(cornerRadius: 3))
                }
                if !clip.effectOrder.isEmpty {
                    Text("FX×\(clip.effectOrder.count)")
                        .font(.system(size: 8.5, weight: .bold, design: .monospaced))
                        .foregroundStyle(StudioTheme.pendingAmber)
                        .padding(.horizontal, 4)
                        .padding(.vertical, 1)
                        .background(StudioTheme.bgVoid.opacity(0.85), in: RoundedRectangle(cornerRadius: 3))
                }
            }
            .padding(.horizontal, 7)
            .padding(.top, 4)

            // 3. Rendered Audio Waveform Peaks
            if let wf = waveform, !wf.peaks.isEmpty {
                Canvas { ctx, size in
                    let bars = min(wf.peaks.count, max(14, Int(size.width / 2.8)))
                    let step = max(1, wf.peaks.count / bars)
                    let bw = size.width / CGFloat(bars)
                    for i in 0..<bars {
                        let pk = CGFloat(wf.peaks[min(i * step, wf.peaks.count - 1)])
                        let h = max(2, pk * size.height)
                        let rect = CGRect(x: CGFloat(i) * bw, y: size.height - h, width: max(1, bw - 1), height: h)
                        ctx.fill(Path(rect), with: .color(accent.opacity(0.75)))
                    }
                }
                .padding(.top, 20)
                .padding(.bottom, 16)
                .padding(.horizontal, 5)
                .allowsHitTesting(false)
            }

            // 4. Keyframe Diamonds Lane along bottom edge (click diamond to jump playhead!)
            if !keyframeLocals.isEmpty {
                ForEach(keyframeLocals, id: \.self) { localF in
                    let kx = CGFloat(localF) * store.pixelsPerFrame
                    if kx >= 4 && kx <= widthPx - 4 {
                        Button {
                            store.selectedClipId = clipId
                            store.seek(to: bounds.start + localF)
                        } label: {
                            Image(systemName: "diamond.fill")
                                .font(.system(size: 8))
                                .foregroundStyle(StudioTheme.studioCyan)
                                .shadow(color: .black, radius: 2)
                        }
                        .buttonStyle(.plain)
                        .offset(x: kx - 4, y: laneHeight - 23)
                        .help("Keyframe at local f\(localF) — click to jump")
                        .accessibilityLabel("Keyframe at local frame \(localF) on clip \(clipId)")
                        .accessibilityHint("Jumps the playhead to this keyframe")
                    }
                }
            }

            // 5. Bottom Clip Metadata + Live Drag/Trim Delta HUD
            VStack {
                Spacer()
                HStack {
                    Text("\(clipId) • \(effEnd - effStart)f")
                        .font(.system(size: 9, weight: .medium, design: .monospaced))
                        .foregroundStyle((filmstrip?.isEmpty == false ? Color.white : StudioTheme.textPrimary).opacity(0.9))
                        .shadow(color: .black, radius: 2)
                    Spacer()
                    if isPrimaryDrag && (moveDelta != 0 || headDelta != 0 || tailDelta != 0) {
                        let d = moveDelta != 0 ? moveDelta : (headDelta != 0 ? headDelta : tailDelta)
                        let targetLabel = dp?.targetTrackId.map { " → \($0.uppercased())" } ?? ""
                        Text("\(d > 0 ? "+" : "")\(d)f\(targetLabel)")
                            .font(.system(size: 9.5, weight: .bold, design: .monospaced))
                            .foregroundStyle(StudioTheme.bgVoid)
                            .padding(.horizontal, 5)
                            .padding(.vertical, 1)
                            .background(StudioTheme.pendingAmber, in: RoundedRectangle(cornerRadius: 3))
                    }
                }
                .padding(.horizontal, 7)
                .padding(.bottom, clipAgents.isEmpty ? 3 : 7)
            }

            // 6. Direct-Manipulation Left & Right Trim Handles (kept usable on short clips;
            //    typed entry in the Inspector is the precise fallback for very short clips).
            if !track.locked {
                HStack {
                    // Left (Head) Trim Handle
                    Rectangle()
                        .fill(Color.white.opacity(isPrimaryDrag && headDelta != 0 ? 0.55 : 0.001))
                        .frame(width: widthPx < 56 ? 12 : 8)
                        .contentShape(Rectangle())
                        .cursorResize()
                        .accessibilityLabel("Trim head of clip \(clipId)")
                        .accessibilityHint("Drag to trim; hold Option to bypass snapping")
                        .help("Drag to trim head (Option bypasses snap)")
                        .gesture(
                            DragGesture(minimumDistance: 2)
                                .updating($editingClip) { _, active, _ in active = true }
                                .onChanged { val in
                                    guard !store.dragCancelled else { return }
                                    let rawDelta = Int64((val.translation.width / store.pixelsPerFrame).rounded())
                                    let snapped: (frame: Int64, snappedTo: Int64?) = snapModifierBypassed()
                                        ? (bounds.start + rawDelta, nil)
                                        : store.snapFrame(bounds.start + rawDelta, excludingClipId: clipId)
                                    let delta = snapped.frame - bounds.start
                                    store.dragPreview = TimelineDragPreview(
                                        activeClipId: clipId,
                                        linkGroup: clip.linkGroup,
                                        headTrimDeltaFrames: delta,
                                        snapGuideFrame: snapped.snappedTo
                                    )
                                }
                                .onEnded { _ in
                                    if store.dragCancelled { store.dragCancelled = false; store.dragPreview = nil; return }
                                    let d = store.dragPreview?.headTrimDeltaFrames ?? 0
                                    defer { store.dragPreview = nil }
                                    if d == 0 { return }
                                    if !store.otherSelectedClips.isEmpty && store.isClipSelected(clipId) {
                                        store.trimSelectedClips(primaryClipId: clipId, edge: "head", deltaFrames: d)
                                    } else {
                                        store.trimClip(clipId: clipId, edge: "head", deltaFrames: d)
                                    }
                                }
                        )

                    Spacer()

                    // Right (Tail) Trim Handle
                    Rectangle()
                        .fill(Color.white.opacity(isPrimaryDrag && tailDelta != 0 ? 0.55 : 0.001))
                        .frame(width: widthPx < 56 ? 12 : 8)
                        .contentShape(Rectangle())
                        .cursorResize()
                        .accessibilityLabel("Trim tail of clip \(clipId)")
                        .accessibilityHint("Drag to trim; hold Option to bypass snapping")
                        .help("Drag to trim tail (Option bypasses snap)")
                        .gesture(
                            DragGesture(minimumDistance: 2)
                                .updating($editingClip) { _, active, _ in active = true }
                                .onChanged { val in
                                    guard !store.dragCancelled else { return }
                                    let rawDelta = Int64((val.translation.width / store.pixelsPerFrame).rounded())
                                    let snapped: (frame: Int64, snappedTo: Int64?) = snapModifierBypassed()
                                        ? (bounds.end + rawDelta, nil)
                                        : store.snapFrame(bounds.end + rawDelta, excludingClipId: clipId)
                                    let delta = snapped.frame - bounds.end
                                    store.dragPreview = TimelineDragPreview(
                                        activeClipId: clipId,
                                        linkGroup: clip.linkGroup,
                                        tailTrimDeltaFrames: delta,
                                        snapGuideFrame: snapped.snappedTo
                                    )
                                }
                                .onEnded { _ in
                                    if store.dragCancelled { store.dragCancelled = false; store.dragPreview = nil; return }
                                    let d = store.dragPreview?.tailTrimDeltaFrames ?? 0
                                    defer { store.dragPreview = nil }
                                    if d == 0 { return }
                                    if !store.otherSelectedClips.isEmpty && store.isClipSelected(clipId) {
                                        store.trimSelectedClips(primaryClipId: clipId, edge: "tail", deltaFrames: d)
                                    } else {
                                        store.trimClip(clipId: clipId, edge: "tail", deltaFrames: d)
                                    }
                                }
                        )
                }
            }
        }
        .frame(width: widthPx, height: laneHeight - 10)
        .overlay(alignment: .bottom) {
            HStack(spacing: 1) {
                ForEach(clipAgents) { agent in
                    Rectangle().fill(agent.color.opacity(agent.paused ? 0.45 : 1))
                        .frame(height: 3)
                        // Separate the stripe from arbitrary thumbnail colors.
                        .padding(.vertical, 0.5)
                        .background(StudioTheme.bgHeader)
                        .accessibilityLabel(agent.label + " " + agent.task)
                }
            }.padding(.horizontal, 3).padding(.bottom, 2).allowsHitTesting(false)
        }
        .opacity((!clip.enabled || !track.enabled) ? 0.42 : 1.0)
        .offset(x: leftPx, y: 5)
        .onTapGesture(coordinateSpace: .named("ovpTimelineScroll")) { loc in
            store.selectClip(clipId, extending: NSEvent.modifierFlags.contains(.command))
            if store.activeTool == .razor {
                // loc is in the scroll view's viewport space: add the horizontal
                // scroll offset to reach timeline-content coordinates, then convert
                // to frames. The clip's own offset is not added: contentX is
                // already absolute, so the split needs no clip-origin math.
                let contentX = loc.x + scrollOffset
                let splitF = Int64((contentX / store.pixelsPerFrame).rounded())
                if splitF > bounds.start && splitF < bounds.end {
                    store.splitClip(clipId: clipId, atFrame: splitF)
                }
            }
        }
        .gesture(
            DragGesture(minimumDistance: 4)
                .updating($editingClip) { _, active, _ in active = true }
                .onChanged { val in
                                    guard !store.dragCancelled else { return }
                    if store.activeTool == .slip && !track.locked {
                        store.dragPreview = TimelineDragPreview(activeClipId: clipId, linkGroup: clip.linkGroup)
                        return
                    }
                    guard store.activeTool == .select && !track.locked else { return }
                    let rawStart = max(0, bounds.start + Int64((val.translation.width / store.pixelsPerFrame).rounded()))
                    let bypassSnap = snapModifierBypassed()
                    let snappedStart: (frame: Int64, snappedTo: Int64?) = bypassSnap ? (rawStart, nil) : store.snapFrame(rawStart, excludingClipId: clipId)
                    let snappedEnd: (frame: Int64, snappedTo: Int64?) = bypassSnap ? (rawStart + (bounds.end - bounds.start), nil) : store.snapFrame(rawStart + (bounds.end - bounds.start), excludingClipId: clipId)

                    let finalStart: Int64
                    let snapGuide: Int64?
                    if snappedStart.snappedTo != nil {
                        finalStart = snappedStart.frame
                        snapGuide = snappedStart.snappedTo
                    } else if let endHit = snappedEnd.snappedTo {
                        finalStart = max(0, endHit - (bounds.end - bounds.start))
                        snapGuide = endHit
                    } else {
                        finalStart = rawStart
                        snapGuide = nil
                    }

                    // Cross-track vertical target computation (only compatible video->video or audio->audio!)
                    let rowDelta = Int((val.translation.height / (laneHeight + 1)).rounded())
                    let candIdx = max(0, min(sequence.trackOrder.count - 1, trackIndex + rowDelta))
                    let candTid = sequence.trackOrder[candIdx]
                    let validTarget = (sequence.tracks[candTid]?.kind == track.kind && sequence.tracks[candTid]?.locked == false)
                        ? candTid
                        : clip.trackId

                    store.dragPreview = TimelineDragPreview(
                        activeClipId: clipId,
                        linkGroup: clip.linkGroup,
                        moveDeltaFrames: finalStart - bounds.start,
                        targetTrackId: validTarget != clip.trackId ? validTarget : nil,
                        snapGuideFrame: snapGuide
                    )
                }
                .onEnded { val in
                    if store.dragCancelled { store.dragCancelled = false; store.dragPreview = nil; return }
                    if store.activeTool == .slip && !track.locked {
                        let delta = slipDelta(val.translation.width, pixelsPerFrame: store.pixelsPerFrame)
                        if delta != 0 { store.editAction("slip", ["clipId": clipId, "delta": delta]) }
                        store.dragPreview = nil
                        return
                    }
                    guard store.activeTool == .select && !track.locked else { store.dragPreview = nil; return }
                    let delta = store.dragPreview?.moveDeltaFrames ?? 0
                    let targetTrack = store.dragPreview?.targetTrackId ?? clip.trackId
                    defer { store.dragPreview = nil }
                    let newStart = max(0, bounds.start + delta)
                    if newStart == bounds.start && targetTrack == clip.trackId { return }
                    if !store.otherSelectedClips.isEmpty && store.isClipSelected(clipId) {
                        store.moveSelectedClips(primaryClipId: clipId, targetTrackId: targetTrack, newStartFrame: newStart)
                    } else {
                        store.moveClip(clipId: clipId, targetTrackId: targetTrack, startFrame: newStart)
                    }
                }
        )
        .contextMenu {
            Button("Split at Playhead") { store.splitClip(clipId: clipId, atFrame: store.currentFrame) }
            Button("Trim Tail -12 Frames") { store.trimClip(clipId: clipId, edge: "tail", deltaFrames: -12) }
            Button("Extend Tail +12 Frames") { store.trimClip(clipId: clipId, edge: "tail", deltaFrames: 12) }
            Divider()
            if track.kind == "video" {
                Button("Transform Overlay on Monitor") {
                    store.selectedClipId = clipId
                    store.monitorOverlayMode = .transform
                }
                Button("Crop Overlay on Monitor") {
                    store.selectedClipId = clipId
                    store.monitorOverlayMode = .crop
                }
                Button("Add Linear Exposure Grade") {
                    store.selectedClipId = clipId
                    store.addEffect(clipId: clipId, effectType: "color.exposure")
                    store.activeRightTab = .inspector
                }
            }
            Divider()
            if store.isClipSelected(clipId) && !store.otherSelectedClips.isEmpty {
                Button("Remove Selected Clips", role: .destructive) { store.removeSelection() }
            } else {
                Button("Remove Clip", role: .destructive) { store.removeClip(clipId: clipId) }
            }
        }
        .onKeyPress(.escape) {
            if store.dragPreview != nil {
                store.dragCancelled = true
                store.dragPreview = nil
                return .handled
            }
            return .ignored
        }
        .onChange(of: editingClip) { _, active in
            guard !active else { return }
            if store.dragPreview?.activeClipId == clipId { store.dragPreview = nil }
            store.dragCancelled = false
        }
        .onDisappear {
            // A cancelled gesture or a view exit (scroll-out, model refresh)
            // must not leave a stale ghost: clear only this clip's own
            // preview. A successful drag releases its protection after the commit.
            if store.dragPreview?.activeClipId == clipId {
                store.dragPreview = nil
                store.dragCancelled = false
            }
        }
    }
}

private struct HatchedRemovalOverlay: View {
    var body: some View {
        Canvas { ctx, size in
            ctx.fill(Path(CGRect(origin: .zero, size: size)), with: .color(StudioTheme.pendingAmber.opacity(0.18)))
            let spacing: CGFloat = 8
            var x: CGFloat = -size.height
            while x < size.width + size.height {
                var p = Path()
                p.move(to: CGPoint(x: x, y: size.height))
                p.addLine(to: CGPoint(x: x + size.height, y: 0))
                ctx.stroke(p, with: .color(StudioTheme.pendingAmber.opacity(0.55)), lineWidth: 2)
                x += spacing
            }
            ctx.stroke(
                Path(CGRect(origin: .zero, size: size).insetBy(dx: 0.5, dy: 0.5)),
                with: .color(StudioTheme.pendingAmber),
                style: StrokeStyle(lineWidth: 1, dash: [4, 3])
            )
        }
    }
}

private extension View {
    func cursorResize() -> some View {
        self.onHover { inside in
            if inside { NSCursor.resizeLeftRight.push() } else { NSCursor.pop() }
        }
    }
}
