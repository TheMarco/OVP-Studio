import SwiftUI

struct GroupPanel: View {
  @Bindable var store: StudioStore
  let id: String
  let child: String
  @State private var linked = false
  @State private var delta = 1
  private func title(_ part: String, _ value: String) {
    let dialog = NSAlert()
    dialog.messageText = "Edit title"
    let text = NSTextField(frame: NSRect(x: 0, y: 0, width: 300, height: 24))
    text.stringValue = value
    dialog.accessoryView = text
    dialog.addButton(withTitle: "Apply")
    dialog.addButton(withTitle: "Cancel")
    if dialog.runModal() == .alertFirstButtonReturn {
      store.editAction(
        "editCompound",
        ["clipId": id, "partId": part, "mode": "title", "text": text.stringValue, "linked": linked])
    }
  }
  var body: some View {
    if let project = store.project, let seq = project.sequences[child] {
      let count = project.sequences.values.reduce(0) { total, s in
        total + s.clips.values.filter { $0.source.sequenceId == child }.count
      }
      HelpDisclosure("\(store.sequence?.name ?? "Timeline") › \(seq.name)", "group-options") {
        VStack(alignment: .leading, spacing: 7) {
          if count > 1 {
            Button("Make this instance independent") {
              store.editAction("editCompound", ["clipId": id, "mode": "independent"])
            }
            Toggle("Edit all \(count) linked instances", isOn: $linked)
          }
          Text("Child edits keep the parent duration. Use Unpack to rearrange layers.")
          Stepper("Adjust \(delta) frames", value: $delta, in: -240...240)
          ForEach(seq.clips.keys.sorted { seq.clips[$0]!.start < seq.clips[$1]!.start }, id: \.self)
          { part in
            if let c = seq.clips[part] {
              Text("f\(c.start) · \(c.name)").lineLimit(1)
              HStack {
                Button(c.enabled ? "Hide" : "Show") {
                  store.editAction(
                    "editCompound",
                    [
                      "clipId": id, "partId": part, "mode": "enable", "enabled": !c.enabled,
                      "linked": linked,
                    ])
                }
                if let text = c.source.text {
                  Button("Edit title") { title(part, text) }
                } else {
                  ForEach(["slip", "roll", "slide"], id: \.self) { mode in
                    Button(mode.capitalized) {
                      store.editAction(
                        "editCompound",
                        [
                          "clipId": id, "partId": part, "mode": mode, "delta": delta,
                          "linked": linked,
                        ])
                    }.disabled(delta == 0)
                  }
                }
              }.disabled(count > 1 && !linked)
            }
          }
        }
      }
    }
  }
}
