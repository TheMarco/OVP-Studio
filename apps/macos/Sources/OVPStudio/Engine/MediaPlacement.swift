import Foundation

/// Created once by the engine. No file URL, project data or edit operation is
/// carried on the pasteboard. The user only drags a local, single-use token.
struct MediaPlacement {
    struct Insert: Codable, Equatable {
        let clipId: String
        let sequenceId: String
        var clip: ClipModel
    }
    struct Template: Decodable {
        let projectId, branchId: String
        let operations: [Insert]
    }
    let token = UUID().uuidString
    let assetId: String
    let asset: AssetModel
    let fps: WireRational
    let template: Template

    struct Destination: Equatable {
        let track: String
        let frame: Int64
        let inserts: [Insert]
    }

    /// A drop never substitutes a different primary track or ripples a cut.
    /// Pair V1 with A1, V2 with A2 and so on. Check the entire duration of
    /// each stream, including audio that starts or ends between frames.
    func destination(in sequence: SequenceModel, index: TimelineIndex, target: String,
                     frame: Int64) throws -> Destination {
        guard frame >= 0, sequence.fps == fps, let primary = sequence.tracks[target],
              primary.kind == "video" || primary.kind == "audio" else {
            throw StudioError(message: "Drop on a picture or sound track.")
        }
        let lanes = { (kind: String) in sequence.trackOrder.filter { sequence.tracks[$0]?.kind == kind } }
        let ordinal = lanes(primary.kind).firstIndex(of: target) ?? 0
        var inserts = template.operations
        let initialPicture = inserts.first { sequence.tracks[$0.clip.trackId]?.kind == "video" }?.clip.start ?? 0
        // The engine's zero-origin template may delay the picture to make
        // room for leading sound. Reapply that floor, not a constant offset.
        let picture = max(frame, initialPicture)
        let shift = frameSample(picture, fps: fps) - frameSample(initialPicture, fps: fps)
        var matched = false
        for i in inserts.indices {
            var clip = inserts[i].clip
            guard let kind = sequence.tracks[clip.trackId]?.kind else {
                throw StudioError(message: "The tracks changed. Drag the media again.")
            }
            let (start, overflow) = clip.start.addingReportingOverflow(kind == "audio" ? shift : picture - initialPicture)
            guard !overflow, start >= 0, clip.length > 0, start <= Int64.max - clip.length else {
                throw StudioError(message: "This clip doesn’t fit at that time.")
            }
            clip.start = start
            if kind == primary.kind {
                matched = true
                clip.trackId = target
            } else {
                let options = lanes(kind)
                guard let fallback = options.first else { throw StudioError(message: "Add a matching track first.") }
                clip.trackId = ordinal < options.count ? options[ordinal] : fallback
            }
            inserts[i].clip = clip
        }
        guard matched else {
            throw StudioError(message: primary.kind == "video" ? "Drop audio on a sound track." : "Drop the picture on a video track.")
        }
        for item in inserts {
            let clip = item.clip
            guard let track = sequence.tracks[clip.trackId], !track.locked else {
                throw StudioError(message: "\(sequence.tracks[clip.trackId]?.name ?? clip.trackId) is locked.")
            }
            if index.overlaps(clip) {
                throw StudioError(message: "No room on \(track.name). Drop in an empty space.")
            }
        }
        return Destination(track: target, frame: picture, inserts: inserts)
    }
}

extension StudioStore {
    func mediaDestination(_ drag: MediaPlacement, target: String, frame: Int64) throws -> MediaPlacement.Destination {
        guard let project, let sequence, drag.template.projectId == project.projectId,
              drag.template.branchId == activeBranch, drag.fps == sequence.fps,
              drag.template.operations.allSatisfy({ $0.sequenceId == project.mainSequenceId }),
              project.assets[drag.assetId] == drag.asset else {
            throw StudioError(message: "The cut or source changed. Drag the media again.")
        }
        return try drag.destination(in: sequence, index: timelineIndex, target: target, frame: frame)
    }

    /// Resolve again after loading the token. An intervening edit must never
    /// silently change the linked lane, cover a clip or switch projects.
    @discardableResult
    func completeMediaDrop(token: String, destination: MediaPlacement.Destination) -> Bool {
        guard let drag = mediaDrag, drag.token == token, let project else { return false }
        defer { mediaDrag = nil }
        do {
            let fresh = try mediaDestination(drag, target: destination.track, frame: destination.frame)
            guard fresh == destination, let first = fresh.inserts.first else {
                throw StudioError(message: "The drop target changed. Drag the media again.")
            }
            let data = try JSONEncoder().encode(fresh.inserts)
            guard var operations = try JSONSerialization.jsonObject(with: data) as? [[String: Any]] else {
                throw StudioError(message: "Couldn’t prepare the clips.")
            }
            for i in operations.indices {
                operations[i]["op"] = "clip.insert"
                operations[i]["mode"] = "place"
            }
            guard commitOperations(description: "Place \(drag.asset.name)", operations: operations,
                                   baseRevision: project.revision) else { return false }
            selectedClipId = first.clipId
            if let sequence { seek(to: clipFrameBounds(first.clip, in: sequence).start) }
            return true
        } catch let error as StudioError {
            errorMessage = error.message
        } catch {
            errorMessage = "Couldn’t place the media. \(error.localizedDescription)"
        }
        return false
    }
}
