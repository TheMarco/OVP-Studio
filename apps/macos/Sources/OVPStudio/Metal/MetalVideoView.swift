import SwiftUI
import AppKit
import QuartzCore
import Metal

/// Pure native macOS CAMetalLayer NSView directly receiving zero-copy Apple Silicon Metal frames
/// from `libovp_engine.dylib` (zero PNG/IPC overhead!).
final class OvpMetalSurfaceView: NSView {
    let metalLayer = CAMetalLayer()
    var onLayoutReady: ((CAMetalLayer) -> Void)?

    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        configure()
    }

    required init?(coder: NSCoder) {
        super.init(coder: coder)
        configure()
    }

    private func configure() {
        wantsLayer = true
        metalLayer.device = MTLCreateSystemDefaultDevice()
        metalLayer.pixelFormat = .bgra8Unorm
        metalLayer.framebufferOnly = false
        metalLayer.displaySyncEnabled = true
        metalLayer.allowsNextDrawableTimeout = true
        metalLayer.backgroundColor = NSColor(red: 0.035, green: 0.043, blue: 0.055, alpha: 1.0).cgColor
        layer = metalLayer
    }

    override func makeBackingLayer() -> CALayer {
        metalLayer
    }

    override func layout() {
        super.layout()
        let scale = window?.backingScaleFactor ?? NSScreen.main?.backingScaleFactor ?? 2.0
        metalLayer.contentsScale = scale
        let w = max(16.0, bounds.width * scale)
        let h = max(16.0, bounds.height * scale)
        metalLayer.drawableSize = CGSize(width: w, height: h)
        onLayoutReady?(metalLayer)
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        needsLayout = true
    }
}

struct MetalVideoView: NSViewRepresentable {
    @Bindable var store: StudioStore

    func makeNSView(context: Context) -> OvpMetalSurfaceView {
        let view = OvpMetalSurfaceView(frame: .zero)
        view.onLayoutReady = { [weak store] layer in
            Task { @MainActor in
                guard let store else { return }
                store.activeMetalLayer = layer
                store.presentCurrentFrame()
            }
        }
        return view
    }

    func updateNSView(_ nsView: OvpMetalSurfaceView, context: Context) {
        store.activeMetalLayer = nsView.metalLayer
    }
}
