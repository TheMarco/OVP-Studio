import SwiftUI

struct ProgramMonitorView: View {
    @Bindable var store: StudioStore

    var body: some View {
        VStack(spacing: 0) {
            // Monitor Header Strip
            HStack(spacing: 8) {
                if let cmp = store.compareProposalId {
                    HStack(spacing: 5) {
                        Image(systemName: "rectangle.split.2x1.fill")
                            .font(.system(size: 10.5))
                            .foregroundStyle(StudioTheme.pendingAmber)
                        Text("COMPARE: COMMITTED VS \(cmp.uppercased())")
                            .font(.system(size: 10, weight: .bold))
                            .tracking(0.6)
                            .foregroundStyle(StudioTheme.pendingAmber)
                            .lineLimit(1)
                    }
                    Button("Exit Compare") {
                        store.compareProposalId = nil
                        store.presentCurrentFrame()
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.mini)
                } else {
                    HStack(spacing: 5) {
                        Circle()
                            .fill(store.playing ? StudioTheme.meterGreen : StudioTheme.studioCyan)
                            .frame(width: 6, height: 6)
                        Text("PROGRAM MONITOR")
                            .font(.system(size: 10, weight: .bold))
                            .tracking(0.8)
                            .foregroundStyle(StudioTheme.textSecondary)
                    }
                }

                if let seq = store.sequence {
                    Text("\(seq.width)×\(seq.height) • \(seq.fps.fpsString) fps")
                        .font(.system(size: 10, weight: .medium, design: .monospaced))
                        .foregroundStyle(StudioTheme.textMuted)
                        .padding(.horizontal, 7)
                        .padding(.vertical, 2)
                        .background(StudioTheme.bgVoid, in: RoundedRectangle(cornerRadius: 4))
                }

                // Track #3: Original Master vs ProRes 422 Proxy Playback Toggle
                HStack(spacing: 1) {
                    Button("Orig") { store.setProxyMode(false) }
                        .font(.system(size: 9.5, weight: .semibold))
                        .padding(.horizontal, 6)
                        .frame(height: 20)
                        .foregroundStyle(!store.useProxies ? StudioTheme.bgVoid : StudioTheme.textSecondary)
                        .background(!store.useProxies ? StudioTheme.studioCyan : Color.clear, in: RoundedRectangle(cornerRadius: 3))
                        .buttonStyle(.plain)
                    Button("Proxy") { store.setProxyMode(true) }
                        .font(.system(size: 9.5, weight: .semibold))
                        .padding(.horizontal, 6)
                        .frame(height: 20)
                        .foregroundStyle(store.useProxies ? StudioTheme.bgVoid : StudioTheme.textSecondary)
                        .background(store.useProxies ? StudioTheme.pendingAmber : Color.clear, in: RoundedRectangle(cornerRadius: 3))
                        .buttonStyle(.plain)
                }
                .padding(2)
                .background(StudioTheme.bgVoid, in: RoundedRectangle(cornerRadius: 5))
                .overlay(RoundedRectangle(cornerRadius: 5).stroke(StudioTheme.borderSubtle, lineWidth: 1))
                .help("Toggle VideoToolbox ProRes 422 Proxy playback (checked master exports always use original verified media)")
                .accessibilityElement(children: .contain)
                .accessibilityLabel("Playback media")
                .accessibilityValue(store.useProxies ? "Proxy" : "Original").helpSpotlight("proxy-mode")

                Spacer()

                // Interactive On-Monitor Transform / Crop Handle Mode Switcher
                HStack(spacing: 2) {
                    ForEach(MonitorOverlayMode.allCases) { mode in
                        let active = store.monitorOverlayMode == mode
                        Button {
                            store.monitorOverlayMode = mode
                        } label: {
                            HStack(spacing: 3) {
                                Image(systemName: mode.icon)
                                    .font(.system(size: 9.5, weight: .semibold))
                                Text(mode.rawValue)
                                    .font(.system(size: 9.5, weight: .semibold))
                            }
                            .padding(.horizontal, 6)
                            .frame(height: 20)
                            .foregroundStyle(active ? StudioTheme.bgVoid : StudioTheme.textSecondary)
                            .background(active ? StudioTheme.studioCyan : Color.clear, in: RoundedRectangle(cornerRadius: 3))
                        }
                        .buttonStyle(.plain)
                    }
                }
                .padding(2)
                .background(StudioTheme.bgVoid, in: RoundedRectangle(cornerRadius: 5))
                .overlay(RoundedRectangle(cornerRadius: 5).stroke(StudioTheme.borderSubtle, lineWidth: 1))

                .helpSpotlight("monitor-mode")

                if let tel = store.gpuTelemetry {
                    HStack(spacing: 5) {
                        Image(systemName: "cpu")
                            .font(.system(size: 9.5))
                            .foregroundStyle(StudioTheme.studioCyan)
                        Text("\(tel.gpuDevice) • \(String(format: "%.1f", tel.gpuMs)) ms")
                            .font(.system(size: 10, weight: .medium, design: .monospaced))
                            .foregroundStyle(StudioTheme.textSecondary)
                    }
                    .padding(.horizontal, 7)
                    .padding(.vertical, 2)
                    .background(StudioTheme.bgVoid, in: RoundedRectangle(cornerRadius: 4))
                }

                Menu {
                    Toggle("Action / Title Safe Guides (10%)", isOn: $store.showSafeGuides)
                    Toggle("Timecode Burn-In HUD", isOn: $store.showTimecodeHud)
                    Toggle("Timeline Draft Overlays", isOn: $store.showDraftOverlay)
                    Divider()
                    Button("Re-render Current Frame") { store.presentCurrentFrame() }
                } label: {
                    Image(systemName: "eye")
                        .font(.system(size: 11))
                        .foregroundStyle(StudioTheme.textSecondary)
                        .frame(width: 24, height: 22)
                        .background(StudioTheme.bgElevated, in: RoundedRectangle(cornerRadius: 4))
                }
                .menuStyle(.borderlessButton)
                .fixedSize()
                .help("Monitor Display Overlays")
                .accessibilityLabel("Monitor display overlays")
            }
            .padding(.horizontal, 12)
            .frame(height: 30)
            .background(StudioTheme.bgPanel)
            .overlay(alignment: .bottom) { Rectangle().fill(StudioTheme.border).frame(height: 1) }

            // Native Metal Video Stage
            GeometryReader { geo in
                ZStack {
                    StudioTheme.bgVoid

                    let aspect: CGFloat = {
                        guard let seq = store.sequence, seq.height > 0 else { return 16.0 / 9.0 }
                        return CGFloat(seq.width) / CGFloat(seq.height)
                    }()
                    let availW = max(160, geo.size.width - 28)
                    let availH = max(90, geo.size.height - 20)
                    let fitW = min(availW, availH * aspect)
                    let fitH = fitW / aspect

                    ZStack {
                        MetalVideoView(store: store)
                            .clipShape(RoundedRectangle(cornerRadius: 4))

                        // Title / Action Safe Guides
                        if store.showSafeGuides {
                            Rectangle()
                                .strokeBorder(Color.white.opacity(0.20), style: StrokeStyle(lineWidth: 1, dash: [5, 5]))
                                .padding(EdgeInsets(top: fitH * 0.1, leading: fitW * 0.1, bottom: fitH * 0.1, trailing: fitW * 0.1))
                                .allowsHitTesting(false)
                        }

                        // On-Monitor Interactive Transform Handles
                        if store.monitorOverlayMode == .transform,
                           store.compareProposalId == nil,
                           let target = store.activeVideoClipAtPlayhead {
                            TransformOverlayView(
                                store: store,
                                clipId: target.id,
                                clip: target.clip,
                                frameSize: CGSize(width: fitW, height: fitH)
                            )
                        }

                        // On-Monitor Interactive Crop Handles
                        if store.monitorOverlayMode == .crop,
                           store.compareProposalId == nil,
                           let target = store.activeVideoClipAtPlayhead {
                            CropOverlayView(
                                store: store,
                                clipId: target.id,
                                clip: target.clip,
                                frameSize: CGSize(width: fitW, height: fitH)
                            )
                        }

                        // Interactive Before / After Split Wipe Handle directly over live Metal!
                        if let cmp = store.compareProposalId {
                            let splitX = fitW * CGFloat(store.compareWipeFraction)

                            VStack {
                                HStack {
                                    Text("BEFORE (r\(store.project?.revision ?? 0))")
                                        .font(.system(size: 9.5, weight: .bold, design: .monospaced))
                                        .foregroundStyle(StudioTheme.studioCyan)
                                        .padding(.horizontal, 6)
                                        .padding(.vertical, 3)
                                        .background(Color.black.opacity(0.75), in: RoundedRectangle(cornerRadius: 4))
                                    Spacer()
                                    Text("AFTER (\(cmp))")
                                        .font(.system(size: 9.5, weight: .bold, design: .monospaced))
                                        .foregroundStyle(StudioTheme.pendingAmber)
                                        .padding(.horizontal, 6)
                                        .padding(.vertical, 3)
                                        .background(Color.black.opacity(0.75), in: RoundedRectangle(cornerRadius: 4))
                                }
                                .padding(8)
                                Spacer()
                            }
                            .allowsHitTesting(false)

                            ZStack {
                                Rectangle()
                                    .fill(StudioTheme.pendingAmber)
                                    .frame(width: 2, height: fitH)
                                    .shadow(color: .black.opacity(0.8), radius: 3)
                                Circle()
                                    .fill(StudioTheme.pendingAmber)
                                    .frame(width: 22, height: 22)
                                    .overlay {
                                        Image(systemName: "arrow.left.and.right")
                                            .font(.system(size: 9.5, weight: .bold))
                                            .foregroundStyle(StudioTheme.bgVoid)
                                    }
                                    .shadow(color: .black.opacity(0.6), radius: 3)
                            }
                            .position(x: splitX, y: fitH * 0.5)
                            .accessibilityElement()
                            .accessibilityLabel("Before after split position")
                            .accessibilityValue(String(format: "%.0f percent", store.compareWipeFraction * 100))
                            .accessibilityHint("Swipe up or down to move the split")
                            .accessibilityAdjustableAction { direction in
                                let step: Float = 0.05
                                switch direction {
                                case .increment: store.compareWipeFraction = min(1, store.compareWipeFraction + step)
                                case .decrement: store.compareWipeFraction = max(0, store.compareWipeFraction - step)
                                @unknown default: break
                                }
                                store.presentCurrentFrame()
                            }
                            .gesture(
                                DragGesture(minimumDistance: 0)
                                    .onChanged { val in
                                        let next = Float(max(0.0, min(1.0, val.location.x / fitW)))
                                        store.compareWipeFraction = next
                                        store.presentCurrentFrame()
                                    }
                            )
                        }

                        // Timecode Burn-In HUD
                        if store.showTimecodeHud, let seq = store.sequence {
                            VStack {
                                Spacer()
                                HStack {
                                    Spacer()
                                    Text("\(formatSmpte(store.currentFrame, fps: seq.fps))  •  f\(store.currentFrame)")
                                        .font(.system(size: 10.5, weight: .semibold, design: .monospaced))
                                        .foregroundStyle(StudioTheme.textPrimary)
                                        .padding(.horizontal, 7)
                                        .padding(.vertical, 3)
                                        .background(Color.black.opacity(0.76), in: RoundedRectangle(cornerRadius: 4))
                                        .padding(8)
                                }
                            }
                            .allowsHitTesting(false)
                        }
                    }
                    .frame(width: fitW, height: fitH)
                    .overlay(
                        RoundedRectangle(cornerRadius: 4)
                            .stroke(store.compareProposalId != nil ? StudioTheme.pendingAmber.opacity(0.8) : StudioTheme.border, lineWidth: 1)
                    )
                    .shadow(color: .black.opacity(0.55), radius: 14, y: 4)
                }
            }
        }
        .background(StudioTheme.bgVoid)
    }
}

