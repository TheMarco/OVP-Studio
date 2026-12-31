import SwiftUI

struct BezierEditor: View {
  @Binding var points: [Double]

  private static let defaults: [Double] = [0.42, 0, 0.58, 1]
  private static let labels = ["X1", "Y1", "X2", "Y2"]

  private var cur: [Double] {
    (0..<4).map { i in clamp(i < points.count ? points[i] : Self.defaults[i]) }
  }

  private func clamp(_ v: Double) -> Double { min(1, max(0, v.isFinite ? v : 0)) }

  private func set(_ i: Int, _ v: Double) {
    var next = cur
    next[i] = clamp(v)
    points = next
  }

  var body: some View {
    VStack(spacing: 6) {
      GeometryReader { geo in
        let w = geo.size.width, h = geo.size.height
        let px = { (x: Double) in clamp(x) * w }
        let py = { (y: Double) in (1 - clamp(y)) * h }
        ZStack {
          Path { path in
            for g in [0.25, 0.5, 0.75] {
              path.move(to: CGPoint(x: g * w, y: 0))
              path.addLine(to: CGPoint(x: g * w, y: h))
              path.move(to: CGPoint(x: 0, y: g * h))
              path.addLine(to: CGPoint(x: w, y: g * h))
            }
          }.stroke(Color.primary.opacity(0.14), lineWidth: 1)
          Path { path in
            path.move(to: CGPoint(x: 0, y: h))
            path.addLine(to: CGPoint(x: w, y: 0))
          }.stroke(Color.primary.opacity(0.2), style: StrokeStyle(lineWidth: 1, dash: [3, 3]))
          Path { path in
            path.move(to: CGPoint(x: 0, y: h))
            path.addCurve(to: CGPoint(x: w, y: 0),
              control1: CGPoint(x: px(cur[0]), y: py(cur[1])),
              control2: CGPoint(x: px(cur[2]), y: py(cur[3])))
          }.stroke(StudioTheme.studioCyan, lineWidth: 1.8)
          Path { path in
            path.move(to: CGPoint(x: 0, y: h))
            path.addLine(to: CGPoint(x: px(cur[0]), y: py(cur[1])))
            path.move(to: CGPoint(x: w, y: 0))
            path.addLine(to: CGPoint(x: px(cur[2]), y: py(cur[3])))
          }.stroke(Color.primary.opacity(0.45), lineWidth: 1)
          ForEach(0..<2, id: \.self) { i in
            Circle()
              .fill(StudioTheme.studioCyan)
              .stroke(.white, lineWidth: 1.5)
              .frame(width: 12, height: 12)
              .position(x: px(cur[i * 2]), y: py(cur[i * 2 + 1]))
              .accessibilityLabel(i == 0 ? "Handle 1" : "Handle 2")
              .accessibilityValue("\(cur[i * 2], specifier: "%.2f"), \(cur[i * 2 + 1], specifier: "%.2f")")
              .accessibilityAdjustableAction { dir in
                var next = cur
                switch dir {
                case .increment: next[i * 2 + 1] = clamp(next[i * 2 + 1] + 0.01)
                case .decrement: next[i * 2 + 1] = clamp(next[i * 2 + 1] - 0.01)
                @unknown default: break
                }
                points = next
              }
              .gesture(
                DragGesture(minimumDistance: 0, coordinateSpace: .named("timingGraph"))
                  .onChanged { value in
                    var next = cur
                    next[i * 2] = clamp(value.location.x / w)
                    next[i * 2 + 1] = clamp(1 - value.location.y / h)
                    points = next
                  }
              )
          }
        }.coordinateSpace(name: "timingGraph")
      }
      .frame(height: 140)
      .padding(8)
      .background(StudioTheme.bgVoid)
      .cornerRadius(6)
      LazyVGrid(columns: [GridItem(.flexible()), GridItem(.flexible())], spacing: 4) {
        ForEach(0..<4, id: \.self) { i in
          HStack(spacing: 4) {
            Text(Self.labels[i]).font(.caption).foregroundStyle(.secondary)
            TextField(
              Self.labels[i],
              value: Binding(
                get: { cur[i] }, set: { set(i, $0) }),
              format: .number.precision(.fractionLength(2))
            )
            .textFieldStyle(.roundedBorder)
            .frame(minWidth: 46)
          }
        }
      }.frame(maxWidth: 260)
    }.frame(maxWidth: 260)
  }
}
