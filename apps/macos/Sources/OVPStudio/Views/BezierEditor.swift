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

  private func handle(_ i: Int, at position: CGPoint, size: CGSize) -> some View {
    let x = i * 2
    let y = x + 1
    let values = cur
    let description = Text("\(values[x], specifier: "%.2f"), \(values[y], specifier: "%.2f")")
    return Circle()
      .fill(StudioTheme.studioCyan)
      .stroke(Color.white, lineWidth: 1.5)
      .frame(width: 12, height: 12)
      .position(position)
      .accessibilityLabel(i == 0 ? "Handle 1" : "Handle 2")
      .accessibilityValue(description)
      .accessibilityAdjustableAction { direction in
        switch direction {
        case .increment: set(y, cur[y] + 0.01)
        case .decrement: set(y, cur[y] - 0.01)
        @unknown default: break
        }
      }
      .gesture(
        DragGesture(minimumDistance: 0, coordinateSpace: .named("timingGraph"))
          .onChanged { value in
            guard size.width > 0, size.height > 0 else { return }
            var next = cur
            next[x] = clamp(Double(value.location.x / size.width))
            next[y] = clamp(1 - Double(value.location.y / size.height))
            points = next
          }
      )
  }

  private func graph(size: CGSize) -> some View {
    let w = size.width, h = size.height
    let start = CGPoint(x: 0, y: h)
    let end = CGPoint(x: w, y: 0)
    let values = cur
    let first = CGPoint(x: CGFloat(values[0]) * w, y: CGFloat(1 - values[1]) * h)
    let second = CGPoint(x: CGFloat(values[2]) * w, y: CGFloat(1 - values[3]) * h)
    return ZStack {
      Path { path in
        for g: CGFloat in [0.25, 0.5, 0.75] {
          path.move(to: CGPoint(x: g * w, y: 0))
          path.addLine(to: CGPoint(x: g * w, y: h))
          path.move(to: CGPoint(x: 0, y: g * h))
          path.addLine(to: CGPoint(x: w, y: g * h))
        }
      }.stroke(Color.primary.opacity(0.14), lineWidth: 1)
      Path { path in
        path.move(to: start)
        path.addLine(to: end)
      }.stroke(Color.primary.opacity(0.2), style: StrokeStyle(lineWidth: 1, dash: [3, 3]))
      Path { path in
        path.move(to: start)
        path.addCurve(to: end, control1: first, control2: second)
      }.stroke(StudioTheme.studioCyan, lineWidth: 1.8)
      Path { path in
        path.move(to: start)
        path.addLine(to: first)
        path.move(to: end)
        path.addLine(to: second)
      }.stroke(Color.primary.opacity(0.45), lineWidth: 1)
      handle(0, at: first, size: size)
      handle(1, at: second, size: size)
    }.coordinateSpace(name: "timingGraph")
  }

  var body: some View {
    VStack(spacing: 6) {
      GeometryReader { geo in
        graph(size: geo.size)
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
