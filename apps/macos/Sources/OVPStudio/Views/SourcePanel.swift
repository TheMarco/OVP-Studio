import AppKit
import SwiftUI

extension AssetModel {
  var libraryInfo: [String: AnyCodable] {
    if case .object(let fields) = extensions?["ovp.library"] { return fields }
    return [:]
  }
  var bin: String { libraryInfo["bin"]?.stringValue ?? "" }
  var tags: String { libraryInfo["tags"]?.stringValue ?? "" }
  var favorites: [SavedSelect] {
    guard case .array(let ranges) = libraryInfo["favorites"] else { return [] }
    return ranges.compactMap { raw in
      guard let d = try? JSONEncoder().encode(raw) else { return nil }
      return try? JSONDecoder().decode(SavedSelect.self, from: d)
    }
  }
}
struct SavedSelect: Decodable {
  let label: String
  let start: WireRational
  let end: WireRational
}

/// A source playhead belongs to a project tab. It does not move program time.
@MainActor @Observable final class SourceViewer {
  var asset: String?
  var image: NSImage?
  var frame: Int64 = 0
  // Zero means the first preview has not given us an upper bound yet.
  var length: Int64 = 0
  var lower: Int64 = 0
  var upper: Int64 = 0
  var media = "both"
  var videoTrack = ""
  var audioTrack = ""
  var bin = ""
  var tags = ""
  var favorite = ""
  var query = ""
  var filter = "All"
  var playing = 0
  var pending = false
  var message = ""
  var previewEdits = false
  var keyCopy: [String: Any] = [:]
  var copied: [String] = []
  var copyRevision: Int64 = 0
  private var sound: NSSound?
  private var generation = 0
  private var request = 0

  func stop() {
    request += 1
    playing = 0
    sound?.stop()
    sound = nil
  }
  func close() {
    generation += 1
    stop()
    pending = false
    asset = nil
    image = nil
  }
  func open(_ id: String, at: Int64 = 0, store: StudioStore) {
    guard let a = store.project?.assets[id], let seq = store.sequence else { return }
    store.stopTransport()
    store.showLeftSidebar = true
    store.activeSidebarTab = .media
    if asset == id {
      // Match Frame seeks within the open source, including during a decode.
      stop()
      if frame != max(0, at) || !message.isEmpty || length == 0 {
        message = ""
        seek(at, store)
      }
      return
    }
    close()
    asset = id
    bin = a.bin
    tags = a.tags
    favorite = ""
    message = ""
    let video = a.streams.values.contains { $0.kind != "audio" }
    let audio = a.streams.values.contains { $0.kind == "audio" }
    media = video && audio ? "both" : video ? "video" : "audio"
    videoTrack =
      seq.trackOrder.first { seq.tracks[$0]?.kind == "video" && seq.tracks[$0]?.locked == false }
      ?? ""
    audioTrack =
      seq.trackOrder.first { seq.tracks[$0]?.kind == "audio" && seq.tracks[$0]?.locked == false }
      ?? ""
    frame = max(0, at)
    lower = 0
    upper = 0
    length = 0
    refresh(store)
  }
  func refresh(_ store: StudioStore) {
    guard let id = asset, !pending else { return }
    pending = true
    let key = generation
    let wanted = frame
    store.motionRequest(["action": "sourcePreview", "assetId": id, "frame": wanted]) {
      [weak self, weak store] r in
      guard let self, let store, self.generation == key else { return }
      self.pending = false
      if let failure = r["error"] as? String {
        self.stop()
        self.message = failure
        return
      }
      self.length = max(1, r["length"] as? Int64 ?? 1)
      self.lower = min(self.lower, self.length - 1)
      self.upper = self.upper == 0 ? self.length : min(self.upper, self.length)
      self.frame = min(self.frame, self.length - 1)
      if let png = r["png"] as? String, let bytes = Data(base64Encoded: png) {
        self.image = NSImage(data: bytes)
      }
      if self.frame != min(wanted, self.length - 1) { self.refresh(store) }
    }
  }
  func seek(_ f: Int64, _ store: StudioStore) {
    frame = length > 0 ? min(length - 1, max(0, f)) : max(0, f)
    refresh(store)
  }
  func listen(_ store: StudioStore) {
    guard let id = asset else { return }
    stop()
    let key = generation
    request += 1
    let token = request
    store.motionRequest(["action": "sourcePreview", "assetId": id, "frame": frame, "listen": true])
    { [weak self] r in
      guard let self, self.generation == key, self.request == token else { return }
      guard let wav = r["wav"] as? String, let data = Data(base64Encoded: wav) else {
        self.message = r["error"] as? String ?? "No audio"
        return
      }
      self.sound = NSSound(data: data)
      self.sound?.play()
    }
  }
  func auditionVoice(_ store: StudioStore, id: String, clean: Bool) {
    stop()
    let token = request
    store.motionRequest([
      "action": "voicePreview", "clipId": id, "at": store.currentFrame, "clean": clean,
    ]) { [weak self] response in
      guard let self, self.request == token, store.selectedClipId == id else { return }
      guard let wav = response["wav"] as? String, let data = Data(base64Encoded: wav) else {
        store.errorMessage = response["error"] as? String ?? "Missing audio preview"
        return
      }
      self.sound = NSSound(data: data)
      self.sound?.play()
    }
  }
  func play(_ direction: Int, store: StudioStore) {
    stop()
    guard length > 0, direction != 0, let fps = store.sequence?.fps.seconds, fps > 0 else { return }
    let key = generation
    let token = request
    let start = frame
    playing = direction
    Task { @MainActor [weak store, weak self] in
      let began = Date()
      while let self, let store, self.generation == key, self.playing == direction {
        try? await Task.sleep(for: .milliseconds(80))
        guard self.generation == key, self.request == token, self.playing == direction else {
          return
        }
        let f = start + Int64(Date().timeIntervalSince(began) * fps) * Int64(direction)
        self.seek(f, store)
        if f < 0 || f >= self.length {
          self.stop()
          return
        }
      }
    }
  }
  func key(_ key: String, store: StudioStore) -> Bool {
    guard asset != nil, store.activeSidebarTab == .media, store.showLeftSidebar else {
      return false
    }
    switch key {
    case "arrowleft": stop(); seek(frame - 1, store)
    case "arrowright": stop(); seek(frame + 1, store)
    case "i":
      lower = frame
      if upper > 0 { upper = max(upper, frame + 1) }
    case "o":
      upper = frame + 1
      lower = min(lower, frame)
    case "j": play(-1, store: store)
    case "k": stop()
    case "l": play(1, store: store)
    case " ": play(playing == 0 ? 1 : 0, store: store)
    case ",": place("insert", store)
    case ".": place("overwrite", store)
    default: return false
    }
    return true
  }
  func place(_ mode: String, _ store: StudioStore) {
    guard let id = asset, length > 0, upper > lower else { return }
    stop()
    store.editAction(
      "sourceEdit",
      [
        "mode": mode, "assetId": id, "at": store.currentFrame, "sourceIn": lower,
        "sourceOut": upper, "media": media, "videoTrack": videoTrack, "audioTrack": audioTrack,
      ])
  }
  func organize(_ store: StudioStore, remove: String? = nil) {
    guard let asset else { return }
    var args: [String: Any] = [
      "assetId": asset, "bin": bin, "tags": tags, "sourceIn": lower, "sourceOut": upper,
    ]
    if let remove { args["removeFavorite"] = remove } else { args["favorite"] = favorite }
    store.editAction("organize", args)
    favorite = ""
  }
}

