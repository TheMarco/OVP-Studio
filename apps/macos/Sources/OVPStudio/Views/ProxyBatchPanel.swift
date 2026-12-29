import SwiftUI

struct ProxyBatchPanel: View {
  @Bindable var store: StudioStore
  @State private var hdOnly = false
  @State private var selected: Set<String> = []
  private struct Row: Identifiable {
    let id: String
    let name: String
    let detail: String
    let hd: Bool
  }

  private var rows: [Row] {
    guard let project = store.project else { return [] }
    var out: [Row] = []
    for (id, asset) in project.assets {
      let sizes = asset.streams.values.compactMap { s -> (Int, Int)? in
        guard s.kind == "video", let w = s.width, let h = s.height else { return nil }
        return (w, h)
      }
      guard !sizes.isEmpty else { continue }
      let w = sizes.map(\.0).max() ?? 0
      let h = sizes.map(\.1).max() ?? 0
      let hd = w >= 1920 || h >= 1080
      if hdOnly && !hd { continue }
      out.append(Row(id: id, name: asset.name, detail: "\(w)×\(h)", hd: hd))
    }
    return out.sorted { $0.name < $1.name }
  }

  private func status(of id: String) -> String {
    if store.proxyReadyByAsset[id] == true { return "Ready" }
    if store.generatingProxyAssets.contains(id) { return "Generating…" }
    if store.proxyFailures[id] != nil { return "Failed" }
    if store.pendingProxies.contains(where: { $0.id == id }) { return "Queued" }
    return "No proxy"
  }

  var body: some View {
    ScrollView {
      VStack(alignment: .leading, spacing: 12) {
        if !store.proxyMessage.isEmpty {
          Text(store.proxyMessage).textSelection(.enabled).foregroundStyle(StudioTheme.studioCyan)
        }
        if let error = store.errorMessage, !error.isEmpty {
          Text(error).foregroundStyle(.red).font(.system(size: 11))
        }
        GroupBox("Batch proxies") {
          VStack(alignment: .leading, spacing: 8) {
            Picker("Show", selection: $hdOnly) {
              Text("All media").tag(false)
              Text("1080p and up").tag(true)
            }.pickerStyle(.segmented)
            HStack {
              Button("Queue selected") { store.enqueueProxies(rows.filter { selected.contains($0.id) }.map(\.id)) }
                .disabled(selected.isEmpty)
              Button("Cancel remaining") { store.cancelPendingProxies() }
                .disabled(store.pendingProxies.isEmpty)
              if !store.pendingProxies.isEmpty || !store.generatingProxyAssets.isEmpty {
                ProgressView().controlSize(.small)
              }
            }
            Toggle(
              "Play back with proxies",
              isOn: Binding(
                get: { store.useProxies },
                set: { store.setProxyMode($0) }
              ))
            ForEach(rows) { row in
              HStack {
                Toggle(
                  row.name,
                  isOn: Binding(
                    get: { selected.contains(row.id) },
                    set: { on in
                      if on { selected.insert(row.id) } else { selected.remove(row.id) }
                    }
                  ))
                Text(row.detail).foregroundStyle(.secondary)
                Spacer()
                Text(status(of: row.id))
                  .foregroundStyle(store.proxyFailures[row.id] != nil ? .red : .secondary)
                if store.proxyFailures[row.id] != nil {
                  Button("Retry") {
                    store.generateProxy(assetId: row.id)
                  }
                }
              }
            }
            if rows.isEmpty {
              Text("No video media in this project.").foregroundStyle(.secondary)
            }
          }.padding(5)
        }
      }
      .controlSize(.small).font(.system(size: 11)).padding(10)
    }
    .frame(maxWidth: .infinity)
    .frame(minHeight: 220)

  }
}
