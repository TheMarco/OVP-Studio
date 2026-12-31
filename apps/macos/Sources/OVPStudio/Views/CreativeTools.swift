import AppKit
import SwiftUI
import UniformTypeIdentifiers

struct CreativeTools: View {
  @Bindable var store: StudioStore
  @State private var title = ""
  @State private var showAssembly = false
  @State private var brand = Color.cyan
  @State private var preset = "lowerThird"
  @State private var duration = 96
  @State private var sources = [String]()
  @State private var target = ""
  @State private var spacing = 4
  @State private var search = ""
  @State private var staleNotes = false

  var body: some View {
    LookPanel(store: store)
    FinishingTools(store: store)
    HelpDisclosure("Titles and animation", "titles", reveals: [
      "template-text", "template-add", "template-file", "template-load", "animation-keys", "animation-ease", "animation-copy", "animation-paste"
    ]) {
      VStack(alignment: .leading, spacing: 8) {
        Picker("Layout", selection: $preset) {
          Text("Lower third").tag("lowerThird")
          Text("Intro").tag("intro")
          Text("End card").tag("endCard")
        }
        TextField("Title", text: $title).helpSpotlight("template-text")
        ColorPicker("Brand color", selection: $brand, supportsOpacity: false)
        Stepper("\(duration) frames", value: $duration, in: 1...3600)
        Button("Add title at playhead") {
          let c = NSColor(brand).usingColorSpace(.sRGB) ?? .white
          let color = String(
            format: "#%02X%02X%02X", Int(c.redComponent * 255), Int(c.greenComponent * 255),
            Int(c.blueComponent * 255))
          store.editAction(
            "template",
            [
              "text": title, "preset": preset, "brand": color, "start": store.currentFrame,
              "end": store.currentFrame + Int64(duration),
            ])
        }.disabled(title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty).helpSpotlight("template-add", alignment: 0.6)
        HStack {
          Button("Save layer…") { save("exportTemplate") }.disabled(store.selectedClipId == nil).helpSpotlight("template-file")
          Button("Load layer…") { loadTemplate() }.helpSpotlight("template-load", alignment: 0.72)
        }
        Text(
          "Save a title, generator or still and its effects. Enter replacement text above or select a still to fill an image slot."
        ).foregroundStyle(.secondary)
        if let c = store.selectedClip {
          Divider()
          VStack(alignment: .leading, spacing: 6) { AnimationControls(store: store, clip: c) }.helpSpotlight("animation-keys")
        }
      }.padding(.vertical, 6)
    }
    DisclosureGroup("Beat edit and camera angles", isExpanded: $showAssembly) {
      if showAssembly { assembly }
    }.helpDisclosure("beats", expanded: $showAssembly, reveals: [
      "assembly-track", "assembly-shots", "assembly-every", "assembly-build", "camera-grid"
    ])
    HelpDisclosure("Share review notes", "notes", reveals: ["notes-export","notes-chapters","notes-revision","notes-import"]) {
      VStack(alignment: .leading, spacing: 7) {
        Text("Review notes carry the timeline, revision and frame rate. Import adds markers.")
          .foregroundStyle(.secondary)
        Button("Export review notes…") { save("reviewExport") }.helpSpotlight("notes-export")
        Button("Export chapter times…") { save("exportChapters") }.helpSpotlight("notes-chapters")
        Toggle("Allow a different revision", isOn: $staleNotes).helpSpotlight("notes-revision")
        Button("Import notes…") {
          let dialog = NSOpenPanel()
          dialog.allowedContentTypes = [.json]
          guard dialog.runModal() == .OK, let url = dialog.url else { return }
          do {
            guard (try url.resourceValues(forKeys: [.fileSizeKey]).fileSize ?? 0) < 16_777_216
            else {
              store.errorMessage = "Choose a review file under 16 MB."
              return
            }
            store.editAction(
              "reviewImport",
              ["text": try String(contentsOf: url, encoding: .utf8), "allowStale": staleNotes])
          } catch { store.errorMessage = error.localizedDescription }
        }.helpSpotlight("notes-import")
      }.padding(.vertical, 6)
    }
  }

