import AppKit

extension StudioStore {
  func confirmEdit(_ preview: [String: Any]) -> Bool {
    let alert = NSAlert()
    alert.messageText = "Review edit"
    alert.informativeText = preview["summary"] as? String ?? ""
    alert.addButton(withTitle: "Apply edit")
    alert.addButton(withTitle: "Cancel")
    let grid = NSView(frame: NSRect(x: 0, y: 0, width: 484, height: 332))
    let images = preview["images"] as? [[String: Any]] ?? []
    for (i, row) in images.prefix(4).enumerated() {
      let x = CGFloat(i % 2) * 244
      let y = CGFloat(1 - i / 2) * 166
      let label = row["label"] as? String ?? ""
      let frame = row["frame"] as? Int64 ?? 0
      let title = NSTextField(labelWithString: "\(label) · frame \(frame)")
      title.frame = NSRect(x: x, y: y + 140, width: 240, height: 22)
      grid.addSubview(title)
      if let png = row["png"] as? String, let data = Data(base64Encoded: png) {
        let shot = NSImageView(frame: NSRect(x: x, y: y, width: 240, height: 136))
        shot.imageScaling = .scaleProportionallyUpOrDown
        shot.image = NSImage(data: data)
        grid.addSubview(shot)
      } else {
        let empty = NSTextField(labelWithString: "Outside timeline")
        empty.frame = NSRect(x: x, y: y + 58, width: 240, height: 22)
        grid.addSubview(empty)
      }
    }
    alert.accessoryView = grid
    return alert.runModal() == .alertFirstButtonReturn
  }
}
