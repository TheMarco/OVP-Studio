import Foundation
import Speech

enum SpeechTranscriber {
    /// On-device Apple Speech framework transcription with word-level timestamps aligned to OVP 48 kHz samples & sequence frames.
    static func transcribeWav(url: URL, fps: WireRational) async -> Result<[TranscriptWord], StudioError> {
        let authStatus = await withCheckedContinuation { cont in
            SFSpeechRecognizer.requestAuthorization { status in
                cont.resume(returning: status)
            }
        }
        guard authStatus == .authorized else {
            return .failure(StudioError(message: "macOS Speech Recognition permission not granted (status: \(authStatus.rawValue)). You can still import an .SRT/.VTT transcript or tighten BS.1770 silences offline."))
        }
        guard let recognizer = SFSpeechRecognizer(locale: Locale(identifier: "en-US")), recognizer.isAvailable, recognizer.supportsOnDeviceRecognition else {
            return .failure(StudioError(message: "On-device SFSpeechRecognizer unavailable on this locale."))
        }

        let req = SFSpeechURLRecognitionRequest(url: url)
        req.shouldReportPartialResults = false
        req.requiresOnDeviceRecognition = true

        return await withCheckedContinuation { cont in
            var resumed = false
            recognizer.recognitionTask(with: req) { result, error in
                guard !resumed else { return }
                if let error {
                    resumed = true
                    cont.resume(returning: .failure(StudioError(message: "Speech recognition error: \(error.localizedDescription)")))
                    return
                }
                guard let result, result.isFinal else { return }
                resumed = true
                let fpsVal = fps.seconds > 0 ? fps.seconds : 23.976
                let words: [TranscriptWord] = result.bestTranscription.segments.enumerated().map { idx, seg in
                    let s0 = max(0, seg.timestamp)
                    let s1 = max(s0 + 0.05, seg.timestamp + max(0.05, seg.duration))
                    let smp0 = Int64((s0 * 48_000.0).rounded())
                    let smp1 = Int64((s1 * 48_000.0).rounded())
                    let f0 = Int64((s0 * fpsVal).rounded())
                    let f1 = max(f0 + 1, Int64((s1 * fpsVal).rounded()))
                    return TranscriptWord(
                        id: "w_\(idx)_\(smp0)",
                        text: seg.substring,
                        startSec: s0,
                        endSec: s1,
                        startSample: smp0,
                        endSample: smp1,
                        startFrame: f0,
                        endFrame: f1,
                        confidence: seg.confidence
                    )
                }
                cont.resume(returning: .success(words))
            }
        }
    }

    /// Parse standard .SRT or WebVTT (.vtt) transcripts cleanly into word-aligned segments offline.
    static func parseSrtOrVtt(text: String, fps: WireRational) -> [TranscriptWord] {
        let lines = text.replacingOccurrences(of: "\r\n", with: "\n").components(separatedBy: "\n")
        let fpsVal = fps.seconds > 0 ? fps.seconds : 23.976
        var out: [TranscriptWord] = []
        var i = 0
        var wordIdx = 0

        func parseTime(_ raw: String) -> Double? {
            let cleaned = raw.trimmingCharacters(in: .whitespaces).replacingOccurrences(of: ",", with: ".")
            let parts = cleaned.split(separator: ":")
            if parts.count == 3, let h = Double(parts[0]), let m = Double(parts[1]), let s = Double(parts[2]) {
                return h * 3600 + m * 60 + s
            }
            if parts.count == 2, let m = Double(parts[0]), let s = Double(parts[1]) {
                return m * 60 + s
            }
            return nil
        }

        while i < lines.count {
            let line = lines[i]
            if line.contains("-->") {
                let bounds = line.components(separatedBy: "-->")
                if bounds.count >= 2,
                   let t0 = parseTime(bounds[0]),
                   let end = bounds[1].split(whereSeparator: { $0.isWhitespace }).first,
                   let t1 = parseTime(String(end)) {
                    var cueLines: [String] = []
                    i += 1
                    while i < lines.count && !lines[i].trimmingCharacters(in: .whitespaces).isEmpty {
                        cueLines.append(lines[i].trimmingCharacters(in: .whitespaces))
                        i += 1
                    }
                    let words = cueLines.joined(separator: " ").split(separator: " ").map(String.init)
                    let dur = max(0.05, t1 - t0)
                    let perWord = dur / Double(max(1, words.count))
                    for (wi, w) in words.enumerated() {
                        let ws0 = t0 + Double(wi) * perWord
                        let ws1 = t0 + Double(wi + 1) * perWord
                        let smp0 = Int64((ws0 * 48_000.0).rounded())
                        let smp1 = Int64((ws1 * 48_000.0).rounded())
                        let f0 = Int64((ws0 * fpsVal).rounded())
                        let f1 = max(f0 + 1, Int64((ws1 * fpsVal).rounded()))
                        out.append(TranscriptWord(
                            id: "srt_\(wordIdx)_\(smp0)",
                            text: w,
                            startSec: ws0,
                            endSec: ws1,
                            startSample: smp0,
                            endSample: smp1,
                            startFrame: f0,
                            endFrame: f1,
                            confidence: 1.0
                        ))
                        wordIdx += 1
                    }
                }
            }
            i += 1
        }
        return out
    }
}