  @ViewBuilder private var assembly: some View {
    if let project = store.project, let seq = store.sequence {
      VStack(alignment: .leading, spacing: 7) {
        Picker("Picture track", selection: $target) {
          Text("Choose").tag("")
          ForEach(
            seq.trackOrder.filter {
              seq.tracks[$0]?.kind == "video" && seq.tracks[$0]?.locked == false
            }, id: \.self
          ) { t in
            Text(seq.tracks[t]?.name ?? t).tag(t)
          }
        }.helpSpotlight("assembly-track")
        TextField("Find shots", text: $search).helpSpotlight("assembly-shots")
        Text(
          "Check shots in playback order. Beat edits prefer favorite ranges and leave sound alone."
        ).foregroundStyle(.secondary)
        ForEach(project.assets.keys.sorted(), id: \.self) { id in
          if let asset = project.assets[id],
            asset.streams.values.contains(where: { $0.kind != "audio" }),
            search.isEmpty || asset.name.localizedCaseInsensitiveContains(search)
          {
            Toggle(
              asset.name,
              isOn: Binding(
                get: { sources.contains(id) },
                set: { value in
                  sources.removeAll { $0 == id }
                  if value { sources.append(id) }
                }))
          }
        }
        Stepper("Cut every \(spacing) beats", value: $spacing, in: 1...64).helpSpotlight("assembly-every")
        Button("Build on an empty picture range") {
          var fields: [String: Any] = ["assetIds": sources, "videoTrack": target, "every": spacing]
          if let end = store.outFrame, end >= store.currentFrame { fields["end"] = end + 1 }
          store.editAction("beatCut", fields)
        }.disabled(target.isEmpty || sources.isEmpty).helpSpotlight("assembly-build")
        AngleGrid(store: store, sources: Array(sources.prefix(4)), target: target)
        Text(
          "For cameras aligned at frame zero, mark Out and choose a take. Replaces only the picture from here through Out."
        ).foregroundStyle(.secondary)
        ForEach(Array(sources.prefix(4)), id: \.self) { id in
          Button("Use " + (project.assets[id]?.name ?? id)) {
            guard let out = store.outFrame else { return }
            store.editAction("angleCut", ["assetId": id, "videoTrack": target, "end": out + 1])
          }.disabled(target.isEmpty || (store.outFrame ?? -1) < store.currentFrame)
        }
      }.padding(.vertical, 6)
    }
  }
  private func loadTemplate() {
    let dialog = NSOpenPanel()
    dialog.allowedContentTypes = [.json]
    guard dialog.runModal() == .OK, let url = dialog.url else { return }
    do {
      guard (try url.resourceValues(forKeys: [.fileSizeKey]).fileSize ?? Int.max) <= 16_777_216
      else {
        store.errorMessage = "Choose a layer preset under 16 MB."
        return
      }
      var fields: [String: Any] = [
        "text": try String(contentsOf: url, encoding: .utf8), "label": title,
      ]
      if let id = store.selectedClip?.source.assetId { fields["assetId"] = id }
      store.editAction("importTemplate", fields)
    } catch { store.errorMessage = error.localizedDescription }
  }
  private func save(_ action: String) {
    store.editAction(action) { r in
      guard let text = r["text"] as? String else { return }
      let dialog = NSSavePanel()
      dialog.allowedContentTypes = action == "exportChapters" ? [.plainText] : [.json]
      dialog.nameFieldStringValue =
        action == "exportTemplate"
        ? "layer.json" : action == "reviewExport" ? "review.json" : "chapters.txt"
      guard dialog.runModal() == .OK, let url = dialog.url else { return }
      do { try text.write(to: url, atomically: true, encoding: .utf8) } catch {
        store.errorMessage = error.localizedDescription
      }
    }
  }
}

struct CurvePreview: View {
  let keys: [KeyframeEntry]
  var body: some View {
    Canvas { ctx, size in
      guard let first = keys.first, let last = keys.last, last.at > first.at else { return }
      let values = keys.map(\.value)
      let low = values.min() ?? 0
      let span = max(0.00001, (values.max() ?? 1) - low)
      var line = Path()
      for k in keys {
        let p = CGPoint(
          x: Double(k.at - first.at) / Double(last.at - first.at) * size.width,
          y: 4 + (1 - (k.value - low) / span) * (size.height - 8))
        if k.at == first.at { line.move(to: p) } else { line.addLine(to: p) }
        ctx.fill(
          Path(ellipseIn: CGRect(x: p.x - 2, y: p.y - 2, width: 4, height: 4)), with: .color(.white)
        )
      }
      ctx.stroke(line, with: .color(StudioTheme.studioCyan), lineWidth: 1.4)
    }.frame(height: 60).background(StudioTheme.bgVoid)
  }
}