// ============================================================================
// On-Monitor Interactive Transform Handles (Translate, Scale, Rotate @ 60fps)
// ============================================================================

private struct TransformOverlayView: View {
    @Bindable var store: StudioStore
    let clipId: String
    let clip: ClipModel
    let frameSize: CGSize

    @State private var dragValues: ClipTransformValues? = nil

    private var baseValues: ClipTransformValues {
        let localF = max(0, min(clip.length - 1, store.currentFrame - clip.start))
        return clipTransformValues(clip, at: localF)
    }

    private var current: ClipTransformValues { dragValues ?? baseValues }

    var body: some View {
        let cx = frameSize.width * (0.5 + CGFloat(current.x))
        let cy = frameSize.height * (0.5 + CGFloat(current.y))
        let boxW = max(24, frameSize.width * CGFloat(current.scale))
        let boxH = max(16, frameSize.height * CGFloat(current.scale))

        ZStack {
            // Transformed Interactive Bounding Box + Corner Scale & Top Rotate Lollipop
            ZStack {
                Rectangle()
                    .fill(Color.white.opacity(0.001))
                    .overlay(Rectangle().stroke(StudioTheme.studioCyan, lineWidth: 1.25))
                    .gesture(
                        DragGesture(minimumDistance: 1)
                            .onChanged { val in
                                var next = baseValues
                                next.x = max(-2.0, min(2.0, baseValues.x + Double(val.translation.width / frameSize.width)))
                                next.y = max(-2.0, min(2.0, baseValues.y + Double(val.translation.height / frameSize.height)))
                                dragValues = next
                                pushLivePreview(next)
                            }
                            .onEnded { _ in commitDrag() }
                    )

                // Center anchor crosshair
                Circle()
                    .stroke(StudioTheme.studioCyan, lineWidth: 1.5)
                    .frame(width: 10, height: 10)
                    .allowsHitTesting(false)

                // 4 Corner Scale Handles
                ForEach(0..<4, id: \.self) { corner in
                    let sx: CGFloat = (corner == 0 || corner == 2) ? -0.5 : 0.5
                    let sy: CGFloat = (corner == 0 || corner == 1) ? -0.5 : 0.5
                    RoundedRectangle(cornerRadius: 2)
                        .fill(StudioTheme.studioCyan)
                        .overlay(RoundedRectangle(cornerRadius: 2).stroke(StudioTheme.bgVoid, lineWidth: 1))
                        .frame(width: 10, height: 10)
                        .offset(x: sx * boxW, y: sy * boxH)
                        .gesture(
                            DragGesture(minimumDistance: 1)
                                .onChanged { val in
                                    let dirX: CGFloat = sx > 0 ? 1 : -1
                                    let dirY: CGFloat = sy > 0 ? 1 : -1
                                    let delta = (val.translation.width * dirX / frameSize.width + val.translation.height * dirY / frameSize.height)
                                    var next = baseValues
                                    next.scale = max(0.05, min(6.0, baseValues.scale + Double(delta)))
                                    dragValues = next
                                    pushLivePreview(next)
                                }
                                .onEnded { _ in commitDrag() }
                        )
                }

                // Top Rotation Lollipop Handle
                VStack(spacing: 0) {
                    Circle()
                        .fill(StudioTheme.pendingAmber)
                        .overlay(Circle().stroke(StudioTheme.bgVoid, lineWidth: 1))
                        .frame(width: 11, height: 11)
                        .gesture(
                            DragGesture(minimumDistance: 1)
                                .onChanged { val in
                                    var next = baseValues
                                    next.rotation = baseValues.rotation + Double(val.translation.width * 0.45)
                                    dragValues = next
                                    pushLivePreview(next)
                                }
                                .onEnded { _ in commitDrag() }
                        )
                    Rectangle()
                        .fill(StudioTheme.pendingAmber)
                        .frame(width: 1.5, height: 18)
                }
                .offset(y: -(boxH * 0.5 + 14))
            }
            .frame(width: boxW, height: boxH)
            .rotationEffect(.degrees(current.rotation))
            .position(x: cx, y: cy)

            // Top-Left Live Transform Telemetry HUD + Reset
            VStack {
                HStack(spacing: 6) {
                    Text(String(format: "TRANSFORM %@  x:%+.2f  y:%+.2f  %.0f%%  %.1f°", clipId, current.x, current.y, current.scale * 100, current.rotation))
                        .font(.system(size: 9.5, weight: .semibold, design: .monospaced))
                        .foregroundStyle(StudioTheme.studioCyan)
                        .padding(.horizontal, 7)
                        .padding(.vertical, 3)
                        .background(Color.black.opacity(0.78), in: RoundedRectangle(cornerRadius: 4))
                    Button("Reset") {
                        dragValues = nil
                        store.commitEffectParamsBatch(clipId: clipId, effectType: "core.transform", params: ["x": 0, "y": 0, "scale": 1, "rotation": 0])
                    }
                    .accessibilityLabel("Reset transform")
                    .buttonStyle(.bordered)
                    .controlSize(.mini)
                    Spacer()
                }
                .padding(8)
                Spacer()
            }
        }
        .frame(width: frameSize.width, height: frameSize.height)
    }

