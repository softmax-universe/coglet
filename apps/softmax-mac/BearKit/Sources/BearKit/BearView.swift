import MetalKit
import SwiftUI

/// What an app holds on to: change these at any time from the main thread and the bear blends to match.
@MainActor public final class BearController: ObservableObject {
    public let renderer: BearRenderer
    /// Called about once a frame for the loudness of the voice being played, 0...1, or nil when nobody is speaking.
    public var voiceLevel: (() -> Double?)?
    /// Shows a still pose and no motion. BearView sets this from the system's Reduce Motion setting.
    public var isStill = false { didSet { if isStill != oldValue { refresh() } } }
    public var isVisible = true { didSet { if isVisible != oldValue { refresh() } } }
    fileprivate weak var view: MTKView?
    private var still = "idle"

    public init(assets: BearAssets, bear: Int, scheme: String = "original") throws { renderer = try BearRenderer(assets: assets, bear: bear, scheme: scheme) }
    public func setState(_ name: String, intensity: Double = 1) { still = name; renderer.player.setBase(name, intensity: intensity); refresh() }
    public func play(_ name: String, intensity: Double = 1) { guard !isStill else { return }; renderer.player.play(name, intensity: intensity) }
    public func setBear(_ n: Int) throws { try renderer.setBear(n); refresh() }
    public func setScheme(_ name: String) throws { try renderer.setScheme(name); refresh() }
    /// Where to look, each -1...1; nil looks ahead.
    public func look(at p: CGPoint?) { renderer.player.gaze = p.map { SIMD2(Double($0.x), Double($0.y)) } }
    fileprivate func refresh() {
        if isStill { renderer.settle(still); view?.isPaused = true; view?.enableSetNeedsDisplay = true
            #if os(macOS)
            view?.needsDisplay = true
            #else
            view?.setNeedsDisplay()
            #endif
        } else { view?.enableSetNeedsDisplay = false; view?.isPaused = !(isVisible && (view as? BearMetalView)?.isOnScreen == true) }
    }
}

/// The Metal view itself, for AppKit and UIKit. Transparent; draws only while it is in a window.
@MainActor public final class BearMetalView: MTKView, MTKViewDelegate {
    private let controller: BearController, queue: MTLCommandQueue?, clock = ContinuousClock()
    public var onFailure: (@MainActor () -> Void)?
    private var last: ContinuousClock.Instant?
    private var renderScale = AdaptiveRenderScale()

    func recordGPUTime(_ seconds: Double?, frameScale: Double) {
        // Ignore queued measurements made at an obsolete resolution.
        guard renderScale.scale == frameScale else { return }
        renderScale.record(gpuSeconds: seconds)
    }

