import Foundation

/// Screen coordinates follow the clockwise wheel: red on the right,
/// green at lower left and blue at upper left. The center sets no tint.
struct ColorWheel {
    let range: Double
    private var scale: Double { range * 0.55 }
    private static let sine = sqrt(3.0) / 2

    private func onDisk(_ x: Double, _ y: Double) -> CGPoint {
        let length = max(1, hypot(x, y))
        return CGPoint(x: x / length, y: y / length)
    }

    func channels(at point: CGPoint, mean: Double) -> (r: Double, g: Double, b: Double) {
        let p = onDisk(point.x, point.y)
        let x = scale * p.x
        let y = scale * Self.sine * p.y
        return (mean + x, mean - 0.5 * x + y, mean - 0.5 * x - y)
    }

    func position(r: Double, g: Double, b: Double) -> CGPoint {
        let mean = (r + g + b) / 3
        return onDisk((r - mean) / scale, (g - b) / (2 * Self.sine * scale))
    }
}
