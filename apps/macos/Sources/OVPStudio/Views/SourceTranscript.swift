import SwiftUI
import UniformTypeIdentifiers

struct SourceTranscript: View {
  @Bindable var store: StudioStore
  @Bindable var viewer: SourceViewer
  @State private var contents = ""
  @State private var keepTimecodes = false
  @State private var format = ""
  @State private var query = ""
  @State private var message = ""
  @State private var matches = [[String: Any]]()
  @State private var searchID = UUID()
  private func clearResults() {
    searchID = UUID()
    matches = []
    message = ""
  }

  private func read() {
    let panel = NSOpenPanel()
    panel.allowedContentTypes = CaptionsPanel.subtitleTypes
    guard panel.runModal() == .OK, let url = panel.url else { return }
    contents = ""
    clearResults()
    do {
      guard (try url.resourceValues(forKeys: [.fileSizeKey]).fileSize ?? Int.max) <= 4_194_304
      else {
        message = "Choose a file under 4 MB."
        return
      }
      contents = try String(contentsOf: url, encoding: .utf8)
      format = url.pathExtension.lowercased()
      message = url.lastPathComponent
    } catch { message = error.localizedDescription }
  }
  var body: some View {
    HelpDisclosure("Find a line in this take", "source-text") {
      VStack(alignment: .leading) {
        Button("Open source captions…") { read() }
        if ["scc", "mcc"].contains(format) {
          Toggle("Keep timecodes", isOn: $keepTimecodes)
            .onChange(of: keepTimecodes) { clearResults() }
        }
        Text("Use SRT, WebVTT, TTML, SCC or MCC. Choose a result to mark the matching cues.").foregroundStyle(
          .secondary)
        HStack {
          TextField("Find dialogue", text: $query)
            .onChange(of: query) { clearResults() }
          Button("Find") {
            guard let id = viewer.asset else { return }
            clearResults()
            let requestID = searchID
            store.editAction("transcriptSearch", ["assetId": id, "text": contents, "format": format, "keepTimecodes": keepTimecodes, "query": query])
            { r in
              guard requestID == searchID, viewer.asset == id else { return }
              matches = r["matches"] as? [[String: Any]] ?? []
              message = "\(r["total"] as? Int ?? 0) matching ranges" + CaptionsPanel.conversionNotes(r)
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
