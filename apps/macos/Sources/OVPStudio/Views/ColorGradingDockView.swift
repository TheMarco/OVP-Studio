import SwiftUI
import AppKit

/// Pro DaVinci/Studio Color Grading Dock:
/// - Left: 3 Interactive Circular Lift / Gamma / Gain Color Wheels (60 fps live Metal preview!)
/// - Middle: White Balance Temp/Tint, Saturation, Contrast, and `.cube` 3D LUT loader
/// - Right: Live Apple Metal GPU Video Scopes (Luma Waveform, RGB Parade, Vectorscope)
struct ColorGradingDockView: View {
    @Bindable var store: StudioStore

    @State private var draftGrade: ClipGradeValues? = nil

    private var activeTarget: (id: String, clip: ClipModel)? {
        store.activeVideoClipAtPlayhead
    }

    private func baseGrade(for clip: ClipModel) -> ClipGradeValues {
        let localF = max(0, min(clip.length - 1, store.currentFrame - clip.start))
        return clipGradeValues(clip, at: localF)
    }

    var body: some View {
        HStack(spacing: 0) {
            if let target = activeTarget {
                let g = draftGrade ?? baseGrade(for: target.clip)
                let localF = max(0, min(target.clip.length - 1, store.currentFrame - target.clip.start))
                let lutInfo = clipLutInfo(target.clip, at: localF)

                // 1. 3-Way Lift / Gamma / Gain Wheels
                VStack(alignment: .leading, spacing: 6) {
                    HStack {
                        Label("3-WAY LINEAR GRADE (\(target.id))", systemImage: "circle.lefthalf.filled")
                            .font(.system(size: 10, weight: .bold))
                            .foregroundStyle(StudioTheme.studioCyan)
                            .tracking(0.6)
                        Spacer()
                        Button("Reset Grade") {
                            draftGrade = nil
                            let reset = ClipGradeValues()
                            store.commitEffectParamsBatch(
                                clipId: target.id,
                                effectType: "color.grade",
                                params: reset.asParamsDict()
                            )
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.mini)
                    }

                    HStack(spacing: 14) {
                        ColorWheelControl(
                            title: "LIFT (SHADOWS)",
                            r: g.liftR, g: g.liftG, b: g.liftB,
                            neutral: 0.0, range: 0.55,
                            onChange: { nr, ng, nb in
                                var next = draftGrade ?? baseGrade(for: target.clip)
                                next.liftR = max(-1.0, min(1.0, nr))
                                next.liftG = max(-1.0, min(1.0, ng))
                                next.liftB = max(-1.0, min(1.0, nb))
                                draftGrade = next
                                pushLive(clipId: target.id, grade: next)
                            },
                            onCommit: { commitGrade(clipId: target.id) }
                        )

                        ColorWheelControl(
                            title: "GAMMA (MIDS)",
                            r: g.gammaR, g: g.gammaG, b: g.gammaB,
                            neutral: 1.0, range: 0.75,
                            onChange: { nr, ng, nb in
                                var next = draftGrade ?? baseGrade(for: target.clip)
                                next.gammaR = max(0.2, min(3.0, nr))
                                next.gammaG = max(0.2, min(3.0, ng))
                                next.gammaB = max(0.2, min(3.0, nb))
                                draftGrade = next
                                pushLive(clipId: target.id, grade: next)
                            },
                            onCommit: { commitGrade(clipId: target.id) }
                        )

                        ColorWheelControl(
                            title: "GAIN (HIGHS)",
                            r: g.gainR, g: g.gainG, b: g.gainB,
                            neutral: 1.0, range: 0.90,
                            onChange: { nr, ng, nb in
                                var next = draftGrade ?? baseGrade(for: target.clip)
                                next.gainR = max(0.1, min(3.5, nr))
                                next.gainG = max(0.1, min(3.5, ng))
                                next.gainB = max(0.1, min(3.5, nb))
                                draftGrade = next
                                pushLive(clipId: target.id, grade: next)
                            },
                            onCommit: { commitGrade(clipId: target.id) }
                        )
                    }
                    .frame(maxWidth: .infinity)
                }
                .helpSpotlight("grade-wheels")
                .padding(10)
                .frame(minWidth: 420, maxWidth: 500)

                Divider().overlay(StudioTheme.border)

                // 2. Primaries Sliders + .cube 3D LUT Loader
                VStack(alignment: .leading, spacing: 7) {
                    Text("WHITE BALANCE")
                        .font(.system(size: 10, weight: .bold))
                        .foregroundStyle(StudioTheme.textMuted)
                        .tracking(0.6)

                    gradeSlider(label: "Temp", value: g.temp, range: -1.0...1.0, tint: StudioTheme.pendingAmber) { v in
                        var next = draftGrade ?? baseGrade(for: target.clip)
                        next.temp = v; draftGrade = next; pushLive(clipId: target.id, grade: next)
                    } onCommit: { commitGrade(clipId: target.id) }
                    .help("Move left for cooler whites or right for warmer whites.")
                    .helpSpotlight("grade-temp")

                    gradeSlider(label: "Tint", value: g.tint, range: -1.0...1.0, tint: Color.purple) { v in
                        var next = draftGrade ?? baseGrade(for: target.clip)
                        next.tint = v; draftGrade = next; pushLive(clipId: target.id, grade: next)
                    } onCommit: { commitGrade(clipId: target.id) }
                    .help("Move left to reduce pink or right to reduce green.")
                    .helpSpotlight("grade-tint")

                    Text("COLOR & CONTRAST")
                        .font(.system(size: 10, weight: .bold))
                        .foregroundStyle(StudioTheme.textMuted)
                        .tracking(0.6)
                        .padding(.top, 3)

                    gradeSlider(label: "Saturation", value: g.saturation, range: 0.0...2.5, tint: StudioTheme.studioCyan) { v in
                        var next = draftGrade ?? baseGrade(for: target.clip)
                        next.saturation = v; draftGrade = next; pushLive(clipId: target.id, grade: next)
                    } onCommit: { commitGrade(clipId: target.id) }
                    .help("Move left to soften colors or right to strengthen them. The default is 1.00.")
                    .helpSpotlight("grade-saturation")

                    gradeSlider(label: "Contrast", value: g.contrast, range: 0.2...2.5, tint: StudioTheme.studioBlue) { v in
                        var next = draftGrade ?? baseGrade(for: target.clip)
                        next.contrast = v; draftGrade = next; pushLive(clipId: target.id, grade: next)
                    } onCommit: { commitGrade(clipId: target.id) }
                    .help("Move left for a softer picture or right for more separation between light and dark.")
                    .helpSpotlight("grade-contrast")

                    Divider().overlay(StudioTheme.borderSubtle)

                    HStack(spacing: 6) {
                        Button {
                            store.applyCubeLutPanel(clipId: target.id)
                        } label: {
                            Label(lutInfo.path.isEmpty ? "Load .cube LUT…" : URL(fileURLWithPath: lutInfo.path).lastPathComponent, systemImage: "cube.transparent")
                                .font(.system(size: 10, weight: .semibold))
                                .lineLimit(1)
                        }
                        .buttonStyle(.bordered)
                        .tint(lutInfo.path.isEmpty ? nil : StudioTheme.studioCyan)
                        .controlSize(.small)
                        .helpSpotlight("grade-lut")

                        if let fxId = lutInfo.effectId {
                            Button {
                                store.removeEffect(clipId: target.id, effectId: fxId)
                            } label: {
                                Image(systemName: "xmark.circle.fill")
                                    .foregroundStyle(StudioTheme.dangerRed)
                            }
                            .buttonStyle(.plain)
                            .help("Remove 3D LUT")
                            .accessibilityLabel("Remove 3D LUT")
                        }
                    }

                    if let fxId = lutInfo.effectId, !lutInfo.path.isEmpty {
                        HStack(spacing: 6) {
                            Text("LUT Mix")
                                .font(.system(size: 9.5))
                                .foregroundStyle(StudioTheme.textSecondary)
                                .frame(width: 48, alignment: .leading)
                            Slider(
                                value: Binding(
                                    get: { lutInfo.intensity },
                                    set: { val in
                                        store.setParamValueSmart(clipId: target.id, effectId: fxId, param: "intensity", value: val)
                                    }
                                ),
                                in: 0.0...1.0
                            )
                            .controlSize(.small)
                            .tint(StudioTheme.studioCyan)
                            Text(String(format: "%.0f%%", lutInfo.intensity * 100))
                                .font(.system(size: 9.5, design: .monospaced))
                                .foregroundStyle(StudioTheme.timecodeGreen)
                                .frame(width: 34, alignment: .trailing)
                        }
                    }
                }
                .padding(10)
                .frame(minWidth: 240, maxWidth: 290)

                Divider().overlay(StudioTheme.border)
            } else {
                VStack(spacing: 6) {
                    Image(systemName: "circle.lefthalf.filled")
                        .font(.system(size: 22))
                        .foregroundStyle(StudioTheme.textMuted)
                    Text("Click a video clip, then click the time ruler above it to see the picture.")
                        .font(.system(size: 11))
                        .foregroundStyle(StudioTheme.textSecondary)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                Divider().overlay(StudioTheme.border)
            }

            // 3. Live Metal GPU Video Scopes (Waveform / RGB Parade / Vectorscope)
            VStack(spacing: 6) {
                HStack(spacing: 6) {
                    Text("GPU VIDEO SCOPES")
                        .lineLimit(1)
                        .font(.system(size: 10, weight: .bold))
                        .foregroundStyle(StudioTheme.studioCyan)
                        .tracking(0.6)
                    Spacer()
                    Picker("Scope", selection: $store.activeScopeMode) {
                        ForEach(ScopeMode.allCases) { m in
                            Text(m.rawValue).tag(m)
                        }
                    }
                    .labelsHidden()
                    .pickerStyle(.segmented)
                    .controlSize(.mini)
                    .frame(width: 204)
                    .helpSpotlight("grade-scopes")

                    Button {
                        store.workspaceMode = .edit
                    } label: {
                        Label("Close", systemImage: "xmark")
                    }
                    .controlSize(.small).fixedSize()
                    .help("Close Color and return to Edit. Your adjustments are kept.")
                    .accessibilityLabel("Close Color and return to Edit")
                }

                MetalScopeCanvasView(scopes: store.videoScopes, mode: store.activeScopeMode)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .background(Color.black, in: RoundedRectangle(cornerRadius: 5))
                    .overlay(RoundedRectangle(cornerRadius: 5).stroke(StudioTheme.border, lineWidth: 1))
            }
            .padding(10)
            .frame(minWidth: 280, maxWidth: .infinity)
        }
        .frame(height: 226)
        .background(StudioTheme.bgPanel)
        .overlay(alignment: .top) { Rectangle().fill(StudioTheme.border).frame(height: 1) }
        .overlay(alignment: .bottom) { Rectangle().fill(StudioTheme.border).frame(height: 1) }
        .onAppear { store.refreshScopes() }
    }

    private func gradeSlider(
        label: String,
        value: Double,
        range: ClosedRange<Double>,
        tint: Color,
        onChange: @escaping (Double) -> Void,
        onCommit: @escaping () -> Void
    ) -> some View {
        HStack(spacing: 6) {
            Text(label)
                .font(.system(size: 10, weight: .medium))
                .foregroundStyle(StudioTheme.textSecondary)
                .frame(width: 56, alignment: .leading)
            Slider(
                value: Binding(get: { value }, set: onChange),
                in: range,
                onEditingChanged: { editing in
                    if !editing { onCommit() }
                }
            )
            .controlSize(.small)
            .accessibilityLabel(label)
            .tint(tint)
            Text(String(format: "%+.2f", value))
                .font(.system(size: 9.5, weight: .semibold, design: .monospaced))
                .foregroundStyle(StudioTheme.timecodeGreen)
                .frame(width: 38, alignment: .trailing)
        }
    }

    private func pushLive(clipId: String, grade: ClipGradeValues) {
        store.previewLiveEffect(
            clipId: clipId,
            effectType: "color.grade",
            effectId: grade.effectId,
            params: grade.asParamsDict()
        )
    }

    private func commitGrade(clipId: String) {
        guard let g = draftGrade else { return }
        draftGrade = nil
        store.commitEffectParamsBatch(
            clipId: clipId,
            effectType: "color.grade",
            params: g.asParamsDict()
        )
    }
}

// ============================================================================
// Interactive Circular Color Wheel (Lift / Gamma / Gain RGB Puck + Master Luma)
// ============================================================================

private struct ColorWheelControl: View {
    let title: String
    let r: Double
    let g: Double
    let b: Double
    let neutral: Double
    let range: Double
    let onChange: (Double, Double, Double) -> Void
    let onCommit: () -> Void

