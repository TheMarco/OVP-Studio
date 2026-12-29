import SwiftUI

struct FinishingTools: View {
  @Bindable var store: StudioStore
  @AppStorage("ovp.transitionLength") private var length = 12
  @State private var kind = "dissolve"
  @State private var follow = false
  @State private var format = "otio"
  @State private var report = ""
  @State private var checked: String?
  private var key: String { "\(store.activeBranch)/\(store.project?.revision ?? -1)/\(format)" }

  var body: some View {
    DisclosureGroup("Transitions") {
      VStack(alignment: .leading) {
        Picker("Mix", selection: $kind) {
          ForEach(["dissolve", "dip", "wipe", "push", "zoom"], id: \.self) { value in
            Text(value.capitalized).tag(value)
          }
        }
        Stepper("\(length) frames", value: $length, in: 2...600)
        Text("Needs \((length+1)/2) extra frames after this shot and \(length/2) before the next.")
          .foregroundStyle(.secondary)
        Button("Apply at end of shot") {
          store.editAction("transition", ["kind": kind, "length": length])
        }.disabled(store.selectedClipId == nil)
      }
    }
    DisclosureGroup("Portrait cut") {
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
    DisclosureGroup("Check interchange") {
      VStack(alignment: .leading) {
        Picker("Format", selection: $format) {
          ForEach(["otio", "fcpxml", "edl", "aaf"], id: \.self) { f in
            Text(f == "aaf" ? "AAF manifest" : f.uppercased()).tag(f)
          }
        }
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
        }
        if checked == key { Text(report).textSelection(.enabled) }
        Text(
          "Send a reference movie and a subtitle sidecar for effects and captions the receiving editor cannot preserve."
        ).foregroundStyle(.secondary)
      }
    }
  }
}
