import Foundation

/// Rebuilt on snapshot change. V4 forbids overlapping clips on the same track,
/// so both starts and ends in a lane are monotonic even after sample conversion.
struct TimelineIndex {
    struct Span {
        let id: String
        let start: Int64
        let end: Int64
        let units: Range<Int64>
    }
    private struct Edge {
        let frame: Int64
        let id: String
        let group: String?
    }
    private var lanes: [String: [Span]] = [:]
    private var edges: [Edge] = []
    private(set) var gapBefore: [String:Int64] = [:]
    private var linkedStarts: [String:Int64] = [:]
    func linkedOffset(_ group:String, start:Int64)->Int64 {
        start - (linkedStarts[group] ?? start)
    }
    private(set) var duration: Int64 = 1

    init(_ sequence: SequenceModel?) {
        guard let sequence else { return }
        edges.reserveCapacity(2 * sequence.clips.count)
        for (id, clip) in sequence.clips {
            let (start, end) = clipFrameBounds(clip, in: sequence)
            let last = sequence.tracks[clip.trackId]?.kind == "audio"
                ? audioEndFrame(clip.start + clip.length, fps: sequence.fps) : end
            duration = max(duration, last)
            if let group=clip.linkGroup {linkedStarts[group]=min(linkedStarts[group] ?? start,start)}
            lanes[clip.trackId, default: []].append(Span(id: id, start: start, end: end, units: clip.start..<(clip.start + clip.length)))
            edges.append(Edge(frame: start, id: id, group: clip.linkGroup))
            edges.append(Edge(frame: end, id: id, group: clip.linkGroup))
        }
        for track in Array(lanes.keys) {
            lanes[track]?.sort { $0.units.lowerBound < $1.units.lowerBound }
            var previous:Int64=0
            for span in lanes[track] ?? [] {
                if span.start>previous {gapBefore[span.id]=span.start-previous}
                previous=span.end
            }
        }
        edges.sort { $0.frame < $1.frame }
    }

    private func firstIndex<T>(_ items: [T], where matches: (T) -> Bool) -> Int {
        var low = 0, high = items.count
        while low < high {
            let mid = low + (high - low) / 2
            if matches(items[mid]) { high = mid } else { low = mid + 1 }
        }
        return low
    }

    // Compare native units. Two audio intervals can share a display
    // frame without overlapping any of the same samples.
    func overlaps(_ clip: ClipModel) -> Bool {
        guard let lane = lanes[clip.trackId] else { return false }
        let i = firstIndex(lane) { $0.units.upperBound > clip.start }
        return i < lane.count && lane[i].units.lowerBound < clip.start + clip.length
    }

    func visible(_ track: String, in frames: Range<Int64>) -> ArraySlice<Span> {
        guard let lane = lanes[track], !frames.isEmpty else { return [] }
        let first = firstIndex(lane) { $0.end > frames.lowerBound }
        let last = firstIndex(lane) { $0.start >= frames.upperBound }
        return lane[first..<last]
    }

    func snap(_ candidate: Int64, playhead: Int64, excluding id: String?, group: String?, pixelsPerFrame: CGFloat) -> Int64? {
        let threshold = Int64(floor(6 / max(0.005, pixelsPerFrame)))
        var best: Int64?
        var distance = threshold + 1
        func consider(_ frame: Int64) {
            let delta = abs(candidate - frame)
            if delta < distance { distance = delta; best = frame }
        }
        consider(0)
        consider(playhead)
        let first = firstIndex(edges) { $0.frame >= candidate - threshold }
        for edge in edges[first...] {
            if edge.frame > candidate + threshold { break }
            if edge.id == id || (group != nil && edge.group == group) { continue }
            consider(edge.frame)
        }
        return best
    }
}

/// Only rebuild the text cache when the transcript changes. A playhead update
/// never needs to tokenize, case-fold or filter all labels.
struct TranscriptIndex {
    private var labels: [String] = []
    private(set) var fillers = 0
    init(_ words: [TranscriptWord]) {
        labels.reserveCapacity(words.count)
        for word in words {
            labels.append(word.text.lowercased())
            if word.isFiller { fillers += 1 }
        }
    }
    func filter(_ words: [TranscriptWord], query: String) -> [TranscriptWord] {
        let term = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !term.isEmpty else { return words }
        return zip(labels, words).compactMap { label, word in label.contains(term) ? word : nil }
    }
}