extension StudioStore {
  func editAction(
    _ action: String, _ fields: [String: Any] = [:], completed: (([String: Any]) -> Void)? = nil
  ) {
    var body = fields
    body["action"] = action
    if sourceViewer.previewEdits
      && ["sourceEdit", "pasteAttributes", "slip", "roll", "slide", "closeGap", "transition"]
        .contains(action)
    {
      body["previewEdit"] = true
    }
    if body["clipId"] == nil, let id = selectedClipId { body["clipId"] = id }
    if body["at"] == nil { body["at"] = currentFrame }
    if body["linked"] == nil { body["linked"] = linkSelectionEnabled }
    motionRequest(body) { [weak self] r in
      guard let self else { return }
      if let error = r["error"] as? String {
        self.errorMessage = error
        if action == "detectScenes", fields["apply"] != nil { completed?(r) }
        return
      }
      if let id = r["assetId"] as? String, action == "matchFrame" {
        self.sourceViewer.open(id, at: r["frame"] as? Int64 ?? 0, store: self)
      }
      if r["applied"] as? Bool == true {
        self.statusMessage = "Applied to " + CutName.display(self.activeBranch)
      }
      completed?(r)
    }
  }
  func duplicateSelection() {
    let ids = allSelectedClipIds()
    guard !ids.isEmpty else { return }
    editAction("duplicate", ["clipIds": ids])
  }
  func copyClips() {
    sourceViewer.copied = allSelectedClipIds()
    sourceViewer.copyRevision = project?.revision ?? 0
    statusMessage = "Copied \(sourceViewer.copied.count) selected clips"
  }
  func pasteClips() {
    guard !sourceViewer.copied.isEmpty else { return }
    editAction(
      "pasteClips", ["clipIds": sourceViewer.copied, "copyRevision": sourceViewer.copyRevision])
  }
  func markNote() {
    let alert = NSAlert()
    let existing = (sequence?.markers ?? [:]).sorted { $0.key < $1.key }.first {
      !$0.key.hasPrefix("music_") && $0.value.frame == currentFrame
    }
    alert.messageText = existing == nil ? "Add marker" : "Edit marker"
    let input = NSTextField(frame: NSRect(x: 0, y: 0, width: 300, height: 24))
    input.placeholderString = "Marker name"
    input.stringValue = existing?.value.label ?? ""
    alert.accessoryView = input
    alert.addButton(withTitle: existing == nil ? "Add" : "Update")
    alert.addButton(withTitle: "Cancel")
    alert.window.initialFirstResponder = input
    if alert.runModal() == .alertFirstButtonReturn {
      editAction(
        "marker",
        [
          "label": input.stringValue.isEmpty ? "Note" : input.stringValue,
          "markerId": existing?.key ?? "", "kind": existing?.value.kind ?? "note",
          "length": existing?.value.length ?? 0,
        ])
    }
  }
}