    private func pushLivePreview(_ v: ClipTransformValues) {
        store.previewLiveEffect(
            clipId: clipId,
            effectType: "core.transform",
            effectId: v.effectId,
            params: ["x": v.x, "y": v.y, "scale": v.scale, "rotation": v.rotation]
        )
    }

    private func commitDrag() {
        guard let v = dragValues else { return }
        dragValues = nil
        store.commitEffectParamsBatch(
            clipId: clipId,
            effectType: "core.transform",
            params: ["x": v.x, "y": v.y, "scale": v.scale, "rotation": v.rotation]
        )
    }
}

// ============================================================================
// On-Monitor Interactive Crop Handles (Left, Right, Top, Bottom @ 60fps)
// ============================================================================

private struct CropOverlayView: View {
    @Bindable var store: StudioStore
    let clipId: String
    let clip: ClipModel
    let frameSize: CGSize

    @State private var dragValues: ClipCropValues? = nil

    private var baseValues: ClipCropValues {
        let localF = max(0, min(clip.length - 1, store.currentFrame - clip.start))
        return clipCropValues(clip, at: localF)
    }

    private var current: ClipCropValues { dragValues ?? baseValues }

    var body: some View {
        let lPx = frameSize.width * CGFloat(current.left)
        let rPx = frameSize.width * CGFloat(1.0 - current.right)
        let tPx = frameSize.height * CGFloat(current.top)
        let bPx = frameSize.height * CGFloat(1.0 - current.bottom)
        let cropW = max(12, rPx - lPx)
        let cropH = max(12, bPx - tPx)

        ZStack(alignment: .topLeading) {
            // Crop Frame Outline
            Rectangle()
                .stroke(StudioTheme.pendingAmber, lineWidth: 1.5)
                .frame(width: cropW, height: cropH)
                .offset(x: lPx, y: tPx)
                .allowsHitTesting(false)

            // Left Edge Bar
            cropHandle(vertical: true)
                .position(x: lPx, y: tPx + cropH * 0.5)
                .gesture(
                    DragGesture(minimumDistance: 1)
                        .onChanged { val in
                            var next = baseValues
                            next.left = max(0, min(0.95 - next.right, baseValues.left + Double(val.translation.width / frameSize.width)))
                            dragValues = next
                            pushLive(next)
                        }
                        .onEnded { _ in commitDrag() }
                )

            // Right Edge Bar
            cropHandle(vertical: true)
                .position(x: rPx, y: tPx + cropH * 0.5)
                .gesture(
                    DragGesture(minimumDistance: 1)
                        .onChanged { val in
                            var next = baseValues
                            next.right = max(0, min(0.95 - next.left, baseValues.right - Double(val.translation.width / frameSize.width)))
                            dragValues = next
                            pushLive(next)
                        }
                        .onEnded { _ in commitDrag() }
                )

            // Top Edge Bar
            cropHandle(vertical: false)
                .position(x: lPx + cropW * 0.5, y: tPx)
                .gesture(
                    DragGesture(minimumDistance: 1)
                        .onChanged { val in
                            var next = baseValues
                            next.top = max(0, min(0.95 - next.bottom, baseValues.top + Double(val.translation.height / frameSize.height)))
                            dragValues = next
                            pushLive(next)
                        }
                        .onEnded { _ in commitDrag() }
                )

            // Bottom Edge Bar
            cropHandle(vertical: false)
                .position(x: lPx + cropW * 0.5, y: bPx)
                .gesture(
                    DragGesture(minimumDistance: 1)
                        .onChanged { val in
                            var next = baseValues
                            next.bottom = max(0, min(0.95 - next.top, baseValues.bottom - Double(val.translation.height / frameSize.height)))
                            dragValues = next
                            pushLive(next)
                        }
                        .onEnded { _ in commitDrag() }
                )

            // Top-Left Live Crop Telemetry HUD + Reset
            HStack(spacing: 6) {
                Text(String(format: "CROP %@  L:%.0f%%  R:%.0f%%  T:%.0f%%  B:%.0f%%", clipId, current.left * 100, current.right * 100, current.top * 100, current.bottom * 100))
                    .font(.system(size: 9.5, weight: .semibold, design: .monospaced))
                    .foregroundStyle(StudioTheme.pendingAmber)
                    .padding(.horizontal, 7)
                    .padding(.vertical, 3)
                    .background(Color.black.opacity(0.78), in: RoundedRectangle(cornerRadius: 4))
                Button("Reset") {
                    dragValues = nil
                    store.commitEffectParamsBatch(clipId: clipId, effectType: "core.crop", params: ["left": 0, "right": 0, "top": 0, "bottom": 0])
                }
                .accessibilityLabel("Reset crop")
                .buttonStyle(.bordered)
                .controlSize(.mini)
            }
            .padding(8)
        }
        .frame(width: frameSize.width, height: frameSize.height)
    }

    private func cropHandle(vertical: Bool) -> some View {
        RoundedRectangle(cornerRadius: 3)
            .fill(StudioTheme.pendingAmber)
            .overlay(RoundedRectangle(cornerRadius: 3).stroke(StudioTheme.bgVoid, lineWidth: 1))
            .frame(width: vertical ? 7 : 32, height: vertical ? 32 : 7)
    }

    private func pushLive(_ v: ClipCropValues) {
        store.previewLiveEffect(
            clipId: clipId,
            effectType: "core.crop",
            effectId: v.effectId,
            params: ["left": v.left, "right": v.right, "top": v.top, "bottom": v.bottom]
        )
    }

    private func commitDrag() {
        guard let v = dragValues else { return }
        dragValues = nil
        store.commitEffectParamsBatch(
            clipId: clipId,
            effectType: "core.crop",
            params: ["left": v.left, "right": v.right, "top": v.top, "bottom": v.bottom]
        )
    }
}
