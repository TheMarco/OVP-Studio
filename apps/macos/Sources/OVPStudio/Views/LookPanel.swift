import AppKit
import SwiftUI

struct LookPanel: View {
  @Bindable var store: StudioStore
  private static let full = [
    CGPoint(x: 0, y: 0), CGPoint(x: 1, y: 0), CGPoint(x: 1, y: 1), CGPoint(x: 0, y: 1),
  ]
  @State private var points = full
  @State private var shape = "polygon"
  @State private var reference: NSImage?
  @State private var current: NSImage?
  @State private var wipe = 0.0
  @State private var captured: Int64?
  @State private var at: Int64?
  @State private var mode = "grade"
  @State private var invert = false
  @State private var feather = 0.02
  @State private var hue = 0.0
  @State private var width = 180.0
  @State private var exposure = 0.0
  @State private var key = Color.green
  @State private var sampling = false

  private var ready: Bool {
    store.selectedClipId != nil && points.count >= 3 && points.count <= 24
      && store.project?.revision == captured
  }
  private var params: [String: Any] {
    [
      "mode": mode, "feather": feather, "exposure": exposure, "hue": hue, "width": width,
      "invert": invert ? "on" : "off", "count": points.count, "shape": shape,
    ]
  }
  private func spline(_ pts: [CGPoint], w: CGFloat, h: CGFloat) -> Path {
    var path = Path()
    let n = pts.count
    guard n >= 3 else { return path }
    let q = pts.map { CGPoint(x: $0.x * w, y: $0.y * h) }
    path.move(to: q[0])
    for i in 0..<n {
      let p0 = q[(i - 1 + n) % n]
      let p1 = q[i]
      let p2 = q[(i + 1) % n]
      let p3 = q[(i + 2) % n]
      let c1 = CGPoint(x: p1.x + (p2.x - p0.x) / 6, y: p1.y + (p2.y - p0.y) / 6)
      let c2 = CGPoint(x: p2.x - (p3.x - p1.x) / 6, y: p2.y - (p3.y - p1.y) / 6)
      path.addCurve(to: p2, control1: c1, control2: c2)
    }
    path.closeSubpath()
    return path
  }
  private func capture(_ frame: Int64, pin: Bool = false) {
    let id = store.selectedClipId
    store.editAction("referenceFrame", ["at": frame]) { r in
      guard let b64 = r["png"] as? String, let data = Data(base64Encoded: b64),
        let img = NSImage(data: data)
      else { return }
      if pin {
        reference = img
      } else if store.selectedClipId == id {
        current = img
        captured = store.project?.revision
        at = frame
      }
    }
  }
  private func clicked(_ p: CGPoint, image: NSImage) {
    if sampling {
      sampling = false
      guard let data = image.tiffRepresentation, let pixels = NSBitmapImageRep(data: data) else {
        return
      }
      let x = min(pixels.pixelsWide - 1, max(0, Int(p.x * CGFloat(pixels.pixelsWide))))
      let y = min(pixels.pixelsHigh - 1, max(0, Int(p.y * CGFloat(pixels.pixelsHigh))))
      if let c = pixels.colorAt(x: x, y: y) { key = Color(nsColor: c) }
    } else {
      for q in points where hypot((q.x - p.x), (q.y - p.y)) < 0.03 { return }
      guard points.count < 24 else { return }
      points.append(p)
    }
  }
  private func viewer(_ image: NSImage) -> some View {
    Image(nsImage: image).resizable().aspectRatio(contentMode: .fit)
      .overlay {
        GeometryReader { geo in
          let w = geo.size.width
          let h = geo.size.height
          ZStack(alignment: .topLeading) {
            if let reference {
              Image(nsImage: reference).resizable()
                .mask(alignment: .leading) { Rectangle().frame(width: w * wipe) }
            }
            Canvas { ctx, _ in
              if points.count >= 3 {
                let path: Path =
                  shape == "spline"
                  ? spline(points, w: w, h: h)
                  : {
                    var p = Path()
                    for (i, pt) in points.enumerated() {
                      let q = CGPoint(x: pt.x * w, y: pt.y * h)
                      if i == 0 { p.move(to: q) } else { p.addLine(to: q) }
                    }
                    p.closeSubpath()
                    return p
                  }()
                ctx.stroke(path, with: .color(.mint), lineWidth: 1.5)
              }
            }
            ForEach(points.indices, id: \.self) { i in
              Circle().fill(.white).frame(width: 10, height: 10)
                .position(x: points[i].x * w, y: points[i].y * h)
                .gesture(
                  DragGesture(minimumDistance: 1, coordinateSpace: .named("maskCanvas")).onChanged {
                    v in
                    guard !sampling, points.indices.contains(i) else { return }
                    points[i] = CGPoint(
                      x: min(1, max(0, v.location.x / max(1, w))),
                      y: min(1, max(0, v.location.y / max(1, h))))
                  }
                )
            }
          }.coordinateSpace(name: "maskCanvas").contentShape(Rectangle()).onTapGesture { p in
            clicked(CGPoint(x: p.x / max(1, w), y: p.y / max(1, h)), image: image)
          }
        }
      }
  }