struct SourcePanel: View {
  @Bindable var store: StudioStore
  @Bindable var viewer: SourceViewer

  var body: some View {
    if let id = viewer.asset, let asset = store.project?.assets[id], let seq = store.sequence {
      ScrollView {
        VStack(alignment: .leading, spacing: 10) {
          Toggle("Preview edits before applying", isOn: $viewer.previewEdits).helpSpotlight("source-preview")
          HStack {
            Button {
              viewer.close()
            } label: {
              Label("Media", systemImage: "chevron.left")
            }.helpSpotlight("source")
            Text("SOURCE").tracking(1).foregroundStyle(StudioTheme.studioCyan)
            Spacer()
            Button("Match") { store.editAction("matchFrame") }.help("Match frame (F)")
          }
          Text(asset.name).fontWeight(.semibold).lineLimit(2)
          UsageList(store: store, asset: id).id("\(id)/\(store.activeBranch)/\(store.project?.revision ?? -1)").helpSpotlight("source-usage")
          if let image = viewer.image {
            Image(nsImage: image).resizable().scaledToFit().accessibilityLabel("Source preview")
          }
          if !viewer.message.isEmpty { Text(viewer.message).foregroundStyle(.orange) }
          if viewer.length > 0 {
            Text("Frame \(viewer.frame) of \(viewer.length) · \(viewer.upper-viewer.lower) selected")
              .monospacedDigit()
          } else {
            Text("Frame \(viewer.frame)").monospacedDigit()
          }
          Slider(
            value: Binding(
              get: { Double(viewer.frame) },
              set: {
                viewer.stop()
                viewer.seek(Int64($0), store)
              }), in: 0...Double(max(1, viewer.length - 1, viewer.frame)), step: 1
          )
          .disabled(viewer.length == 0)
          .accessibilityLabel("Source frame").helpSpotlight("source-frame")
          HStack {
            Button("−1") {
              viewer.stop()
              viewer.seek(viewer.frame - 1, store)
            }
            Button(viewer.playing != 0 ? "Pause" : "Play") { _ = viewer.key(" ", store: store) }
            Button("+1") {
              viewer.stop()
              viewer.seek(viewer.frame + 1, store)
            }
            if asset.streams.values.contains(where: { $0.kind == "audio" }) {
              Button("Listen 5s") { viewer.listen(store) }
            }
          }
          HStack {
            Button("In  \(viewer.lower)") { _ = viewer.key("i", store: store) }
            Button("Out  \(max(0,viewer.upper-1))") { _ = viewer.key("o", store: store) }
            Button("Reset") {
              viewer.lower = 0
              viewer.upper = viewer.length
            }
          }.helpSpotlight("source-marks")
          Text("I / O to mark · J / K / L to skim").foregroundStyle(.secondary)
          if asset.streams.values.contains(where: { $0.kind != "audio" }) {
            SimilarShots(store: store, viewer: viewer, id: id).id(id)
          }
          SourceTranscript(store: store, viewer: viewer).id(id)
          Divider()
          VStack(alignment: .leading, spacing: 8) {
            if asset.streams.values.contains(where: { $0.kind == "audio" })
              && asset.streams.values.contains(where: { $0.kind == "video" })
            {
              Picker("Use", selection: $viewer.media) {
                Text("Both").tag("both")
                Text("Picture").tag("video")
                Text("Sound").tag("audio")
              }.pickerStyle(.segmented)
            }
            if viewer.media != "audio" {
              lane("Picture", kind: "video", id: $viewer.videoTrack, seq: seq)
            }
            if viewer.media != "video" {
              lane("Sound", kind: "audio", id: $viewer.audioTrack, seq: seq)
            }
          }.helpSpotlight("source-lanes")
          Text("At frame \(store.currentFrame) in \(CutName.display(store.activeBranch))")
            .foregroundStyle(.secondary)
          HStack {
            Button("Insert") { viewer.place("insert", store) }.help(
              "Move later material on the target tracks (,)")
            Button("Overwrite") { viewer.place("overwrite", store) }.help(
              "Replace the target range in place (.)")
            Button("Replace") { viewer.place("replace", store) }.disabled(
              store.selectedClipId == nil
            ).help("Keep the selected clip’s duration and effects")
          }.disabled(viewer.length == 0 || viewer.upper <= viewer.lower).helpSpotlight("source-place")
          Divider()
          Text("Organize").fontWeight(.semibold)
          TextField("Bin", text: $viewer.bin).helpSpotlight("source-organize")
          TextField("Tags, separated by commas", text: $viewer.tags)
          TextField("Favorite range name (optional)", text: $viewer.favorite).helpSpotlight("source-favorite")
          Button(viewer.favorite.isEmpty ? "Save details" : "Save favorite range") {
            viewer.organize(store)
          }
          ForEach(asset.favorites, id: \.label) { r in
            HStack {
              Button {
                viewer.stop()
                viewer.lower = max(
                  0, min(viewer.length - 1, Int64((r.start.seconds * seq.fps.seconds).rounded())))
                viewer.upper = min(
                  viewer.length,
                  max(viewer.lower + 1, Int64((r.end.seconds * seq.fps.seconds).rounded())))
                viewer.seek(viewer.lower, store)
              } label: {
                Label(r.label, systemImage: "star.fill")
              }.disabled(viewer.length == 0)
              Spacer()
              Button {
                viewer.organize(store, remove: r.label)
              } label: {
                Image(systemName: "minus.circle")
              }.help("Remove favorite")
            }
          }
        }.controlSize(.small).font(.system(size: 11)).padding(10)
      }.helpViewport().onDisappear { viewer.stop() }
    }
  }
  private func lane(_ label: String, kind: String, id: Binding<String>, seq: SequenceModel)
    -> some View
  {
    Picker(label, selection: id) {
      Text("Choose track").tag("")
      ForEach(seq.trackOrder.filter { seq.tracks[$0]?.kind == kind }, id: \.self) { key in
        if let track = seq.tracks[key] {
          Text(track.name + (track.locked ? " (locked)" : "")).tag(key).disabled(track.locked)
        }
      }
    }
  }
}