    // Only the backing drawable changes; bounds, SwiftUI size and hit testing do not.
    func updateRenderSize() {
        #if os(macOS)
        let native = convertToBacking(bounds).size
        #else
        let native = CGSize(width: bounds.width * contentScaleFactor, height: bounds.height * contentScaleFactor)
        #endif
        guard native.width > 0, native.height > 0 else { return }
        let size = CGSize(width: max(1, floor(native.width * renderScale.scale)),
                          height: max(1, floor(native.height * renderScale.scale)))
        if drawableSize != size { drawableSize = size }
    }
    private let makeCommandBuffer: (MTLCommandQueue) -> MTLCommandBuffer?
    public convenience init(_ c: BearController, framesPerSecond: Int = 60) {
        self.init(c, framesPerSecond: framesPerSecond, makeCommandBuffer: { $0.makeCommandBuffer() })
    }
    // Injection stays internal; production always allocates from the view's own queue.
    init(_ c: BearController, framesPerSecond: Int = 60,
         makeCommandBuffer: @escaping (MTLCommandQueue) -> MTLCommandBuffer?) {
        self.makeCommandBuffer = makeCommandBuffer
        controller = c; queue = c.renderer.assets.device.makeCommandQueue()
        super.init(frame: .zero, device: c.renderer.assets.device)
        autoResizeDrawable = false
        colorPixelFormat = .bgra8Unorm; framebufferOnly = true; preferredFramesPerSecond = framesPerSecond; delegate = self; c.view = self
        #if os(macOS)
        layer?.isOpaque = false; (layer as? CAMetalLayer)?.colorspace = CGColorSpace(name: CGColorSpace.sRGB)
        #else
        isOpaque = false; backgroundColor = .clear
        #endif
        c.refresh()
    }
    @available(*, unavailable) required init(coder: NSCoder) { fatalError("use init(_:)") }
    public func mtkView(_ view: MTKView, drawableSizeWillChange size: CGSize) {}
    #if os(macOS)
    /// Drawing only: clicks and drags go to the control that holds the bear.
    public override func hitTest(_ point: NSPoint) -> NSView? { nil }
    public override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        NotificationCenter.default.removeObserver(self, name: NSWindow.didChangeOcclusionStateNotification, object: nil)
        if let window {
            NotificationCenter.default.addObserver(self, selector: #selector(occlusionChanged),
                name: NSWindow.didChangeOcclusionStateNotification, object: window)
        }
        occlusionChanged()
    }
    /// A covered or closed window draws nothing.
    @objc private func occlusionChanged() {
        last = nil
        isPaused = !isOnScreen || controller.isStill || !controller.isVisible
        if controller.isStill { needsDisplay = true }
    }
    #endif
    fileprivate var isOnScreen: Bool {
        #if os(macOS)
        window?.occlusionState.contains(.visible) == true
        #else
        true
        #endif
    }
    // Called only once a drawable is available; nil here is a terminal Metal
    // allocation failure, not a transient lack of a surface to present.
    func commandBufferForFrame() -> MTLCommandBuffer? {
        guard let queue, let buffer = makeCommandBuffer(queue) else {
            isPaused = true
            onFailure?()
            return nil
        }
        return buffer
    }
    // Shared by draw and native failure-injection tests without a window drawable.
    func encodeFrame(into texture: MTLTexture, commandBuffer: MTLCommandBuffer) -> Bool {
        do { try controller.renderer.draw(into: texture, commandBuffer: commandBuffer); return true }
        catch { isPaused = true; onFailure?(); return false }
    }
    public func draw(in view: MTKView) {
        let now = clock.now, dt = last.map { ($0.duration(to: now) / .milliseconds(1)) / 1000 } ?? 0; last = now
        if !controller.isStill { controller.renderer.player.level = controller.voiceLevel?(); controller.renderer.player.advance(dt) }
        // An occluded/resizing view may temporarily have no drawable. That is not
        // an allocation failure and must not discard the selected bear.
        updateRenderSize()
        guard let d = currentDrawable else { return }
        guard let cb = commandBufferForFrame() else { return }
        guard encodeFrame(into: d.texture, commandBuffer: cb) else { return }
        let failure = onFailure
        let frameScale = renderScale.scale
        cb.addCompletedHandler { [weak self] buffer in
            if buffer.status == .error { Task { @MainActor in failure?() } }
            guard buffer.status == .completed else { return }
            let start = buffer.gpuStartTime, end = buffer.gpuEndTime
            guard start.isFinite, end.isFinite, start > 0, end > start else { return }
            let seconds = end - start
            Task { @MainActor [weak self] in
                // Ignore queued measurements made at an obsolete resolution.
                guard let self, self.renderScale.scale == frameScale else { return }
                self.renderScale.record(gpuSeconds: seconds)
            }
        }
        cb.present(d); cb.commit()
    }
}

/// SwiftUI: `BearView(controller).frame(width: 120, height: 120)`.
public struct BearView: View {
    @ObservedObject var controller: BearController
    @Environment(\.accessibilityReduceMotion) private var reduce
    public init(_ c: BearController) { controller = c }
    public var body: some View { Host(controller: controller).onAppear { controller.isStill = reduce }.onChange(of: reduce) { controller.isStill = $1 }.accessibilityLabel(Text("Bear")) }
    #if os(macOS)
    private struct Host: NSViewRepresentable {
        let controller: BearController
        func makeNSView(context: Context) -> BearMetalView { BearMetalView(controller) }
        func updateNSView(_ v: BearMetalView, context: Context) {}
    }
    #else
    private struct Host: UIViewRepresentable {
        let controller: BearController
        func makeUIView(context: Context) -> BearMetalView { BearMetalView(controller) }
        func updateUIView(_ v: BearMetalView, context: Context) {}
    }
    #endif
}
