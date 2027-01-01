import SwiftUI
import UniformTypeIdentifiers

/// A merge or split can keep the same clip ID. Compare the actual loaded
/// fields so that unrelated revisions leave unsaved corrections intact.
struct CaptionDraft {
  private struct Cue: Equatable {
    let id, text, start, end: String
    init?(_ cue: [String: Any]) {
      guard let id = cue["clipId"] as? String, let text = cue["text"] as? String,
        let start = cue["start"] as? NSNumber, let end = cue["end"] as? NSNumber else { return nil }
      self.id = id
      self.text = text
      self.start = start.stringValue
      self.end = end.stringValue
    }
  }

  private var saved: Cue?
  var id: String? { saved?.id }
  var text = ""
  var start = ""
  var end = ""

  mutating func select(_ cue: [String: Any]) {
    saved = Cue(cue)
    text = saved?.text ?? ""
    start = saved?.start ?? ""
    end = saved?.end ?? ""
  }

  mutating func refresh(_ cues: [[String: Any]]) {
    guard let saved else { return }
    guard let row = cues.first(where: { $0["clipId"] as? String == saved.id }) else {
      self = CaptionDraft()
      return
    }
    if Cue(row) != saved { select(row) }
  }

  var correction: [String: Any]? {
    guard let id else { return nil }
    var body: [String: Any] = ["action": "editCaption", "clipId": id]
    if !text.isEmpty { body["text"] = text }
    if let value = Int64(start.trimmingCharacters(in: .whitespaces)) { body["start"] = value }
    if let value = Int64(end.trimmingCharacters(in: .whitespaces)) { body["end"] = value }
    return body.count > 2 ? body : nil
  }
}

/// Subtitle authoring panel. Reads and mutates caption cues through the core
/// engine via `store.motionRequest`, which applies the returned transaction.
struct CaptionsPanel: View {
  @Bindable var store: StudioStore
  var guideBar: HelpGuideBar? = nil
  @Environment(\.helpSpot) private var spot
  @State private var tracks: [[String: Any]] = []
  @State private var trackId: String? = nil
  @State private var draft = CaptionDraft()
  @State private var keepTimecodes = false
  @State private var language = ""
  @State private var label = ""
  @State private var exportFormat = "srt"
  @State private var busy = false
  @State private var message = ""
  @State private var loadedRevision: Int64? = nil

  static let subtitleTypes: [UTType] = [
    UTType(filenameExtension: "srt") ?? .plainText,
    UTType(filenameExtension: "vtt") ?? .plainText,
    UTType(filenameExtension: "ttml") ?? .xml,
    UTType(filenameExtension: "scc") ?? .plainText,
    UTType(filenameExtension: "mcc") ?? .plainText,
  ]

  static func conversionNotes(_ report: [String: Any]) -> String {
    guard let notes = report["formatWarnings"] as? [String], !notes.isEmpty else { return "" }
    let more = notes.count > 3 ? " (+\(notes.count - 3) more)" : ""
    return " " + notes.prefix(3).joined(separator: " ") + more
  }

  private var track: [String: Any]? {
    tracks.first { ($0["trackId"] as? String) == trackId }
  }

  private var cues: [[String: Any]] {
    track?["cues"] as? [[String: Any]] ?? []
  }

  private func run(_ request: [String: Any], after: (([String: Any]) -> Void)? = nil) {
    let revision = store.project?.revision
    busy = true
    message = ""
    store.motionRequest(request) { report in
      busy = false
      if let error = report["error"] as? String {
        message = error
        return
      }
      // Ignore responses for a project that moved on while we waited.
      if report["applied"] as? Bool != true, let revision, store.project?.revision != revision {
        message = "Project changed. Refreshing…"
        refresh()
        return
      }
      if let applied = report["applied"] as? Bool, applied {
        let skipped = report["skippedEmptyCues"] as? Int ?? 0
        let short = report["skippedQuantizedCues"] as? Int ?? 0
        message = "Applied to timeline."
        message += Self.conversionNotes(report)
        if skipped > 0 { message += " Skipped \(skipped) blank cues." }
        if short > 0 { message += " Skipped \(short) cues with no free frame at this frame rate." }
      }
      after?(report)
      refresh()
    }
  }

  private func refresh() {
    let revision = store.project?.revision
    store.motionRequest(["action": "captions"]) { report in
      if let revision, store.project?.revision != revision { return }
      if let error = report["error"] as? String {
        message = error
        return
      }
      guard let list = report["tracks"] as? [[String: Any]] else { return }
      tracks = list
      let ids = list.compactMap { $0["trackId"] as? String }
      if let trackId, let active = list.first(where: { $0["trackId"] as? String == trackId }) {
        draft.refresh(active["cues"] as? [[String: Any]] ?? [])
      } else {
        trackId = ids.first
        draft = CaptionDraft()
      }
      loadedRevision = revision
    }
  }