struct EditorialPanel: View {
  @Bindable var store: StudioStore
  @State private var amount = 1
  @State private var label = ""
  @State private var markerKind = "note"
  @State private var query = ""
  @State private var editing: String?
  @State private var duration = 0
  @State private var category = "all"
  @State private var reference = ""
  @State private var message = ""
  @State private var cuts: [Int64] = []
  @State private var shotSensitivity = 0.55
  @State private var strength = 0.65
  @State private var targetLufs = -18.0
  @State private var maxGainDb = 9.0
  @State private var duck = 12.0
  @State private var attack = 80
  @State private var release = 320
  @State private var syncMethod = "waveform"
  @State private var remixLength = 720
  @State private var remixCheck = ""
  @State private var refClap = 0.0
  @State private var takeClap = 0.0
  @State private var envelope = [KeyframeEntry]()
  private var ducking: [String: Any] {
    ["voiceId": reference, "reductionDb": duck, "attackMs": attack, "releaseMs": release]
  }
  private var notes: [(key: String, value: TimelineMarker)] {
    (store.sequence?.markers ?? [:]).filter {
      !$0.key.hasPrefix("music_")
        && (query.isEmpty || $0.value.label.localizedCaseInsensitiveContains(query))
    }.sorted { $0.value.frame < $1.value.frame }
  }
  var body: some View {
    ScrollView {
      VStack(alignment: .leading, spacing: 10) {
        Text("Timeline tools").fontWeight(.semibold)
        PreviewRangePanel(store: store)
          .id([store.projectDir, store.activeBranch, store.project?.mainSequenceId ?? ""])
        Toggle(
          "Preview edits before applying",
          isOn: Binding(
            get: { store.sourceViewer.previewEdits }, set: { store.sourceViewer.previewEdits = $0 })
        )
        if store.activeBranch != "main" {
          Text(
            store.originalAgentAccess
              ? "Agents can edit Original Cut." : "Original access paused. The draft’s agent can keep working here."
          ).foregroundStyle(.orange)
          Button("Show Original Cut") { _ = store.switchBranch("main") }
        }
        if let id = store.selectedClipId, let c = store.sequence?.clips[id] {
          Text(c.name).lineLimit(1).foregroundStyle(StudioTheme.studioCyan)
          HStack {
            Button("Group picture") {
              store.editAction("compound", ["clipIds": store.allSelectedClipIds()])
            }
            if c.source.kind == "sequence" { Button("Unpack") { store.editAction("unpack") } }
          }.helpSpotlight("group")
          if let child = c.source.sequenceId {
            GroupPanel(store: store, id: id, child: child).id(id + "/" + child)
          }
          HStack {
            Button("Copy") { store.copyClips() }
            Button("Paste") { store.pasteClips() }.disabled(store.sourceViewer.copied.isEmpty)
            Button("Duplicate") {
              store.duplicateSelection()
            }
          }.helpSpotlight("copy-clip")
          if let origin = store.sourceViewer.copied.first {
            HStack {
              Picker("Paste", selection: $category) {
                Text("All FX").tag("all")
                Text("Color").tag("color")
                Text("Motion").tag("transform")
                Text("Audio").tag("audio")
              }.labelsHidden()
              Button("Paste effects") {
                store.editAction(
                  "pasteAttributes",
                  [
                    "fromClipId": origin, "copyRevision": store.sourceViewer.copyRevision,
                    "category": category, "clipIds": store.allSelectedClipIds(), "linked": false,
                  ])
              }
            }.helpSpotlight("copy-effects")
          }
          Stepper("Adjustment  \(amount) frames", value: $amount, in: 1...240).helpSpotlight("edit-amount")
          // ForEach supplies its own row IDs, hiding the scroll targets.
          adjustment("Slip").helpSpotlight("edit-slip")
          adjustment("Roll").helpSpotlight("edit-roll")
          adjustment("Slide").helpSpotlight("edit-slide")
          HStack {
            Button("Close gap before") { store.editAction("closeGap") }.helpSpotlight("close-gap")
            Button("Match frame") { store.editAction("matchFrame") }
          }
          if store.sequence?.tracks[c.trackId]?.kind == "audio" {
            sound(id)
          } else if c.source.assetId != nil {
            picture
          }
        } else {
          Text("Select a timeline clip for trim and sound tools.").foregroundStyle(.secondary)
        }
        if !message.isEmpty { Text(message).foregroundStyle(.secondary) }
        Divider()
        HelpDisclosure("Batch proxies", "proxies") { ProxyBatchPanel(store: store) }
        CreativeTools(store: store)
        HelpDisclosure("Mixer and delivery", "mixer", reveals: ["still", "buses"]) {
          if let seq = store.sequence {
            ForEach(seq.trackOrder, id: \.self) { tid in
              if let t = seq.tracks[tid], let mix = t.mix {
                TrackChannel(store: store, tid: tid, track: t, gain: mix.gainDb, pan: mix.pan)
                  .id(tid + String(store.project?.revision ?? 0))
              }
            }
          }
          BusMixer(store: store)
          HStack {
            Button("Full mix WAV…") { store.printOutput("mix") }
            Button("Still PNG…") { store.printOutput("still") }.helpSpotlight("still")
          }
          Text("Mix and track files start at zero and run to the final picture boundary.")
            .foregroundStyle(.secondary)
        }
        HelpDisclosure("Record voiceover", "voiceover") { VoiceoverPanel(store: store) }
        markers
      }.padding(10).font(.system(size: 11)).controlSize(.small)
    }.helpViewport().onChange(of: store.selectedClipId) { _, _ in
      cuts = []
      message = ""
      reference = ""
    }.onChange(of: store.project?.revision) { _, _ in cuts = [] }
      .onChange(of: store.activeBranch) { _, _ in cuts = [] }
  }
  private func adjustment(_ action: String) -> some View {
    HStack {
      Text(action)
      Spacer()
      Button("−\(amount)") { store.editAction(action.lowercased(), ["delta": -amount]) }
      Button("+\(amount)") { store.editAction(action.lowercased(), ["delta": amount]) }
    }
  }

