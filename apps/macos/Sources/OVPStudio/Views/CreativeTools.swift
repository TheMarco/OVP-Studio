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
  @State private var curve = "both"
  @State private var sources = [String]()
  @State private var target = ""
  @State private var spacing = 4
  @State private var search = ""
  @State private var staleNotes = false

  var body: some View {
    LookPanel(store: store)
    FinishingTools(store: store)
    DisclosureGroup("Titles and animation") {
      VStack(alignment: .leading, spacing: 8) {
        Picker("Layout", selection: $preset) {
          Text("Lower third").tag("lowerThird")
          Text("Intro").tag("intro")
          Text("End card").tag("endCard")
        }
        TextField("Title", text: $title)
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
        }.disabled(title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
        HStack {
          Button("Save layer…") { save("exportTemplate") }.disabled(store.selectedClipId == nil)
          Button("Load layer…") { loadTemplate() }
        }
        Text(
          "Save a title, generator or still and its effects. Enter replacement text above or select a still to fill an image slot."
        ).foregroundStyle(.secondary)
        if let c = store.selectedClip {
          Divider()
          Picker("Easing", selection: $curve) {
            Text("Ease in").tag("in")
            Text("Ease out").tag("out")
            Text("Ease both").tag("both")
            Text("Linear").tag("linear")
          }
          Text("Add two keyframes to a control. Apply easing to bake the curve into editable keys.")
            .foregroundStyle(.secondary)
          ForEach(c.effectOrder, id: \.self) { id in
            if let fx = c.effects[id] {
              ForEach(fx.params.keys.sorted(), id: \.self) { param in
                let keys = extractKeyframes(from: fx.params[param])
                if keys.count > 1 {
                  CurvePreview(keys: keys)
                  Button("Apply to \(id) · \(param)") {
                    store.editAction("ease", ["effectId": id, "param": param, "curve": curve])
                  }
                }
              }
            }
          }
        }
      }.padding(.vertical, 6)
    }
    DisclosureGroup("Beat edit and camera angles", isExpanded: $showAssembly) {
      if showAssembly { assembly }
    }
    DisclosureGroup("Share review notes") {
      VStack(alignment: .leading, spacing: 7) {
        Text("Review notes carry the timeline, revision and frame rate. Import adds markers.")
          .foregroundStyle(.secondary)
        Button("Export review notes…") { save("reviewExport") }
        Button("Export chapter times…") { save("exportChapters") }
        Toggle("Allow a different revision", isOn: $staleNotes)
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
        }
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
        }
        TextField("Find shots", text: $search)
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
        Stepper("Cut every \(spacing) beats", value: $spacing, in: 1...64)
        Button("Build on an empty picture range") {
          var fields: [String: Any] = ["assetIds": sources, "videoTrack": target, "every": spacing]
          if let end = store.outFrame, end >= store.currentFrame { fields["end"] = end + 1 }
          store.editAction("beatCut", fields)
        }.disabled(target.isEmpty || sources.isEmpty)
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
