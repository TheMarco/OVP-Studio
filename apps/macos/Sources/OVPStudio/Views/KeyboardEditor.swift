import SwiftUI
import UniformTypeIdentifiers

struct KeyboardEditor: View {
  private static let commands = [
    ("j", "Play backward"), ("k", "Stop"), ("l", "Play forward"), ("i", "Mark in"),
    ("o", "Mark out"), ("s", "Snap"), ("b", "Split at playhead"), ("f", "Match frame"),
    ("m", "Marker"), ("v", "Select"), ("t", "Trim"), ("c", "Razor"), ("y", "Slip"),
  ]
  @State var keys: [String: String]
  @State private var search = ""
  @State private var status = "Use one letter per command. Save to apply."
  private func validate(_ layout: [String: String]) -> Bool {
    guard Set(layout.keys).isSubset(of: Set(Self.commands.map { $0.0 })) else {
      status = "Choose an OVP keyboard preset."
      return false
    }
    var used = [String: String]()
    for (id, name) in Self.commands {
      let key = layout[id] ?? id
      guard key.utf8.count == 1, let c = key.utf8.first, (97...122).contains(c) else {
        status = "Use a single letter from A to Z for \(name)."
        return false
      }
      if let other = used[key] {
        status = "\(key.uppercased()) is assigned to both \(other) and \(name)."
        return false
      }
      used[key] = name
    }
    return true
  }
  private func save() {
    guard validate(keys) else { return }
    UserDefaults.standard.set(keys, forKey: EditShortcuts.storageKey)
    status = "Shortcuts saved"
  }
  private func load() {
    let panel = NSOpenPanel()
    panel.allowedContentTypes = [.json]
    guard panel.runModal() == .OK, let url = panel.url else { return }
    do {
      guard (try url.resourceValues(forKeys: [.fileSizeKey]).fileSize ?? Int.max) <= 8192 else {
        status = "Choose a small OVP keyboard preset."
        return
      }
      let imported = try JSONDecoder().decode([String: String].self, from: Data(contentsOf: url))
      guard validate(imported) else { return }
      keys = imported
      status = "Review the preset and save to apply."
    } catch { status = error.localizedDescription }
  }
  private func export() {
    guard validate(keys) else { return }
    let panel = NSSavePanel()
    panel.allowedContentTypes = [.json]
    panel.nameFieldStringValue = "Studio keys.json"
    guard panel.runModal() == .OK, let url = panel.url else { return }
    do { try JSONEncoder().encode(keys).write(to: url, options: .atomic) } catch {
      status = error.localizedDescription
    }
  }
  var body: some View {
    VStack(alignment: .leading) {
      TextField("Find a command or key", text: $search)
      ScrollView {
        VStack {
          ForEach(Self.commands, id: \.0) { id, name in
            if search.isEmpty
              || (name + " " + (keys[id] ?? id)).localizedCaseInsensitiveContains(search)
            {
              HStack {
                Text(name)
                Spacer()
                TextField(
                  name,
                  text: Binding(
                    get: { (keys[id] ?? id).uppercased() }, set: { keys[id] = $0.lowercased() })
                )
                .frame(width: 56)
              }
            }
          }
        }.padding(6)
      }
      Text(status).font(.callout).fixedSize(horizontal: false, vertical: true)
      HStack {
        Button("Save") { save() }
        Button("Defaults") {
          keys = [:]
          save()
        }
        Button("Import…") { load() }
        Button("Export…") { export() }
      }
    }.frame(width: 396, height: 420)
  }
}