  @ViewBuilder private func sound(_ id: String) -> some View {
    Divider()
    Text("Sound").fontWeight(.semibold)
    HStack {
      Text("Audition 5s")
      Button("Original") { store.sourceViewer.auditionVoice(store, id: id, clean: false) }
      Button("Clean") { store.sourceViewer.auditionVoice(store, id: id, clean: true) }
      Button("Stop") { store.sourceViewer.stop() }
    }.helpSpotlight("clean")
    Button("Save cleaned voice WAV…") { store.printOutput("clean", id: id) }.helpSpotlight("clean-save")
    Text("Isolate this clip, cut below 80 Hz, match −16 LUFS and limit peaks to −1 dB.")
      .foregroundStyle(.secondary)
    if let clip = store.sequence?.clips[id], clip.source.assetId != nil {
      HelpDisclosure("Dynamic loudness", "level", reveals: ["level-check", "level-apply"]) {
        Text("Even out quiet and loud passages before your gain and fades. Up to 10 minutes per clip.")
          .foregroundStyle(.secondary)
        Text("Target \(Int(targetLufs)) LUFS")
        Slider(value: $targetLufs, in: -36 ... -10, step: 1).accessibilityLabel("Target LUFS")
        Text("Max gain \(Int(maxGainDb)) dB")
        Slider(value: $maxGainDb, in: 1...18, step: 1).accessibilityLabel("Maximum gain in dB")
        let hasLevel = clip.effects["ovp_level"] != nil
        HStack {
          Button("Check gain") {
            store.editAction("levelAudio", ["targetLufs": targetLufs, "maxGainDb": maxGainDb]) { r in
              if let lo = r["minDb"] as? Double, let hi = r["maxDb"] as? Double {
                message = String(format: "Gain %.1f to %.1f dB", lo, hi)
              }
            }
          }.helpSpotlight("level-check")
          Button(hasLevel ? "Update leveling" : "Apply leveling") {
            store.editAction("levelAudio", ["targetLufs": targetLufs, "maxGainDb": maxGainDb, "apply": true])
          }.helpSpotlight("level-apply")
        }
        if hasLevel {
          Button("Remove leveling") { store.editAction("levelAudio", ["remove": true, "apply": true]) }
        }
      }
    }
    HelpDisclosure("Fit music to length", "remix", reveals: ["remix-check", "remix-apply"]) {
      Text("Keep the intro and ending. Join similar beats with editable crossfades.")
        .foregroundStyle(.secondary)
      HStack {
        Text("Target frames")
        TextField("Frames", value: $remixLength, format: .number)
      }
      let key = "\(store.activeBranch)/\(store.project?.revision ?? 0)/\(id)/\(remixLength)"
      HStack {
        Button("Check fit") {
          remixCheck = ""
          store.editAction("remixMusic", ["length": remixLength]) { r in
            guard let frames = r["actualFrames"] as? Int, let joins = r["joins"] as? Int else { return }
            message = "\(frames) frames · \(joins) joins"
            if joins > 0 { remixCheck = key }
          }
        }.disabled(remixLength <= 0).helpSpotlight("remix-check")
        Button("Apply fit") {
          remixCheck = ""
          store.editAction("remixMusic", ["length": remixLength, "apply": true])
        }.disabled(remixCheck != key).helpSpotlight("remix-apply")
      }
    }
    Picker("Voice / reference", selection: $reference) {
      Text("Choose clip").tag("")
      if let s = store.sequence {
        ForEach(s.clips.keys.sorted(), id: \.self) { key in
          if let c = s.clips[key], s.tracks[c.trackId]?.kind == "audio", key != id {
            Text(c.name).tag(key)
          }
        }
      }
    }.helpSpotlight("reference")
    Picker("Sync by", selection: $syncMethod) {
      Text("Waveform").tag("waveform")
      Text("Timecode").tag("timecode")
    }.pickerStyle(.segmented).helpSpotlight("sync-method")
    HStack {
      Button("Check sync") {
        store.editAction("syncAudio", ["referenceId": reference, "method": syncMethod]) { r in
          let samples = (r["shiftSamples"] as? NSNumber)?.doubleValue ?? 0
          var summary = String(format: "Shift %+.1f ms", samples / 48)
          if let confidence = r["confidence"] as? NSNumber {
            summary += String(format: " · %.0f%% match", confidence.doubleValue * 100)
          }
          if let end = r["endResidualSamples"] as? NSNumber {
            summary += String(format: " · end %+.1f ms", end.doubleValue / 48)
          }
          message = ([summary] + (r["warnings"] as? [String] ?? [])).joined(separator: " · ")
        }
      }
      Button("Align") {
        store.editAction(
          "syncAudio", ["referenceId": reference, "method": syncMethod, "apply": true])
      }
    }.disabled(reference.isEmpty).helpSpotlight("sync-check")
    HelpDisclosure("Align by hand", "sync-hand") {
      Text("Enter the clap time from the start of each audio clip.")
      HStack {
        Text("Reference ms")
        TextField("Reference clap", value: $refClap, format: .number)
      }
      HStack {
        Text("Take ms")
        TextField("Take clap", value: $takeClap, format: .number)
      }
      Button("Align claps") {
        store.editAction(
          "syncAudio",
          [
            "referenceId": reference, "referenceClap": (refClap * 48).rounded(),
            "takeClap": (takeClap * 48).rounded(), "apply": true,
          ])
      }.disabled(reference.isEmpty)
    }
    HStack {
      Text("Attack ms")
      TextField("Attack", value: $attack, format: .number)
      Text("Release ms")
      TextField("Release", value: $release, format: .number)
    }
    Button("Preview gain curve") {
      var body = ducking
      body["apply"] = false
      store.editAction("duckMusic", body) { r in
        envelope = (r["curve"] as? [[String: Any]] ?? []).compactMap { row in
          guard let at = row["at"] as? Int64, let v = row["value"] as? Double else { return nil }
          return KeyframeEntry(at: at, value: v, toNext: "linear")
        }
      }
    }.disabled(reference.isEmpty)
      .onChange(of: "\(reference)/\(attack)/\(release)/\(duck)/\(store.project?.revision ?? -1)") {
        _, _ in envelope = []
      }.helpSpotlight("duck-preview")
    if envelope.count > 1 { CurvePreview(keys: envelope) }
    Slider(value: $duck, in: 1...24, step: 1).accessibilityLabel("Music reduction in dB").helpSpotlight("duck-amount")
    Button("Duck music by \(Int(duck)) dB") {
      store.editAction("duckMusic", ducking)
    }.disabled(reference.isEmpty).helpSpotlight("duck-apply")
  }
  @ViewBuilder private var picture: some View {
    Divider()
    Text("Retimed frames").fontWeight(.semibold)
    HStack {
      Button("Sample") { store.editAction("interpolation", ["mode": "sample"]) }
      Button("Blend") { store.editAction("interpolation", ["mode": "blend"]) }
      Button("Optical flow") { store.editAction("interpolation", ["mode": "flow"]) }.help(
        "Estimate motion between frames on the CPU. Inspect fast motion and occlusions.")
    }.helpSpotlight("retime")
    Text("Shot detection").fontWeight(.semibold)
    Slider(value: $shotSensitivity, in: 0...1).accessibilityLabel("Cut sensitivity").onChange(
      of: shotSensitivity
    ) { _, _ in cuts = [] }.helpSpotlight("scenes")
    Button("Detect scenes") {
      let id = store.selectedClipId
      let sensitivity = shotSensitivity
      store.editAction("detectScenes", ["sensitivity": sensitivity]) { r in
        guard store.selectedClipId == id, shotSensitivity == sensitivity else { return }
        cuts = r["cuts"] as? [Int64] ?? []
        let warnings = r["warnings"] as? [String] ?? []
        message = (["\(cuts.count) possible cuts"] + warnings).joined(separator: " · ")
      }
    }.helpSpotlight("scenes-find")
    if !cuts.isEmpty {
      SceneDecisions(store: store, cuts: cuts, sensitivity: shotSensitivity)
        .id(cuts)
    }
    Slider(value: $strength, in: 0...1).accessibilityLabel("Stabilization strength").helpSpotlight("stabilize")
    Button("Stabilize at \(Int(strength*100))%") {
      store.editAction("stabilize", ["strength": strength]) { r in
        message = "Crop \(r["cropPercent"] ?? "–")%"
      }
    }.helpSpotlight("stabilize-apply")
  }
  @ViewBuilder private var markers: some View {
    Text("Markers").fontWeight(.semibold)
    TextField("Marker name", text: $label).helpSpotlight("marker")
    Picker("Kind", selection: $markerKind) {
      Text("Note").tag("note")
      Text("Scene").tag("scene")
      Text("Chapter").tag("chapter")
    }.pickerStyle(.segmented).helpSpotlight("marker-kind")
    Stepper("Length \(duration) frames", value: $duration, in: 0...100000)
    HStack {
      Button(editing == nil ? "Add at playhead" : "Update at playhead") {
        store.editAction(
          "marker",
          ["label": label, "kind": markerKind, "length": duration, "markerId": editing ?? ""])
        label = ""
        editing = nil
        duration = 0
      }.disabled(label.isEmpty)
      if editing != nil {
        Button("Cancel") {
          editing = nil
          label = ""
        }
      }
    }.helpSpotlight("marker-save", alignment: 0.34)
    TextField("Find markers", text: $query).helpSpotlight("marker-search")
    HStack {
      Button("Previous") {
        if let frame = notes.last(where: { $0.value.frame < store.currentFrame })?.value.frame {
          store.seek(to: frame)
        }
      }
      Button("Next") {
        if let frame = notes.first(where: { $0.value.frame > store.currentFrame })?.value.frame {
          store.seek(to: frame)
        }
      }
    }
    ForEach(notes, id: \.key) { id, m in
      HStack {
        Button("\(m.frame) · \(m.label)") { store.seek(to: m.frame) }.lineLimit(1)
        Spacer()
        Button(m.label.hasPrefix("[resolved] ") ? "Reopen" : "Resolve") {
          store.editAction(
            "resolveNote", ["markerId": id, "resolved": !m.label.hasPrefix("[resolved] ")])
        }
        Button("Edit") {
          store.seek(to: m.frame)
          editing = id
          label = m.label
          duration = m.length ?? 0
          markerKind = m.kind ?? "note"
        }
        Button {
          store.editAction("marker", ["markerId": id, "remove": true])
          if editing == id {
            editing = nil
            label = ""
          }
        } label: {
          Image(systemName: "trash")
        }.help("Delete marker")
      }
    }
  }
}