    private let wheelSize: CGFloat = 114

    var body: some View {
        // Compute current luma mean & chroma offset vector (dx, dy) from RGB
        let luma = (r + g + b) / 3.0
        let dr = r - luma
        let dg = g - luma
        let db = b - luma
        // Inverse 3-axis projection onto 2D color wheel
        let cxNorm = max(-1.0, min(1.0, (dr - 0.5 * dg - 0.5 * db) / max(0.1, range * 0.6)))
        let cyNorm = max(-1.0, min(1.0, (0.866 * (dg - db)) / max(0.1, range * 0.6)))
        let radius = wheelSize * 0.44

        return VStack(spacing: 5) {
            Text(title)
                .font(.system(size: 8.5, weight: .bold))
                .foregroundStyle(StudioTheme.textSecondary)
                .tracking(0.5)

            ZStack {
                // Chromatic angular ring
                Circle()
                    .fill(
                        AngularGradient(
                            colors: [.red, .yellow, .green, .cyan, .blue, .purple, .red],
                            center: .center
                        )
                    )
                    .opacity(0.28)
                    .overlay(
                        Circle().fill(
                            RadialGradient(
                                colors: [StudioTheme.bgVoid.opacity(0.88), Color.clear],
                                center: .center,
                                startRadius: 4,
                                endRadius: wheelSize * 0.5
                            )
                        )
                    )
                    .overlay(Circle().stroke(StudioTheme.border, lineWidth: 1.25))

                // Subtle center crosshair
                Rectangle().fill(Color.white.opacity(0.14)).frame(width: wheelSize - 14, height: 0.75)
                Rectangle().fill(Color.white.opacity(0.14)).frame(width: 0.75, height: wheelSize - 14)

                // Draggable Color Puck
                Circle()
                    .fill(Color.white)
                    .overlay(Circle().stroke(StudioTheme.studioCyan, lineWidth: 2))
                    .frame(width: 11, height: 11)
                    .shadow(color: .black.opacity(0.75), radius: 2)
                    .offset(x: CGFloat(cxNorm) * radius, y: CGFloat(-cyNorm) * radius)
            }
            .frame(width: wheelSize, height: wheelSize)
            .contentShape(Circle())
            .gesture(
                DragGesture(minimumDistance: 0)
                    .onChanged { val in
                        let localX = (val.location.x - wheelSize * 0.5) / radius
                        let localY = -(val.location.y - wheelSize * 0.5) / radius
                        let mag = hypot(localX, localY)
                        let clampedX = mag > 1.0 ? localX / mag : localX
                        let clampedY = mag > 1.0 ? localY / mag : localY
                        let scale = range * 0.55
                        let offR = Double(clampedX) * scale
                        let offG = Double(-0.5 * clampedX + 0.866 * clampedY) * scale
                        let offB = Double(-0.5 * clampedX - 0.866 * clampedY) * scale
                        onChange(luma + offR, luma + offG, luma + offB)
                    }
                    .onEnded { _ in onCommit() }
            )
            .onTapGesture(count: 2) {
                onChange(neutral, neutral, neutral)
                onCommit()
            }

            // Master Luma wheel slider underneath
            Slider(
                value: Binding(
                    get: { luma },
                    set: { newLuma in
                        let delta = newLuma - luma
                        onChange(r + delta, g + delta, b + delta)
                    }
                ),
                in: (neutral - range)...(neutral + range),
                onEditingChanged: { editing in
                    if !editing { onCommit() }
                }
            )
            .controlSize(.mini)
            .tint(StudioTheme.studioCyan)
            .frame(width: wheelSize)

            Text(String(format: "R%.2f G%.2f B%.2f", r, g, b))
                .accessibilityElement(children: .ignore)
                .accessibilityLabel("\(title) values")
                .accessibilityValue(String(format: "Red %.2f, green %.2f, blue %.2f", r, g, b))
                .font(.system(size: 8.5, design: .monospaced))
                .foregroundStyle(StudioTheme.textMuted)
        }
    }
}

// ============================================================================
// Live Metal GPU Video Scopes Renderer (Waveform / RGB Parade / Vectorscope)
// ============================================================================

private struct MetalScopeCanvasView: View {
    let scopes: VideoScopesData?
    let mode: ScopeMode

