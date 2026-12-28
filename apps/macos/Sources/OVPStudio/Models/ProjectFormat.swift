import Foundation
import Observation

struct ProjectFormat: Equatable {
    var width = 1920
    var height = 1080
    var fps = WireRational(n: 24000, d: 1001)

    init() {}
    init(_ sequence: SequenceModel) {
        width = sequence.width
        height = sequence.height
        fps = sequence.fps
    }

    static let sizes = [
        ("HD", 1280, 720), ("Full HD", 1920, 1080), ("Ultra HD", 3840, 2160),
        ("DCI 4K", 4096, 2160), ("Vertical HD", 1080, 1920), ("Vertical 4K", 2160, 3840),
        ("Square", 1080, 1080), ("Portrait", 1080, 1350)
    ]
    static let rates = [(24000,1001), (24,1), (25,1), (30000,1001), (30,1), (48000,1001),
                        (48,1), (50,1), (60000,1001), (60,1), (100,1), (120000,1001), (120,1)]
        .map { WireRational(n: Int64($0.0), d: Int64($0.1)) }

    var valid: Bool { (16...16384).contains(width) && (16...16384).contains(height) && fps.n > 0 && fps.d > 0 }
    var supportsH264: Bool { width.isMultiple(of: 2) && height.isMultiple(of: 2) }
    static let h264Advice = "H.264 needs even pixel dimensions. Choose ProRes or Lossless PNG-in-MOV to keep this size."
    static let invalidMessage = "Enter a width and height between 16 and 16,384 pixels."

    func operation(sequenceId: String, populated: Bool) -> [String: Any] {
        ["op": populated ? "sequence.conform" : "sequence.settings", "sequenceId": sequenceId,
         "width": width, "height": height, "fps": ["n": fps.n, "d": fps.d]]
    }
}

@Observable final class ProjectFormatDraft {
    var width: String
    var height: String
    var fps: WireRational

    init(_ format: ProjectFormat = ProjectFormat()) {
        width = String(format.width)
        height = String(format.height)
        fps = format.fps
    }

    var value: ProjectFormat {
        var result = ProjectFormat()
        result.width = Int(width) ?? 0
        result.height = Int(height) ?? 0
        result.fps = fps
        return result
    }
}

extension SequenceModel {
    var containsEdits: Bool { !clips.isEmpty || !transitions.isEmpty || !(markers?.isEmpty ?? true) }
}
