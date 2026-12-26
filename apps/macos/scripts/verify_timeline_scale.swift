import Foundation
@main
enum IndexBench {
    static func main() throws {
        let fixture = URL(fileURLWithPath: "OVP-Developer-Kit-v4/fixture/project.json")
        let project = try JSONDecoder().decode(ProjectModel.self, from: Data(contentsOf: fixture))
        var seq = project.sequences["main"]!
        var clip = seq.clips.removeValue(forKey: "opening")!
        let frames = Int64((3600 * seq.fps.seconds).rounded())
        for i in 0..<10000 {
            clip.start = Int64(i) * frames / 10000
            clip.length = Int64(i+1) * frames / 10000 - clip.start
            clip.linkGroup = i < 2 ? "linked" : nil
            seq.clips[String(i)] = clip
        }
        func now() -> Double { Double(DispatchTime.now().uptimeNanoseconds) / 1e6 }
        let start = now()
        let index = TimelineIndex(seq)
        let cold = now() - start
        precondition(index.duration == frames)
        precondition(index.visible(clip.trackId, in: 0..<frames).count == 10000)
        precondition(index.visible(clip.trackId, in: 8..<9).first?.id == "1")
        precondition(index.snap(9, playhead: 300, excluding: "0", group: "linked", pixelsPerFrame: 1.5) == nil)
        precondition(index.snap(9, playhead: 300, excluding: "0", group: nil, pixelsPerFrame: 6) == 8)
        precondition(index.snap(9, playhead: 300, excluding: "0", group: nil, pixelsPerFrame: 7) == nil)
        var words = [TranscriptWord]()
        for i in Int64(0)..<100000 {
            let label = i % 50 == 0 ? "UM" : "word"
            let first = i * 1728
            let last = first + 1728
            words.append(TranscriptWord(id: String(i), text: label,
                startSec: Double(first) / 48000, endSec: Double(last) / 48000,
                startSample: first, endSample: last, startFrame: i * frames / 100000,
                endFrame: (i + 1) * frames / 100000, confidence: 1))
        }
        let ts = now()
        let transcript = TranscriptIndex(words)
        let built = now() - ts
        precondition(transcript.fillers == 2000)
        let query = now()
        precondition(transcript.filter(words, query: " um ").count == 2000)
        let searched = now() - query
        var samples = [Double]()
        for i in 0..<10000 {
            let frame = Int64(i*7919) % frames
            let t = now()
            let spans = index.visible(clip.trackId, in: frame..<(frame + 1200))
            let hit = index.snap(frame, playhead: 0, excluding: nil, group: nil, pixelsPerFrame: 1.5)
            precondition(spans.first!.start <= frame && spans.first!.end > frame)
            precondition(spans.last!.end >= min(frame + 1200, frames))
            precondition(hit != nil && abs(hit! - frame) <= 4)
            samples.append(now()-t)
        }
        let result: [String: Any] = ["frames": frames, "clips": seq.clips.count, "transcriptLabels": words.count,
            "buildTimelineMs": cold, "buildTranscriptMs": built, "filterTranscriptMs": searched, "queries": samples.count,
            "scope": "Swift model index only, excluding UI scheduling, layout and draw",
            "firstVisibleRangeAndSnapMs": samples[0], "warmP95VisibleRangeAndSnapMs": samples.sorted()[9499]]
        print(String(decoding: try JSONSerialization.data(withJSONObject:result,options:[.prettyPrinted,.sortedKeys]), as:UTF8.self))
    }
}