  private var controls: some View {
    VStack(alignment: .leading) {
      Text(
        captured != store.project?.revision
          ? "The edit changed. Grab another frame."
          : sampling
            ? "Pick a screen color."
            : points.count < 3
              ? "New path or tap to add points (3–24). \(points.count)/24 · \(shape)"
              : "Tap to add, drag to adjust. \(points.count)/24 · \(shape) · frame \(at ?? 0)")
      HStack {
        Button("New path") { points.removeAll() }.helpSpotlight("mask-path")
        Button("Full frame") { points = Self.full }
        Button("Undo point") { if !points.isEmpty { points.removeLast() } }
        Toggle("Invert", isOn: $invert)
      }
      Picker("Shape", selection: $shape) {
        Text("Polygon").tag("polygon")
        Text("Spline").tag("spline")
      }.pickerStyle(.segmented)
      Picker("Output", selection: $mode) {
        Text("Color").tag("grade")
        Text("Cutout").tag("cutout")
        Text("Show matte").tag("matte")
      }.helpSpotlight("mask-output")
      Slider(value: $feather, in: 0...0.5) { Text("Feather") }.helpSpotlight("mask-feather")
      Slider(value: $hue, in: 0...360) { Text("Hue \(Int(hue))°") }
      Slider(value: $width, in: 0...180) { Text("Width ±\(Int(width))°") }
      if mode == "grade" {
        Slider(value: $exposure, in: -6...6, step: 0.1) {
          Text(String(format: "EV %+.1f", exposure))
        }
      }
      HStack {
        Button("Add mask") {
          var fields = params
          for (i, p) in points.enumerated() {
            fields["x\(i)"] = p.x
            fields["y\(i)"] = p.y
          }
          store.editAction("effect", ["type": "motion.window", "params": fields])
        }.disabled(!ready)
        Button("Track from shot start") {
          guard let id = store.selectedClipId else { return }
          store.editAction(
            "track",
            [
              "sourceClipId": id, "window": true, "points": points.map { [$0.x, $0.y] },
              "params": params,
            ])
        }.disabled(!ready || store.selectedClip?.start != at)
      }.helpSpotlight("mask-apply")
      Text("Tracking uses local Vision. Adjust points and tone curve in Motion.").foregroundStyle(
        .secondary)
      HStack {
        ColorPicker("Key", selection: $key, supportsOpacity: false)
        Button("Pick color") {
          wipe = 0
          sampling = true
        }.helpSpotlight("mask-pick")
        Button("Key out") {
          guard let color = NSColor(key).usingColorSpace(.sRGB) else { return }
          let rgb = String(
            format: "#%02X%02X%02XFF", Int(color.redComponent * 255),
            Int(color.greenComponent * 255), Int(color.blueComponent * 255))
          store.editAction("effect", ["type": "motion.chroma", "params": ["color": rgb]])
        }.disabled(captured != store.project?.revision || store.selectedClipId == nil).helpSpotlight("mask-key")
      }
    }
  }

  @Environment(\.helpSpot) private var spot
  var body: some View {
    HelpDisclosure("Compare shots and draw a mask", "compare", reveals: [
      "compare-current", "compare-pin", "mask-start", "mask-output", "mask-apply",
      "mask-path", "mask-frame", "mask-feather", "mask-pick", "mask-key"
    ]) {
      VStack(alignment: .leading) {
        HStack {
          Button("Pin reference") { capture(store.currentFrame, pin: true) }.helpSpotlight("compare-pin")
          Button("Grab current") { capture(store.currentFrame) }.helpSpotlight("compare-current")
          if let c = store.selectedClip { Button("Shot start") { capture(c.start) }.helpSpotlight("mask-start") }
        }
        if reference != nil { Slider(value: $wipe, in: 0...1) { Text("Reference wipe") } }
        if let current {
          viewer(current).helpSpotlight("mask-frame")
          controls
        } else if let spot, spot.hasPrefix("mask-"), spot != "mask-start" {
          Text("Click Grab current to see these controls. For a moving subject, use Shot start instead.")
            .helpSpotlight(spot)
        }
      }
    }
    .onChange(of: store.selectedClipId) { _, _ in
      current = nil
      points = Self.full
      shape = "polygon"
      sampling = false
    }
  }
}
