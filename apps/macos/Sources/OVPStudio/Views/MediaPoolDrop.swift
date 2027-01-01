import SwiftUI
import UniformTypeIdentifiers

extension UTType {
    static let studioPoolItem = UTType(exportedAs: "org.ovp.studio.media-pool-item", conformingTo: .data)
}

extension StudioStore {
    func poolItemProvider(_ assetId: String) -> NSItemProvider {
        let provider = NSItemProvider()
        guard let drag = beginMediaDrag(assetId) else { return provider }
        let bytes = Data(drag.token.utf8)
        provider.registerDataRepresentation(forTypeIdentifier: UTType.studioPoolItem.identifier,
                                            visibility: .ownProcess) { reply in
            reply(bytes, nil)
            return nil
        }
        return provider
    }
}

struct MediaDropPreview: Equatable {
    let row: Int
    let frame: Int64
    let destination: MediaPlacement.Destination?
    let message: String
}

/// This delegate is on the scroll *content*. DropInfo.location is already in
/// lane coordinates, with neither the pinned header nor the scroll offset.
@MainActor
struct MediaPoolDrop: DropDelegate {
    let store: StudioStore
    @Binding var preview: MediaDropPreview?

    func validateDrop(info: DropInfo) -> Bool {
        store.mediaDrag != nil && info.hasItemsConforming(to: [.studioPoolItem])
    }

    func proposed(at point: CGPoint, bypassSnap: Bool) -> MediaDropPreview? {
        guard let sequence = store.sequence, let drag = store.mediaDrag,
              let row = Int(exactly: floor(point.y / (store.trackHeight + 1))),
              sequence.trackOrder.indices.contains(row),
              let raw = Int64(exactly: (point.x / store.pixelsPerFrame).rounded()), raw >= 0 else { return nil }
        let frame = bypassSnap ? raw : store.snapFrame(raw).frame
        func previewAt(_ candidate: Int64) throws -> MediaDropPreview {
            let destination = try store.mediaDestination(drag, target: sequence.trackOrder[row], frame: candidate)
            let time = formatSmpte(destination.frame, fps: sequence.fps, format: store.timeFormat)
            return MediaDropPreview(row: row, frame: destination.frame, destination: destination,
                                    message: time + " · " + drag.asset.name)
        }
        do {
            return try previewAt(frame)
        } catch {
            // A neighboring picture edge may be free while the last few
            // samples of its sound still overlap. Prefer a valid raw drop.
            if raw != frame, let unsnapped = try? previewAt(raw) { return unsnapped }
            return MediaDropPreview(row: row, frame: frame, destination: nil,
                                    message: (error as? StudioError)?.message ?? "Choose an empty track.")
        }
    }

    func dropEntered(info: DropInfo) { _ = dropUpdated(info: info) }

    func dropUpdated(info: DropInfo) -> DropProposal? {
        let next = proposed(at: info.location, bypassSnap: NSEvent.modifierFlags.contains(.option))
        if preview != next { preview = next }
        return DropProposal(operation: next?.destination == nil ? .forbidden : .copy)
    }

    func dropExited(info: DropInfo) { preview = nil }

    func performDrop(info: DropInfo) -> Bool {
        defer { preview = nil }
        guard let drag = store.mediaDrag,
              let proposal = proposed(at: info.location, bypassSnap: NSEvent.modifierFlags.contains(.option)),
              let destination = proposal.destination,
              let provider = info.itemProviders(for: [.studioPoolItem]).first else { return false }
        if let preview, preview.destination != destination {
            store.errorMessage = "The drop target changed. Drag the media again."
            return false
        }
        load(provider, expected: drag.token, destination: destination)
        return true
    }

    func load(_ provider: NSItemProvider, expected: String, destination: MediaPlacement.Destination) {
        let finish: @MainActor @Sendable (Bool) -> Void = { [weak store] valid in
            guard let store, store.mediaDrag?.token == expected else { return }
            if valid {
                store.completeMediaDrop(token: expected, destination: destination)
            } else {
                store.errorMessage = "Couldn’t read this drag. Try dragging from Media again."
            }
        }
        provider.loadDataRepresentation(forTypeIdentifier: UTType.studioPoolItem.identifier) { data, _ in
            let valid = data == Data(expected.utf8)
            Task { @MainActor in finish(valid) }
        }
    }
}

struct MediaDropOverlay: View {
    let preview: MediaDropPreview
    let sequence: SequenceModel
    let ppf: CGFloat
    let height: CGFloat
    let scroll: CGFloat
    let viewport: CGFloat

    var body: some View {
        let tint = preview.destination == nil ? StudioTheme.dangerRed : StudioTheme.studioCyan
        let labelWidth = min(320, max(100, viewport - 16))
        let x = min(CGFloat(preview.frame) * ppf, scroll + viewport - labelWidth - 4)
        ZStack(alignment: .topLeading) {
            ForEach(preview.destination?.inserts ?? [], id: \.clipId) { item in
                if let lane = sequence.trackOrder.firstIndex(of: item.clip.trackId) {
                    let bounds = clipFrameBounds(item.clip, in: sequence)
                    RoundedRectangle(cornerRadius: 5).fill(tint.opacity(0.16))
                        .overlay(RoundedRectangle(cornerRadius: 5).strokeBorder(tint, style: StrokeStyle(lineWidth: 2, dash: [6, 3])))
                        .frame(width: max(2, CGFloat(bounds.end - bounds.start) * ppf), height: height - 10)
                        .offset(x: CGFloat(bounds.start) * ppf, y: CGFloat(lane) * (height + 1) + 5)
                }
            }
            Label(preview.message, systemImage: preview.destination == nil ? "nosign" : "plus.circle.fill")
                .font(.system(size: 11, weight: .semibold)).foregroundStyle(tint)
                .lineLimit(2).padding(6)
                .background(StudioTheme.bgElevated, in: RoundedRectangle(cornerRadius: 4))
                .frame(width: labelWidth, alignment: .leading)
                .offset(x: max(scroll, x) + 4, y: CGFloat(preview.row) * (height + 1) + 8)
        }
        .allowsHitTesting(false)
    }
}
