import SwiftUI

struct FinishingTools: View {
  @Bindable var store: StudioStore
  @AppStorage("ovp.transitionLength") private var length = 12
  @State private var kind = "dissolve"
  @State private var media = ""
  @State private var direction = "normal"
  @State private var softness = 10.0
  @State private var invert = false
  @State private var reverse = false

  private struct MaskInput: Identifiable {
    let asset: String
    let stream: String
    let name: String
    let video: Bool
    var id: String { asset + "/" + stream }
  }

  private var masks: [MaskInput] {
    guard let project = store.project else { return [] }
    var result: [MaskInput] = []
    for (id, asset) in project.assets {
      for (sid, stream) in asset.streams where stream.kind != "audio" {
        result.append(MaskInput(asset: id, stream: sid, name: asset.name, video: stream.kind == "video"))
      }
    }
    return result.sorted { $0.id < $1.id }
  }

  @ViewBuilder private var maskControls: some View {
    let options = masks
    Picker("Media", selection: $media) {
      Text("Choose a still or video…").tag("")
      ForEach(options) { m in Text("\(m.name) · \(m.stream)").tag(m.id) }
    }.onChange(of: media) { _, id in
      reverse = false
      softness = options.first { $0.id == id }?.video == true ? 100 : 10
    }
    if let mask = options.first(where: { $0.id == media }) {
      Text(mask.video ? "Video fits the full transition. White shows the incoming shot."
                      : "Dark areas reveal the incoming shot first.").foregroundStyle(.secondary)
      Text("Softness \(Int(softness))%")
      Slider(value: $softness, in: 0...100, step: 1).accessibilityLabel("Mask softness")
      Picker("Direction", selection: $direction) {
        Text("Original").tag("normal")
        Text("Flip horizontal").tag("mirrorX")
        Text("Flip vertical").tag("mirrorY")
        Text("Rotate 180°").tag("rotate180")
      }
      Toggle("Invert brightness", isOn: $invert)
      if mask.video { Toggle("Play backwards", isOn: $reverse) }
    }
  }
  @State private var follow = false
  @State private var format = "otio"
  @State private var report = ""
  @State private var checked: String?
  private var key: String { "\(store.activeBranch)/\(store.project?.revision ?? -1)/\(format)" }

  var body: some View {
    HelpDisclosure("Transitions", "transitions", reveals: ["transition-length", "transition-apply"]) {
      VStack(alignment: .leading) {
        Picker("Mix", selection: $kind) {
          ForEach(["dissolve", "dip", "wipe", "push", "zoom", "mask"], id: \.self) { value in
            Text(value.capitalized).tag(value)
          }
        }
        if kind == "mask" { maskControls }
        Stepper("\(length) frames", value: $length, in: 2...600).helpSpotlight("transition-length")
        Text("Needs \((length+1)/2) extra frames after this shot and \(length/2) before the next.")
          .foregroundStyle(.secondary)
        Button("Apply at end of shot") {
          var fields: [String: Any] = ["kind": kind, "length": length]
          if kind == "mask", let m = masks.first(where: { $0.id == media }) {
            fields["mask"] = ["assetId": m.asset, "streamId": m.stream, "direction": direction,
                              "softness": Int(softness), "invert": invert, "reverse": reverse && m.video] as [String: Any]
          }
          store.editAction("transition", fields)
        }.helpSpotlight("transition-apply").disabled(store.selectedClipId == nil || (kind == "mask" && !masks.contains { $0.id == media }))
      }
    }
    HelpDisclosure("Portrait cut", "portrait") {
      VStack(alignment: .leading) {
        Text(
          "Create a 1080 × 1920 alternate. Existing transforms stay editable. Check titles against safe guides."
        )
        Toggle("Follow faces with local Vision when available", isOn: $follow)
        if store.sequence?.tracks.values.contains(where: { $0.locked }) == true {
          Text("Unlock all tracks to change resolution.").foregroundStyle(.secondary)
        } else {
          Button(store.creatingPortrait ? "Creating portrait…" : "Create portrait alternate") {
            store.createPortraitAlternate(follow: follow) { issues in
              if !issues.isEmpty {
                let alert = NSAlert()
                alert.messageText = "Check \(issues.count) shots in the portrait cut"
                alert.informativeText = issues.prefix(12).joined(separator: "\n")
                alert.runModal()
              }
            }
          }
          .disabled(store.creatingPortrait)
        }
      }
    }
    HelpDisclosure("Check interchange", "interchange", reveals: ["interchange-format", "interchange-check"]) {
      VStack(alignment: .leading) {
        Picker("Format", selection: $format) {
          ForEach(["otio", "fcpxml", "edl", "aaf"], id: \.self) { f in
            Text(f == "aaf" ? "AAF manifest" : f.uppercased()).tag(f)
          }
        }.helpSpotlight("interchange-format")
        Button("Preview losses") {
          let requestKey = key
          store.editAction("interchangeCheck", ["format": format]) { r in
            let counts = (r["counts"] as? [String: Int]) ?? [:]
            let items = counts.keys.sorted().map { "\(counts[$0] ?? 0) × \($0)" }
            report =
              ([
                "\(r["clips"] as? Int ?? 0) clips · \(r["transitions"] as? Int ?? 0) transitions · \(r["issues"] as? Int ?? 0) issues"
              ] + items).joined(separator: "\n")
            checked = requestKey
          }
        }.helpSpotlight("interchange-check")
        if checked == key { Text(report).textSelection(.enabled) }
        Text(
          "Send a reference movie and a subtitle sidecar for effects and captions the receiving editor cannot preserve."
        ).foregroundStyle(.secondary)
      }
    }
  }
}