  private func importCaptions(into existing: String?) {
    let panel = NSOpenPanel()
    panel.allowedContentTypes = Self.subtitleTypes
    panel.message = "Choose a UTF-8 SRT, WebVTT, TTML, SCC or MCC file."
    guard panel.runModal() == .OK, let url = panel.url else { return }
    do {
      guard (try url.resourceValues(forKeys: [.fileSizeKey]).fileSize ?? Int.max) <= 16 * 1024 * 1024 else {
        message = "Choose a caption file under 16 MiB."
        return
      }
      let text = try String(contentsOf: url, encoding: .utf8)
      var body: [String: Any] = ["action": "importCaptions", "text": text, "format": url.pathExtension.lowercased(), "keepTimecodes": keepTimecodes]
      if !language.isEmpty { body["language"] = language }
      if !label.isEmpty { body["label"] = label }
      if let existing { body["trackId"] = existing }
      run(body)
    } catch { message = error.localizedDescription }
  }

  private func exportCaptions() {
    guard let trackId else { return }
    let panel = NSSavePanel()
    panel.allowedContentTypes = [UTType(filenameExtension: exportFormat) ?? .plainText]
    panel.nameFieldStringValue = "captions.\(exportFormat)"
    guard panel.runModal() == .OK, let url = panel.url else { return }
    let revision = store.project?.revision
    busy = true
    store.motionRequest(["action": "exportCaptions", "trackId": trackId, "format": exportFormat]) {
      report in
      busy = false
      if let error = report["error"] as? String {
        message = error
        return
      }
      if let revision, store.project?.revision != revision {
        message = "Project changed. Export again."
        return
      }
      guard let text = report["text"] as? String else {
        message = "Export returned no text."
        return
      }
      do {
        if FileManager.default.fileExists(atPath: url.path) {
          let confirm = NSAlert()
          confirm.messageText = "Overwrite \"\(url.lastPathComponent)\"?"
          confirm.informativeText = "The existing file will be replaced."
          confirm.addButton(withTitle: "Overwrite")
          confirm.addButton(withTitle: "Cancel")
          guard confirm.runModal() == .alertFirstButtonReturn else { return }
        }
        try text.write(to: url, atomically: true, encoding: .utf8)
        message = "Saved \(url.lastPathComponent)"
        message += Self.conversionNotes(report)
      } catch { message = error.localizedDescription }
    }
  }

  private func applyCorrection() {
    guard loadedRevision == store.project?.revision else { return }
    guard let body = draft.correction else {
      message = "Edit the text or times first."
      return
    }
    run(body)
  }

  // Keep track, draft and caption text local to the panel. The walkthrough
  // can reveal a prerequisite, but never selects a cue or performs an edit.
  private var prerequisite: (control: String, message: String)? {
    guard let spot, spot.hasPrefix("cue-"), spot != "cue-language" else { return nil }
    guard let track else {
      return ("captions", "Import a timed subtitle file first, such as SRT or WebVTT. For a single label, ask how to add a title.")
    }
    if spot == "cue-track" || spot == "cue-export" { return nil }
    if track["locked"] as? Bool == true && spot != "cue-list" {
      return ("cue-track", "This caption track is locked. Choose a different track or unlock this one in the timeline before editing.")
    }
    if spot == "cue-style" || spot == "cue-visible" || spot == "cue-add" { return nil }
    if cues.isEmpty {
      return ("cue-add", "This track has no lines. Choose another track or use Import into track to add timed subtitles.")
    }
    if spot != "cue-list" && draft.id == nil {
      return ("cue-list", "Click a line under Cues. The red line jumps to its start and Correct cue appears underneath.")
    }
    return nil
  }

  var body: some View {
    VStack(spacing: 0) {
      if let guideBar { guideBar.card(prerequisite: prerequisite?.message) }
      content.environment(\.helpSpot, prerequisite?.control ?? spot)
    }
  }

  private var content: some View {
    ScrollView {
      VStack(alignment: .leading, spacing: 12) {
        if busy { ProgressView("Working…").controlSize(.small) }
        if !message.isEmpty {
          Text(message).textSelection(.enabled).foregroundStyle(StudioTheme.studioCyan)
        }
        GroupBox("Caption track") { trackSection }
        GroupBox("Cues") { cueSection }.helpSpotlight("cue-list", alignment: 0).disabled(loadedRevision != store.project?.revision)
        if loadedRevision != store.project?.revision {
          if !message.isEmpty { Button("Reload captions") { refresh() } }
        } else if draft.id != nil {
          GroupBox("Correct cue") { correctionSection }
        }
        GroupBox("Import / export") { transferSection }.helpSpotlight("cue-export")
      }
      .controlSize(.small).font(.system(size: 11)).padding(10)
      .disabled(busy)
    }
    .helpViewport()
    .frame(minWidth: 300)
    .onAppear { refresh() }
    .onChange(of: store.project?.revision) { _, _ in
      if store.project?.revision != loadedRevision { refresh() }
    }
  }

