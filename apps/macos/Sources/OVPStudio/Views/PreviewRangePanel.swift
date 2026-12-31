import SwiftUI

struct PreviewRangePanel: View {
  @Bindable var store: StudioStore
  @State private var expanded = false
  @State private var report = [String: Any]()
  @State private var ticket = 0
  @State private var completed = 0
  @State private var error: String?

  private var running: Bool { report["state"] as? String == "rendering" }

  private func request(_ command: String) {
    ticket += 1
    let current = ticket
    var body: [String: Any] = ["action": "previewRange", "command": command]
    if command == "render", let start = store.inFrame, let out = store.outFrame {
      body["start"] = start
      body["end"] = out + 1
    }
    store.motionRequest(body) { result in
      guard ticket == current else { return }
      completed = current
      error = result["error"] as? String
      if result["state"] != nil { report = result }
    }
  }

  var body: some View {
    DisclosureGroup("Background preview", isExpanded: $expanded) {
      let start = store.inFrame
      let out = store.outFrame
      let marked = start != nil && out != nil && (start ?? 0) <= (out ?? 0)
      if marked, let start, let out {
        Text("Frames \(start)–\(out) · Only playback uses these frames.")
      } else {
        Text("Set In and Out in the timeline.").foregroundStyle(.secondary)
      }
      HStack {
        Button("Render preview") { request("render") }.disabled(!marked || running).helpSpotlight("preview-render")
        if running {
          Button("Cancel preview") { request("cancel") }
        } else if (report["ranges"] as? Int ?? 0) > 0 {
          Button("Clear previews") { request("clear") }
        }
      }
      if let state = report["state"] as? String, let first = report["start"] as? Int,
        let end = report["end"] as? Int, let ready = report["ready"] as? Int,
        let count = report["total"] as? Int, let bytes = report["bytes"] as? Int,
        let ranges = report["ranges"] as? Int
      {
        Text("Frames \(first)–\(end - 1) · \(ready)/\(count) ready · \(state)")
        if running { ProgressView(value: Double(ready), total: Double(count)) }
        Text("\(ranges) \(ranges == 1 ? "range" : "ranges") · \((bytes + 1048575) / 1048576) MiB reserved")
          .foregroundStyle(.secondary)
      }
      let hasOtherRanges = (report["otherRanges"] as? Int ?? 0) > 0
      if hasOtherRanges, let bytes = report["otherBytes"] as? Int {
        Text("Other cuts and sequences reserve \((bytes + 1048575) / 1048576) MiB.")
          .foregroundStyle(.secondary)
      }
      if !running && (hasOtherRanges || error != nil) {
        Button("Clear all project previews") { request("clearProject") }
      }
      if let error { Text(error).foregroundStyle(.orange) }
    }
    .helpDisclosure("preview", expanded: $expanded, reveals: ["preview-render"])
    .task(id: "\(expanded)/\(store.activeBranch)/\(store.project?.revision ?? -1)") {
      if expanded { request("status") }
    }
    .task(id: "\(expanded)/\(completed)/\(running)") {
      guard expanded, running, error == nil else { return }
      try? await Task.sleep(for: .milliseconds(750))
      if !Task.isCancelled && ticket == completed { request("status") }
    }
  }
}
