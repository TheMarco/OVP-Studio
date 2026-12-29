import SwiftUI
import UniformTypeIdentifiers

struct SourceTranscript: View {
  @Bindable var store: StudioStore
  @Bindable var viewer: SourceViewer
  @State private var contents = ""
  @State private var query = ""
  @State private var message = ""
  @State private var matches = [[String: Any]]()
  private func read() {
    let panel = NSOpenPanel()
    panel.allowedContentTypes = ["srt", "vtt"].compactMap { UTType(filenameExtension: $0) }
    guard panel.runModal() == .OK, let url = panel.url else { return }
    contents = ""
    matches = []
    do {
      guard (try url.resourceValues(forKeys: [.fileSizeKey]).fileSize ?? Int.max) <= 4_194_304
      else {
        message = "Choose a file under 4 MB."
        return
      }
      contents = try String(contentsOf: url, encoding: .utf8)
      message = url.lastPathComponent
    } catch { message = error.localizedDescription }
  }
  var body: some View {
    DisclosureGroup("Find a line in this take") {
      VStack(alignment: .leading) {
        Button("Open source SRT or WebVTT…") { read() }
        Text("Choose a result to mark the whole cue without inserting it.").foregroundStyle(
          .secondary)
        HStack {
          TextField("Find dialogue", text: $query)
          Button("Find") {
            guard let id = viewer.asset else { return }
            store.editAction("transcriptSearch", ["assetId": id, "text": contents, "query": query])
            { r in
              matches = r["matches"] as? [[String: Any]] ?? []
              message = "\(r["total"] as? Int ?? 0) matching cues"
            }
          }.disabled(contents.isEmpty || query.isEmpty)
        }
        Text(message)
        ForEach(matches.indices, id: \.self) { i in
          let m = matches[i]
          if let text = m["text"] as? String, let start = m["sourceIn"] as? Int64,
            let end = m["sourceOut"] as? Int64
          {
            Button("f\(start) · " + text) {
              guard start < viewer.length else {
                message = "That line is beyond the end of this take."
                return
              }
              viewer.stop()
              viewer.lower = start
              viewer.upper = min(end, viewer.length)
              viewer.seek(start, store)
            }.buttonStyle(.link)
          }
        }
      }
    }
  }
}