    var body: some View {
        Canvas { ctx, size in
            // Draw Broadcast Graticule Lines
            if mode == .waveform || mode == .parade {
                for ire in [0.0, 0.25, 0.5, 0.75, 1.0] {
                    let y = size.height * (1.0 - ire)
                    var p = Path()
                    p.move(to: CGPoint(x: 0, y: y))
                    p.addLine(to: CGPoint(x: size.width, y: y))
                    ctx.stroke(p, with: .color(.white.opacity(ire == 0.5 ? 0.16 : 0.08)), lineWidth: 0.75)
                }
            } else {
                // Vectorscope polar circle + crosshair + Rec.709 Skin-Tone I-line
                let r = min(size.width, size.height) * 0.44
                let center = CGPoint(x: size.width * 0.5, y: size.height * 0.5)
                ctx.stroke(
                    Path(ellipseIn: CGRect(x: center.x - r, y: center.y - r, width: r * 2, height: r * 2)),
                    with: .color(.white.opacity(0.16)),
                    lineWidth: 1
                )
                ctx.stroke(
                    Path(ellipseIn: CGRect(x: center.x - r * 0.5, y: center.y - r * 0.5, width: r, height: r)),
                    with: .color(.white.opacity(0.08)),
                    lineWidth: 0.75
                )
                var skinLine = Path()
                skinLine.move(to: center)
                skinLine.addLine(to: CGPoint(x: center.x - r * 0.54, y: center.y - r * 0.84))
                ctx.stroke(skinLine, with: .color(StudioTheme.pendingAmber.opacity(0.35)), style: StrokeStyle(lineWidth: 1, dash: [3, 3]))
            }

            guard let s = scopes else { return }

            switch mode {
            case .waveform:
                let cols = s.waveWidth
                let rows = s.waveHeight
                let cw = size.width / CGFloat(cols)
                let ch = size.height / CGFloat(rows)
                for y in 0..<rows {
                    let drawY = size.height - CGFloat(y + 1) * ch
                    for x in 0..<cols {
                        let v = s.lumaWave[y * cols + x]
                        guard v > 0 else { continue }
                        let alpha = Double(v) / 255.0
                        let rect = CGRect(x: CGFloat(x) * cw, y: drawY, width: max(1.2, cw + 0.3), height: max(1.2, ch + 0.3))
                        ctx.fill(Path(rect), with: .color(StudioTheme.timecodeGreen.opacity(alpha * 0.92)))
                    }
                }

            case .parade:
                let cols = s.paradeWidth
                let rows = s.paradeHeight
                let thirdW = size.width / 3.0
                let cw = thirdW / CGFloat(cols)
                let ch = size.height / CGFloat(rows)
                let channelColors: [Color] = [
                    Color(red: 1.0, green: 0.28, blue: 0.28),
                    Color(red: 0.24, green: 0.95, blue: 0.45),
                    Color(red: 0.28, green: 0.62, blue: 1.0),
                ]
                for c in 0..<3 {
                    let ox = CGFloat(c) * thirdW
                    let stride = c * cols * rows
                    for y in 0..<rows {
                        let drawY = size.height - CGFloat(y + 1) * ch
                        for x in 0..<cols {
                            let v = s.rgbParade[stride + y * cols + x]
                            guard v > 0 else { continue }
                            let alpha = Double(v) / 255.0
                            let rect = CGRect(x: ox + CGFloat(x) * cw, y: drawY, width: max(1.1, cw + 0.25), height: max(1.1, ch + 0.25))
                            ctx.fill(Path(rect), with: .color(channelColors[c].opacity(alpha * 0.9)))
                        }
                    }
                }

            case .vectorscope:
                let sz = s.vectorSize
                let side = min(size.width, size.height) * 0.92
                let ox = (size.width - side) * 0.5
                let oy = (size.height - side) * 0.5
                let cell = side / CGFloat(sz)
                for y in 0..<sz {
                    let drawY = oy + side - CGFloat(y + 1) * cell
                    for x in 0..<sz {
                        let v = s.vectorscope[y * sz + x]
                        guard v > 0 else { continue }
                        let alpha = Double(v) / 255.0
                        let rect = CGRect(x: ox + CGFloat(x) * cell, y: drawY, width: max(1.4, cell + 0.3), height: max(1.4, cell + 0.3))
                        ctx.fill(Path(rect), with: .color(StudioTheme.studioCyan.opacity(alpha * 0.95)))
                    }
                }
            }
        }
    }
}