private struct TrackChannel: View {
  @Bindable var store: StudioStore
  let tid: String
  let track: TrackModel
  @State var gain: Double
  @State var pan: Double
  var body: some View {
    VStack(alignment: .leading) {
      HStack {
        Text(track.name).bold()
        Spacer()
        Button(track.enabled ? "Mute" : "Unmute") {
          store.editAction("mixTrack", ["trackId": tid, "enabled": !track.enabled])
        }
        Button("Solo") { store.editAction("mixTrack", ["trackId": tid, "solo": true]) }
          .help("Mute other tracks. Undo to restore the previous mix.")
        Button("WAV…") { store.printOutput("track", id: tid) }
      }
      HStack {
        Text(String(format: "%.1f dB", gain)).monospacedDigit()
        Slider(value: $gain, in: -96...24, step: 0.5) { changed in
          if !changed { store.editAction("mixTrack", ["trackId": tid, "gainDb": gain]) }
        }.accessibilityLabel("Track gain")
      }
      HStack {
        Text(String(format: "Pan %+.2f", pan)).monospacedDigit()
        Slider(value: $pan, in: -1...1, step: 0.05) { changed in
          if !changed { store.editAction("mixTrack", ["trackId": tid, "pan": pan]) }
        }.accessibilityLabel("Track pan")
      }
    }
  }
}