  private var trackSection: some View {
    VStack(alignment: .leading, spacing: 8) {
      if tracks.isEmpty {
        Text("No caption tracks yet. Import subtitles to create one.").foregroundStyle(.secondary)
      } else {
        Picker(
          "Track",
          selection: Binding(
            get: { trackId ?? "" },
            set: {
              trackId = $0
              draft = CaptionDraft()
            }
          )
        ) {
          ForEach(tracks.compactMap { $0["trackId"] as? String }, id: \.self) { id in
            Text(tracks.first { ($0["trackId"] as? String) == id }?["name"] as? String ?? id).tag(
              id)
          }
        }.helpSpotlight("cue-track")
        if let track {
          let enabled = track["enabled"] as? Bool ?? true
          let locked = track["locked"] as? Bool ?? false
          HStack {
            Button(enabled ? "Hide track" : "Show track") {
              guard let id = trackId else { return }
              run(["action": "captionVisibility", "trackId": id, "enabled": !enabled])
            }.disabled(locked)
            if locked { Text("Locked").foregroundStyle(.secondary) }
          }.helpSpotlight("cue-visible")
          HStack {
            ForEach(["classic", "lower", "center", "highlight"], id: \.self) { mode in
              Button(mode.capitalized) {
                guard let id = trackId else { return }
                run(["action": "captionStyle", "trackId": id, "mode": mode])
              }.disabled(locked)
            }
          }.helpSpotlight("cue-style")
          Text(
            "Highlight estimates word times. Reapply after text or timing edits. Very short cues stay plain. Sidecars keep the cue text."
          ).foregroundStyle(.secondary)
        }
      }
      HStack {
        TextField("Language", text: $language).frame(width: 80)
        TextField("Label", text: $label)
      }.helpSpotlight("cue-language")
      Toggle("Keep SCC/MCC timecodes", isOn: $keepTimecodes)
        .help("Keep the one-hour offset when importing a broadcast file.")
      HStack {
        Button("Import…") { importCaptions(into: nil) }.helpSpotlight("captions")
        Button("Import into track") { importCaptions(into: trackId) }.disabled(trackId == nil).helpSpotlight("cue-add")
      }
    }.frame(maxWidth: .infinity, alignment: .leading).padding(5)
  }

  private var cueSection: some View {
    VStack(alignment: .leading, spacing: 6) {
      if cues.isEmpty {
        Text("No cues on this track.").foregroundStyle(.secondary)
      }
      ForEach(cues.indices, id: \.self) { index in
        let cue = cues[index]
        let id = cue["clipId"] as? String ?? ""
        let start = (cue["start"] as? NSNumber)?.int64Value ?? 0
        let end = (cue["end"] as? NSNumber)?.int64Value ?? 0
        let text = cue["text"] as? String ?? ""
        Button {
          draft.select(cue)
          store.seek(to: start)
        } label: {
          HStack(alignment: .top) {
            Text("f\(start)–f\(end)").monospacedDigit()
            Text(text.replacingOccurrences(of: "\n", with: " ")).lineLimit(2)
          }
        }
        .buttonStyle(.link).multilineTextAlignment(.leading)
        .foregroundStyle(draft.id == id ? StudioTheme.studioCyan : .primary)
      }
      HStack {
        Button("Split at playhead") {
          guard let clipId = draft.id else { return }
          run(["action": "splitCaption", "clipId": clipId, "at": store.currentFrame])
        }.disabled(draft.id == nil)
        Button("Merge with next") {
          guard let clipId = draft.id else { return }
          run(["action": "mergeCaption", "clipId": clipId])
        }.disabled(draft.id == nil)
      }.helpSpotlight("cue-split")
    }.frame(maxWidth: .infinity, alignment: .leading).padding(5)
  }

  private var correctionSection: some View {
    VStack(alignment: .leading, spacing: 7) {
      TextField("Caption text", text: $draft.text, axis: .vertical).helpSpotlight("cue-text")
      HStack {
        VStack(alignment: .leading) {
          Text("Start (frames)")
          TextField("Start", text: $draft.start)
        }
        VStack(alignment: .leading) {
          Text("End (frames)")
          TextField("End", text: $draft.end)
        }
      }.helpSpotlight("cue-time")
      Button("Apply correction", action: applyCorrection).helpSpotlight("cue-save")
      Text(
        "Remove the marked passage from all tracks, including music, picture and captions. Review before applying."
      ).foregroundStyle(.secondary)
      Button("Preview passage removal") {
        guard let start = Int64(draft.start), let end = Int64(draft.end), end > start else {
          message = "Set the end after the start."
          return
        }
        run(["action": "extractRange", "start": start, "end": end, "previewEdit": true])
      }.helpSpotlight("cue-remove")
    }.padding(5)
  }

  private var transferSection: some View {
    VStack(alignment: .leading, spacing: 8) {
      Picker("Format", selection: $exportFormat) {
        Text("SRT").tag("srt")
        Text("WebVTT").tag("vtt")
        Text("TTML (IMSC1)").tag("ttml")
        Text("SCC (29.97 DF)").tag("scc")
        Text("MCC (29.97 DF)").tag("mcc")
      }.pickerStyle(.menu)
      Button("Export track…", action: exportCaptions).disabled(trackId == nil)
    }.frame(maxWidth: .infinity, alignment: .leading).padding(5)
  }
}
