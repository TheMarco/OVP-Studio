import SwiftUI

struct BottomTransportView: View {
    @Bindable var store: StudioStore

    var body: some View {
        let fps = store.sequence?.fps ?? WireRational(n: 24000, d: 1001)
        let samplePos = frameSample(store.currentFrame, fps: fps)

        HStack(spacing: 14) {
            // 1. Iconic Recessed Matte Black Emerald-Green Digital Timecode Display
            Button {
                let all = TimeDisplayFormat.allCases
                if let idx = all.firstIndex(of: store.timeFormat) {
                    store.timeFormat = all[(idx + 1) % all.count]
                }
            } label: {
                HStack(spacing: 8) {
                    Text(formatSmpte(store.currentFrame, fps: fps, format: store.timeFormat))
                        .font(.system(size: 18, weight: .bold, design: .monospaced))
                        .foregroundStyle(StudioTheme.timecodeGreen)
                        .frame(minWidth: 126, alignment: .leading)

                    VStack(alignment: .leading, spacing: 0) {
                        Text("f \(store.currentFrame)/\(store.totalFrames)")
                            .font(.system(size: 9, weight: .semibold, design: .monospaced))
                            .foregroundStyle(StudioTheme.textSecondary)
                        Text("B(f) \(samplePos)")
                            .font(.system(size: 8.5, weight: .medium, design: .monospaced))
                            .foregroundStyle(StudioTheme.textMuted)
                    }
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 4)
                .background(Color.black.opacity(0.78), in: RoundedRectangle(cornerRadius: 6))
                .overlay(RoundedRectangle(cornerRadius: 6).stroke(StudioTheme.border, lineWidth: 1))
            }
            .buttonStyle(.plain)
            .help("Click to cycle SMPTE / Frames / 48 kHz Samples")
            .accessibilityLabel("Timecode display, \(formatSmpte(store.currentFrame, fps: fps, format: store.timeFormat))")
            .accessibilityValue("Frame \(store.currentFrame) of \(store.totalFrames)")
            .accessibilityHint("Activates to cycle SMPTE, frames, and 48 kilohertz samples")

            // 2. Pro Transport Controls (Start, -1f, J, Play/Pause, L, +1f, Loop)
            HStack(spacing: 4) {
                transportBtn(icon: "backward.end.fill", label: "Jump to start", active: false) { store.seek(to: 0) }
                    .help("Jump to Start")
                transportBtn(icon: "chevron.left", label: "Step back one frame", active: false) { store.seek(to: store.currentFrame - 1) }
                    .help("Step Back 1 Frame (←)")
                transportBtn(icon: "backward.fill", label: "Shuttle reverse", active: store.playing && store.playbackRate < 0, activeColor: StudioTheme.studioBlue) {
                    store.jog(direction: -1)
                }
                .help("Shuttle Reverse (J)")
                transportBtn(
                    icon: store.playing ? "pause.fill" : "play.fill",
                    label: store.playing ? "Pause" : "Play",
                    active: store.playing && store.playbackRate > 0,
                    activeColor: StudioTheme.meterGreen
                ) { store.togglePlayPause() }
                .help("Play / Pause (Space / K)").helpSpotlight("play")
                transportBtn(icon: "forward.fill", label: "Shuttle forward", active: store.playing && store.playbackRate > 1, activeColor: StudioTheme.studioBlue) {
                    store.jog(direction: 1)
                }
                .help("Shuttle Forward (L)")
                transportBtn(icon: "chevron.right", label: "Step forward one frame", active: false) { store.seek(to: store.currentFrame + 1) }
                    .help("Step Forward 1 Frame (→)")
                transportBtn(icon: "repeat", label: "Loop playback", active: store.loopEnabled, activeColor: StudioTheme.studioCyan) {
                    store.loopEnabled.toggle()
                }
                .help("Toggle Loop Playback")
                .accessibilityValue(store.loopEnabled ? "On" : "Off")
            }

            // 3. In / Out / Duration Range HUD
            HStack(spacing: 8) {
                Button { store.inFrame = store.currentFrame } label: {
                    hudField("IN", store.inFrame.map { "f\($0)" } ?? "—")
                }
                .buttonStyle(.plain)
                .help("Mark In (I)")
                .accessibilityLabel("Mark in point")
                .accessibilityValue(store.inFrame.map { "frame \($0)" } ?? "Not set")

                Button { store.outFrame = store.currentFrame } label: {
                    hudField("OUT", store.outFrame.map { "f\($0)" } ?? "—")
                }
                .buttonStyle(.plain)
                .help("Mark Out (O)")
                .accessibilityLabel("Mark out point")
                .accessibilityValue(store.outFrame.map { "frame \($0)" } ?? "Not set")

                let durF = (store.inFrame != nil && store.outFrame != nil && store.outFrame! > store.inFrame!)
                    ? (store.outFrame! - store.inFrame!)
                    : store.totalFrames
                hudField("DUR", "\(durF)f")
            }
            .padding(.horizontal, 8)
            .padding(.vertical, 3)
            .background(StudioTheme.bgVoid.opacity(0.7), in: RoundedRectangle(cornerRadius: 5))
            .overlay(RoundedRectangle(cornerRadius: 5).stroke(StudioTheme.borderSubtle, lineWidth: 1))

            // 4. Status Line
            Text(store.statusMessage)
                .font(.system(size: 10.5, weight: .medium))
                .foregroundStyle(StudioTheme.textSecondary)
                .lineLimit(1)
                .truncationMode(.tail)

            Spacer(minLength: 8)

            // 5. Live 48 kHz Stereo dBFS Output Meter + Resettable CLIP LED
            HStack(spacing: 6) {
                StereoHorizontalMeter(
                    peakL: store.peakL,
                    peakR: store.peakR,
                    holdL: store.holdL,
                    holdR: store.holdR
                )
                .frame(width: 112, height: 16)
                .accessibilityElement(children: .ignore)
                .accessibilityLabel("Stereo output level")
                .accessibilityValue(String(format: "Left %.1f dBFS, right %.1f dBFS", store.peakL, store.peakR))

                Button {
                    store.masterClipped = false
                } label: {
                    Text("CLIP")
                        .font(.system(size: 8.5, weight: .bold, design: .monospaced))
                        .foregroundStyle(store.masterClipped ? .white : StudioTheme.textMuted)
                        .padding(.horizontal, 5)
                        .padding(.vertical, 2)
                        .background(store.masterClipped ? StudioTheme.dangerRed : StudioTheme.bgVoid, in: RoundedRectangle(cornerRadius: 3))
                }
                .buttonStyle(.plain)
                .help("Click to Reset Clip Indicator")
                .accessibilityLabel(store.masterClipped ? "Clipping detected, reset clip indicator" : "Clip indicator, no clipping")
            }

            // 6. Timeline Horizontal Zoom
            HStack(spacing: 4) {
                Button { store.pixelsPerFrame = max(1.2, store.pixelsPerFrame * 0.78) } label: {
                    Image(systemName: "minus.magnifyingglass").font(.system(size: 11))
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Zoom timeline out")
                Slider(value: $store.pixelsPerFrame, in: 1.2...14.0)
                    .frame(width: 80)
                    .controlSize(.mini)
                    .accessibilityLabel("Timeline zoom").helpSpotlight("zoom")
                    .accessibilityValue(String(format: "%.1f pixels per frame", store.pixelsPerFrame))
                Button { store.pixelsPerFrame = min(14.0, store.pixelsPerFrame * 1.28) } label: {
                    Image(systemName: "plus.magnifyingglass").font(.system(size: 11))
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Zoom timeline in")
            }
            .foregroundStyle(StudioTheme.textSecondary)
        }
        .padding(.horizontal, 12)
        .frame(height: 46)
        .background(StudioTheme.bgHeader)
        .overlay(alignment: .top) { Rectangle().fill(StudioTheme.border).frame(height: 1) }
    }

    private func transportBtn(icon: String, label: String, active: Bool, activeColor: Color = StudioTheme.studioCyan, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Image(systemName: icon)
                .font(.system(size: 11.5, weight: .bold))
                .frame(width: 28, height: 26)
                .foregroundStyle(active ? StudioTheme.bgVoid : StudioTheme.textPrimary)
                .background(active ? activeColor : StudioTheme.bgElevated, in: RoundedRectangle(cornerRadius: 5))
                .overlay(RoundedRectangle(cornerRadius: 5).stroke(active ? activeColor : StudioTheme.border, lineWidth: 0.75))
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
    }

    private func hudField(_ title: String, _ value: String) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(title)
                .font(.system(size: 7.5, weight: .bold))
                .foregroundStyle(StudioTheme.textMuted)
            Text(value)
                .font(.system(size: 10, weight: .medium, design: .monospaced))
                .foregroundStyle(StudioTheme.textPrimary)
        }
    }
}