private struct SceneDecisions: View {
  @Bindable var store: StudioStore
  let cuts: [Int64]
  let sensitivity: Double
  @State private var decisions: [Int64: String] = [:]
  @State private var applying = false
  private let actions = ["Skip", "Mark", "Split"]

  var body: some View {
    let splits = cuts.filter { decisions[$0] == "Split" }
    let markers = cuts.filter { decisions[$0] == "Mark" }
    let count = splits.count + markers.count
    VStack(alignment: .leading) {
      HStack {
        Text("Set all")
        ForEach(actions, id: \.self) { action in
          Button(action) {
            decisions = Dictionary(uniqueKeysWithValues: cuts.map { ($0, action) })
          }
        }
      }
      ScrollView {
        LazyVStack {
          ForEach(cuts, id: \.self) { frame in
            HStack {
              Button("Frame \(frame)") { store.seek(to: frame) }
              Spacer()
              Picker(
                "Frame \(frame)",
                selection: Binding(
                  get: { decisions[frame] ?? "Skip" }, set: { decisions[frame] = $0 }
                )
              ) {
                ForEach(actions, id: \.self) { Text($0).tag($0) }
              }.labelsHidden().pickerStyle(.segmented).frame(maxWidth: 165)
            }
          }
        }
      }.frame(height: min(164, CGFloat(cuts.count) * 29))
      if count > 450 { Text("Choose up to 450 boundaries.") }
      Button("Apply \(splits.count) splits and \(markers.count) markers") {
        applying = true
        store.editAction(
          "detectScenes",
          [
            "sensitivity": sensitivity, "apply": "review", "splitFrames": splits,
            "markerFrames": markers,
          ]
        ) { _ in applying = false }
      }.disabled(count == 0 || count > 450)
    }.disabled(applying)
  }
}