private struct AnimationControls: View {
  @Bindable var store: StudioStore
  let clip: ClipModel
  @Environment(\.helpSpot) private var spot
  @State private var curve = "both"
  @State private var points = [0.42, 0.0, 0.58, 1.0]
  @State private var target = ""
  @State private var first: Int64?
  @State private var last: Int64?

  private struct Control: Identifiable {
    let effect: String
    let param: String
    let keys: [KeyframeEntry]
    var id: String { effect + "/" + param }
    var fields: [String: Any] { ["effectId": effect, "param": param] }
    var anchors: [KeyframeEntry] {
      keys.filter { !$0.generated || $0.at == keys.first?.at || $0.at == keys.last?.at }
    }
  }

  private var controls: [Control] {
    var result: [Control] = []
    for id in clip.effectOrder {
      guard let effect = clip.effects[id] else { continue }
      for param in effect.params.keys.sorted() {
        let raw = effect.params[param]
        let keys = extractKeyframes(from: raw)
        if !keys.isEmpty || (!store.sourceViewer.keyCopy.isEmpty && param != "ovpMix" && raw?.doubleValue != nil) {
          result.append(Control(effect: id, param: param, keys: keys))
        }
      }
    }
    return result
  }

  var body: some View {
    let options = controls
    if let c = options.first(where: { $0.id == target })
      ?? options.first(where: { !$0.keys.isEmpty }) ?? options.first {
      Picker("Property", selection: Binding(get: { c.id }, set: {
        target = $0
        first = nil
        last = nil
      })) {
        ForEach(options) { item in Text("\(item.effect) · \(item.param)").tag(item.id) }
      }
      if spot == "animation-ease" && c.anchors.count < 2 {
        Text("Choose a property with at least two saved keys to see Easing.")
          .helpSpotlight("animation-ease")
      } else if spot == "animation-copy" && c.anchors.isEmpty {
        Text("Choose a property with saved keys to see the First and Last menus.")
          .helpSpotlight("animation-copy")
      }
      if c.anchors.count > 1 {
        CurvePreview(keys: c.keys)
        Picker("Easing", selection: $curve) {
          Text("Ease in").tag("in")
          Text("Ease out").tag("out")
          Text("Ease both").tag("both")
          Text("Linear").tag("linear")
          Text("Custom Bézier").tag("bezier")
        }.helpSpotlight("animation-ease")
        if curve == "bezier" { BezierEditor(points: $points) }
        Button("Apply easing to \(c.param)") {
          var fields = c.fields
          fields["curve"] = curve
          if curve == "bezier" { fields["controlPoints"] = points }
          store.editAction("ease", fields)
        }
      }
      clipboard(c)
    } else {
      Text("Add keyframes to a numeric control to edit its timing.").foregroundStyle(.secondary)
    }
  }

  @ViewBuilder private func clipboard(_ c: Control) -> some View {
    let anchors = c.anchors
    if let start = (anchors.first { $0.at == first } ?? anchors.first)?.at {
      let end = anchors.first { $0.at == last && $0.at >= start }?.at ?? start
      Text(store.sequence?.tracks[clip.trackId]?.kind == "audio" ? "Copy a key or range in audio samples" : "Copy a key or range in clip frames").foregroundStyle(.secondary)
      VStack(alignment: .leading, spacing: 6) {
        Picker("First", selection: Binding(get: { start }, set: { first = $0; last = nil })) {
          ForEach(anchors) { k in Text("\(k.at) · \(k.value, specifier: "%.3f")").tag(k.at) }
        }
        Picker("Last", selection: Binding(get: { end }, set: { last = $0 })) {
          ForEach(anchors.filter { $0.at >= start }) { k in Text("\(k.at)").tag(k.at) }
        }
        Button("Copy") {
          var fields = c.fields
          fields["firstKey"] = start
          fields["lastKey"] = end
          store.editAction("copyKeyframes", fields) { report in
            store.sourceViewer.keyCopy = report.filter { $0.key == "keyframes" || $0.key == "keyRate" }
          }
        }
      }.helpSpotlight("animation-copy")
    }
    if !store.sourceViewer.keyCopy.isEmpty {
      HStack {
        Button("Paste at playhead") {
          var fields = c.fields
          fields.merge(store.sourceViewer.keyCopy) { _, value in value }
          store.editAction("pasteKeyframes", fields)
        }.helpSpotlight("animation-paste")
        Button("Clear copy") { store.sourceViewer.keyCopy = [:] }
      }
      Text("Choose a numeric property on this or another clip. Keys at matching frames are replaced.")
        .foregroundStyle(.secondary)
    }
  }
}
