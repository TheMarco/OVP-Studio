import SwiftUI

struct AngleGrid: View {
  @Bindable var store: StudioStore
  let sources: [String]
  let target: String
  @State private var open = false
  @State private var armed = false
  @State private var offsets = [String: Int64]()
  @State private var images = [String: NSImage]()
  @State private var loaded: Int64?
  @State private var choices = [Switch]()
  @State private var end: Int64?
  private struct Switch {
    let at: Int64
    let id: String
    let sourceIn: Int64
    var fields: [String: Any] { ["at": at, "assetId": id, "sourceIn": sourceIn] }
  }
  private var active: Bool { !choices.isEmpty && end == nil }
  private var setup: String {
    "\(store.activeBranch)/\(store.project?.revision ?? -1)/\(target)/\(sources.map { "\($0):\(offsets[$0] ?? 0)" }.joined(separator:","))"
  }
  private func choice(_ id: String) -> Switch {
    Switch(at: store.currentFrame, id: id, sourceIn: store.currentFrame + (offsets[id] ?? 0))
  }
  // Only one grid request may be in flight. Skip stale playback frames.
  private func load() async {
    guard open, !sources.isEmpty else { return }
    var previous: Int64?
    while !Task.isCancelled {
      let at = store.currentFrame
      if at != previous {
        let angles: [[String: Any]] = sources.map {
          ["assetId": $0, "frame": at + (offsets[$0] ?? 0)]
        }
        let results: [String: String] = await withCheckedContinuation { continuation in
          store.motionRequest(["action": "cameraGrid", "angles": angles]) { r in
            continuation.resume(returning: r["images"] as? [String: String] ?? [:])
          }
        }
        guard !Task.isCancelled else { return }
        images = results.compactMapValues { s in
          guard let data = Data(base64Encoded: s) else { return nil }
          return NSImage(data: data)
        }
        previous = at
        loaded = at
      }
      try? await Task.sleep(for: .milliseconds(50))
    }
  }
  private func select(_ id: String) {
    guard !(NSApp.keyWindow?.firstResponder is NSText) else { return }
    let item = choice(id)
    if active, let last = choices.last {
      guard last.id != id, item.at >= last.at, choices.count < 500 else { return }
      if last.at == item.at { choices.removeLast() }
      choices.append(item)
    } else if let out = store.outFrame {
      var fields = item.fields
      fields["videoTrack"] = target
      fields["end"] = out + 1
      store.editAction("angleCut", fields)
    }
  }
  private func stop() {
    guard active, let last = choices.last else { return }
    end = max(last.at, min(store.currentFrame, store.outFrame ?? store.currentFrame)) + 1
    if store.playing { store.stopTransport() }
  }
  @ViewBuilder private func tile(_ i: Int, _ id: String) -> some View {
    VStack {
      if let image = images[id] {
        Image(nsImage: image).resizable().scaledToFit().frame(maxHeight: 110)
          .border(choices.last?.id == id ? Color.mint : Color.clear, width: 2)
      } else {
        Text(loaded == nil ? "Loading…" : "Outside take or offline")
      }
      HStack {
        Text("Offset")
        TextField(
          "Frames",
          value: Binding(
            get: { offsets[id] ?? 0 }, set: { offsets[id] = min(10_000_000, max(-10_000_000, $0)) }),
          format: .number
        )
        .disabled(!choices.isEmpty)
      }
      let enabled =
        active
        || (end == nil && loaded == store.currentFrame
          && (store.outFrame ?? -1) >= store.currentFrame)
      let button = Button("\(i+1) · " + (store.project?.assets[id]?.name ?? id)) { select(id) }
        .lineLimit(1).disabled(
          !enabled || images[id] == nil || target.isEmpty || choice(id).sourceIn < 0)
      if armed || active {
        button.keyboardShortcut(KeyEquivalent(Character(String(i + 1))), modifiers: [])
      } else {
        button
      }
    }
  }
  @ViewBuilder private var passControls: some View {
    if let first = choices.first {
      Text("\(choices.count) shots · \(active ? "Switch with 1–4" : "Ready to apply")")
      HStack {
        if let end {
          Button("Apply switches") {
            store.editAction(
              "angleTake",
              ["videoTrack": target, "at": first.at, "end": end, "switches": choices.map(\.fields)]
            ) { report in
              if let warnings = report["warnings"] as? [String], !warnings.isEmpty {
                store.statusMessage = warnings.joined(separator: " ")
              }
            }
          }
        } else {
          Button("Stop pass") { stop() }
        }
        Button("Discard") {
          stop()
          choices = []
          end = nil
        }
      }
      if end != nil {
        DisclosureGroup("Review switches") {
          Text("Change a camera without moving the cut. If a take ends early, the existing picture or gap stays in place until the next switch.")
          ForEach(choices, id: \.at) { shot in
            Picker("Frame \(shot.at)", selection: Binding(
              get: { shot.id },
              set: { id in
                guard let index = choices.firstIndex(where: { $0.at == shot.at }) else { return }
                let sourceIn = shot.at + (offsets[id] ?? 0)
                guard sourceIn >= 0 else { return }
                choices[index] = Switch(at: shot.at, id: id, sourceIn: sourceIn)
              })) {
                ForEach(sources, id: \.self) { id in
                  Text(store.project?.assets[id]?.name ?? id).tag(id)
                    .disabled(shot.at + (offsets[id] ?? 0) < 0)
                }
              }
          }
        }
      }
    } else if sources.count >= 2, let id = sources.first {
      Button("Record switches from camera 1") {
        choices = [choice(id)]
        store.togglePlayPause()
      }.disabled(
        store.playing || loaded != store.currentFrame || images[id] == nil || target.isEmpty
          || store.currentFrame >= store.totalFrames
          || (store.outFrame ?? Int64.max) <= store.currentFrame)
    }
  }
  var body: some View {
    DisclosureGroup("Camera switching", isExpanded: $open) {
      if open {
        Text(
          "Record a pass during playback, or mark Out and choose a single angle. Sound stays in place."
        )
        passControls
        Toggle("Enable 1–4 for camera cuts", isOn: $armed)
        LazyVGrid(columns: [GridItem(.flexible()), GridItem(.flexible())]) {
          ForEach(sources.indices, id: \.self) { i in tile(i, sources[i]) }
        }
      }
    }
    .helpDisclosure("camera-grid", expanded: $open)
    .task(id: String(open) + setup) { await load() }
    .onChange(of: setup) { _, _ in
      stop()
      choices = []
      end = nil
      images = [:]
      loaded = nil
    }
    .onChange(of: store.currentFrame) { _, value in
      if let out = store.outFrame, value >= out { stop() }
    }
    .onChange(of: store.playing) { _, value in if !value { stop() } }
    .onChange(of: open) { _, value in if !value { stop() } }
  }
}
