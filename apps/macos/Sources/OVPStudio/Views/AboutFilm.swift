import SwiftUI

/// The two halves of a film loop recede behind the play mark. One frame has
/// four perforations. Only the film clock advances, never the editor playhead.
struct AboutFilm: View {
    let visible: Bool
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.controlActiveState) private var activity
    @State private var paused = false
    @State private var elapsed = 0.0
    @State private var start = Date()

    private var running: Bool { visible && !reduceMotion && !paused && activity != .inactive }

    var body: some View {
        TimelineView(.animation(minimumInterval: 1 / 24, paused: !running)) { tick in
            let seconds = elapsed + (running ? max(0, tick.date.timeIntervalSince(start)) : 0)
            ZStack(alignment: .topTrailing) {
                Canvas { context, _ in
                    Self.draw(in: &context, seconds: seconds)
                }
                .accessibilityHidden(true)
                .allowsHitTesting(false)

                if !reduceMotion {
                    Button { paused.toggle() } label: {
                        HStack(spacing: 6) {
                            Image(systemName: paused ? "play.fill" : "pause.fill")
                                .font(.system(size: 9, weight: .semibold))
                                .frame(width: 11)
                            Text(formatSmpte(Int64(seconds * 24), fps: WireRational(n: 24, d: 1)))
                                .font(.system(size: 10, weight: .medium, design: .monospaced))
                        }
                        .foregroundStyle(.white.opacity(0.66))
                        .padding(.horizontal, 10).frame(height: 28)
                        .contentShape(Capsule())
                    }
                    .buttonStyle(AboutButtonStyle())
                    .accessibilityLabel(paused ? "Play film animation" : "Pause film animation")
                    .help(paused ? "Play film animation" : "Pause film animation")
                    .padding(.trailing, 12).padding(.top, 10)
                }
            }
        }
        .frame(width: 640, height: 278)
        .onChange(of: running) { old, _ in
            let now = Date()
            if old { elapsed += now.timeIntervalSince(start) }
            start = now
        }
    }

    static func draw(in context: inout GraphicsContext, seconds: Double) {
        let area = Path(CGRect(x: 0, y: 0, width: 640, height: 278))
        let teal = Color(red: 0, green: 0.97, blue: 0.94)
        let pink = Color(red: 1, green: 0.10, blue: 0.56)
        let violet = Color(red: 0.47, green: 0.21, blue: 1)
        let blue = Color(red: 0.08, green: 0.37, blue: 1)
        context.blendMode = .plusLighter
        for (x, y, color, r) in [(64.0, 138.0, teal, 0.14), (213, 142, blue, 0.33),
                                (408, 127, violet, 0.34), (576, 141, pink, 0.15)] {
            context.fill(area, with: .radialGradient(Gradient(colors: [color.opacity(r), .clear]),
                         center: CGPoint(x: x, y: y), startRadius: 0, endRadius: 135))
        }
        for i in 0..<135 {
            let seed = Double(i)
            let x = 320 + 318 * sin(71.8 * seed) + 7 * sin(0.18 * seconds + seed)
            let y = 134 + 106 * cos(seed * 43.6) + 11 * cos(0.23 * seconds + seed)
            let d = i.isMultiple(of: 9) ? 1.8 : 1.1
            let alpha = (0.36 + 0.23 * sin(seed + seconds * 0.9)) * (1 - abs(y - 134) / 130)
            context.fill(Path(ellipseIn: CGRect(x: x, y: y, width: d, height: d)), with: .color(.white.opacity(alpha)))
        }

        for side in [-1.0, 1.0] {
            let left = side < 0
            let colors = left ? [blue, .indigo, blue, teal, .cyan] : [blue, violet, .purple, pink, .orange]
            let ink = GraphicsContext.Shading.linearGradient(Gradient(colors: colors),
                       startPoint: CGPoint(x: 320, y: 0), endPoint: CGPoint(x: 320 + side * 340, y: 0))
            let bend = sin(seconds * 0.41 + side)
            // t is distance along the stock, v is the position across its width.
            func point(_ t: Double, _ v: Double) -> CGPoint {
                let x = 320 + side * (150 * t + 193 * t * t)
                let center = 137 - side * (44 * sin(4.13 * t - 0.52) * min(1, 3 * t) + 6 * bend * t)
                let half = 9 + 49 * t * t
                return CGPoint(x: x, y: center + v * half)
            }
            func strip(_ a: Double, _ b: Double) -> Path {
                var path = Path()
                path.move(to: point(0, a))
                for i in 1...64 { path.addLine(to: point(Double(i) / 64, a)) }
                if b != a {
                    for i in (0...64).reversed() { path.addLine(to: point(Double(i) / 64, b)) }
                    path.closeSubpath()
                }
                return path
            }
            func paint(_ path: Path, _ alpha: Double, _ width: Double = 0) {
                var layer = context
                layer.opacity = alpha
                if width == 0 { layer.fill(path, with: ink) }
                else { layer.stroke(path, with: ink, lineWidth: width) }
            }
            let stock = strip(-1, 1)
            paint(stock, 0.07)
            let glint = point(0.7 + 0.22 * sin(0.46 * seconds - side), side)
            context.fill(stock, with: .radialGradient(Gradient(colors: [.white.opacity(0.23), .clear]),
                                                        center: glint, startRadius: 0, endRadius: 68))
            for sign in [-1.0, 1.0] {
                let rim = strip(sign, sign)
                paint(rim, 0.04, 16)
                paint(rim, 0.09, 7)
                paint(rim, 0.25, 3)
                paint(rim, 0.85, 1.1)
                paint(strip(sign * 0.73, sign), 0.17)
                paint(strip(sign * 0.68, sign * 0.68), 0.42, 0.75)
                context.stroke(rim, with: .radialGradient(Gradient(colors: [.white, .clear]),
                                                          center: glint, startRadius: 0, endRadius: 34), lineWidth: 1.2)
                for i in 1...6 {
                    let offset = sign * (1 + Double(i) * (0.042 + 0.016 * bend))
                    paint(strip(offset, offset), 0.26 / Double(i), 0.65)
                }
            }

            // Move the perforations and frame edges together in opposite
            // parameter directions so both halves travel from left to right.
            var holes = Path()
            var divisions = Path()
            let phase = (seconds * 0.9).truncatingRemainder(dividingBy: 1)
            for i in -4...30 {
                let t = (Double(i) + side * 4 * phase) / 26
                guard t > 0 && t <= 1 else { continue }
                if i.isMultiple(of: 4) {
                    divisions.move(to: point(t, -0.68))
                    divisions.addLine(to: point(t, 0.68))
                }
                for sign in [-1.0, 1.0] {
                    let p = point(t, 0.855 * sign)
                    let width = 2.5 + 5.3 * t
                    let height = 2 + 4.7 * t * t
                    let box = CGRect(x: p.x - width / 2, y: p.y - height / 2, width: width, height: height)
                    holes.addRoundedRect(in: box, cornerSize: CGSize(width: 1, height: 1))
                }
            }
            paint(holes, 0.8)
            paint(divisions, 0.37, 1.4)
        }

        // Let the film disappear behind the mark, including its transparent center.
        context.blendMode = .normal
        let shadow = Color(red: 0.025, green: 0.03, blue: 0.075)
        context.fill(area, with: .radialGradient(Gradient(colors: [shadow, .clear]),
                     center: CGPoint(x: 320, y: 139), startRadius: 51, endRadius: 98))
    }
}