private struct StereoHorizontalMeter: View {
    let peakL: Float
    let peakR: Float
    let holdL: Float
    let holdR: Float

    private func norm(_ db: Float) -> CGFloat {
        CGFloat(max(0, min(1, (db + 60.0) / 60.0)))
    }

    var body: some View {
        GeometryReader { geo in
            VStack(spacing: 2) {
                bar(width: geo.size.width, level: norm(peakL), hold: norm(holdL))
                bar(width: geo.size.width, level: norm(peakR), hold: norm(holdR))
            }
        }
        .padding(2)
        .background(Color.black.opacity(0.75), in: RoundedRectangle(cornerRadius: 4))
        .overlay(RoundedRectangle(cornerRadius: 4).stroke(StudioTheme.border, lineWidth: 0.75))
    }

    private func bar(width: CGFloat, level: CGFloat, hold: CGFloat) -> some View {
        ZStack(alignment: .leading) {
            RoundedRectangle(cornerRadius: 1.5).fill(StudioTheme.bgVoid)
            RoundedRectangle(cornerRadius: 1.5)
                .fill(
                    LinearGradient(
                        stops: [
                            .init(color: StudioTheme.meterGreen, location: 0.0),
                            .init(color: StudioTheme.meterGreen, location: 0.68),
                            .init(color: StudioTheme.meterYellow, location: 0.86),
                            .init(color: StudioTheme.meterRed, location: 1.0),
                        ],
                        startPoint: .leading,
                        endPoint: .trailing
                    )
                )
                .frame(width: max(0, (width - 4) * level))
            if hold > 0.02 {
                Rectangle()
                    .fill(Color.white.opacity(0.85))
                    .frame(width: 1.5)
                    .offset(x: max(0, min(width - 6, (width - 4) * hold)))
            }
        }
    }
}