private struct SimilarShots: View {
  @Bindable var store: StudioStore
  @Bindable var viewer: SourceViewer
  let id: String
  private struct Match: Decodable {
    let assetId: String
    let frame: Int64
    let score: Double
  }
  @State private var results = [Match]()
  @State private var searching = false
  @State private var message = ""
  var body: some View {
    HelpDisclosure("Find similar shots", "source-similar") {
      Text("Compare colors and layout across your sources. Select a match to see the frame.")
      Button(searching ? "Comparing…" : "Compare frame \(viewer.frame)") {
        viewer.stop()
        searching = true
        results = []
        store.motionRequest([
          "action": "visualSearch", "assetId": id, "frame": viewer.frame, "samples": 5,
        ]) { r in
          searching = false
          guard let rows = r["matches"] as? [[String: Any]],
            let data = try? JSONSerialization.data(withJSONObject: rows),
            let matches = try? JSONDecoder().decode([Match].self, from: data)
          else {
            message = r["error"] as? String ?? "Search failed"
            return
          }
          results = matches
          message = "Compared \(r["scanned"] ?? 0) takes"
          if let notes = r["warnings"] as? [String], let first = notes.first {
            message += " · " + first
          }
        }
      }.disabled(searching)
      if !message.isEmpty { Text(message).foregroundStyle(.secondary) }
      ForEach(results, id: \.assetId) { entry in
        let name = store.project?.assets[entry.assetId]?.name ?? entry.assetId
        Button("\(Int((100*entry.score).rounded()))% · \(name) · f\(entry.frame)") {
          viewer.open(entry.assetId, at: entry.frame, store: store)
        }.lineLimit(1)
      }
    }
    .onChange(of: store.project?.revision) { _, _ in
      results = []
      message = ""
    }
  }
}


private struct UsageList: View {
  @Bindable var store: StudioStore
  let asset: String
  @State private var uses: [Use]?

  private struct Use: Decodable {
    let branchId, sequenceName, trackName, clipId, clipName, role: String
    let main, enabled: Bool
    let start, end, revision: Int64
    let sourceStartSeconds, sourceEndSeconds: Double?
    var source: String {
      guard let a = sourceStartSeconds, let b = sourceEndSeconds else { return "" }
      return String(format: " · source %.3f–%.3f s", a, b)
    }
    var label: String {
      "\(CutName.display(branchId)) · \(sequenceName) · \(trackName) · \(clipName) · \(role) \(start)–\(end)" + source + (enabled ? "" : " · disabled")
    }
  }

  var body: some View {
    Button("Find clip usage") {
      store.editAction("clipUsage", ["assetId": asset]) { report in
        do {
          let data = try JSONSerialization.data(withJSONObject: report["uses"] ?? [])
          uses = try JSONDecoder().decode([Use].self, from: data)
        } catch { store.errorMessage = error.localizedDescription }
      }
    }
    if let uses {
      Text("\(uses.count) uses across accessible cuts · end frame excluded").foregroundStyle(.secondary)
      ForEach(uses.indices, id: \.self) { i in
        let item = uses[i]
        if item.main {
          Button(item.label) {
            store.sourceViewer.stop()
            if store.activeBranch != item.branchId && !store.switchBranch(item.branchId) { return }
            guard store.project?.revision == item.revision else {
              store.errorMessage = "The cut changed. Find clip usage again."
              return
            }
            if store.playing { store.stopTransport() }
            store.selectClip(item.clipId, extending: false)
            store.seek(to: item.start)
          }.buttonStyle(.link)
        } else {
          Text(item.label + " · nested sequence")
        }
      }
    }
  }
}
