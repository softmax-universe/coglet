#if canImport(Metal) && canImport(MetalKit) && !os(watchOS)
import CoreGraphics
import Foundation
import Metal
import MetalKit
import SwiftUI

// Bear face v2 "Clay" (design §3): BearClay.metal's raymarched bear, driven by BearPose uniforms, between a
// SwiftUI backdrop (ring, contact shadow) and a SwiftUI fx overlay. iPhone and Mac only: watchOS has no Metal.
// The shader text is compiled at runtime (BearClaySource.swift), so builds need no Metal toolchain.

/// BearClay.metal's `ClayPose`: ten float4s (layout in the .metal header), in clay.js units.
public struct ClayUniforms: Equatable {
    public var v: [SIMD4<Float>]

    /// Eye shape ids in the shader: open 0, happy 1, closed 2, laugh 3, x 4, heart 5.
    public static func shapeID(_ s: String) -> Float {
        switch BearShot.shape(s) {
        case "happy", "wink": return 1
        case "closed", "sad": return 2
        case "laugh": return 3
        case "x", "spiral": return 4
        case "heart": return 5
        default: return 0
        }
    }

    public init(_ p: BearPose) {
        let s = BearShot(p)
        func f(_ d: Double) -> Float { Float(d.isFinite ? d : 0) }
        // The shader's ear angle is mirrored per side (clay.js): left = -screen angle, right = screen angle.
        let rgb = ClayUniforms.rgb(p.ringHex)
        let wide = p.eyeL == "wide" || p.eyeR == "wide" ? 1.12 : 1.0
        let star = p.eyeL == "star" || p.eyeR == "star"
        let mouthOpen = p.mouth == "wavy" ? 0 : s.mOpen
        let mouthSmile = p.mouth == "w" ? max(0.6, s.mSmile) : p.mouth == "wavy" ? 0 : s.mSmile
        let mouthWide = p.mouth == "w" ? max(1, s.mWide) : s.mWide
        // A v1 upper lid (angry/sad) narrows the eye instead of cutting it.
        let lid = 1 - 0.55 * max(0, min(1, s.lid))
        v = [
            SIMD4(f(s.hx / 100), f(-s.hy / 100), f(s.rot), f(s.yaw)),
            SIMD4(f(-s.earL), f(s.earR), f(s.earDrop), f(p.sq)),
            SIMD4(f(s.openL * lid), f(s.eyeSize * wide), ClayUniforms.shapeID(s.eyeL), 0),
            SIMD4(f(s.openR * lid), f(s.eyeSize * wide), ClayUniforms.shapeID(s.eyeR), 0),
            SIMD4(f(s.gx), f(-s.gy), f(star ? max(2, s.sparkle) : s.sparkle), f(s.eyeSize)),
            SIMD4(f(s.browOp), f(p.browAng / 28.65), f(s.browL / 0.7), f(s.browR / 0.7)),
            SIMD4(f(mouthOpen), f(mouthSmile), f(mouthWide), f(s.tongue)),
            SIMD4(f(s.blush), f(s.glow), f(s.paw), f(s.mx / 100)),
            SIMD4(f(s.pawX / 100), f(s.pawY / 100), f(s.scaleX), f(s.scaleY)),
            SIMD4(rgb.0, rgb.1, rgb.2, 1),
        ]
    }

    static func rgb(_ hex: String) -> (Float, Float, Float) {
        var t = hex.trimmingCharacters(in: .whitespaces)
        if t.hasPrefix("#") { t.removeFirst() }
        if t.count == 3 { t = t.map { "\($0)\($0)" }.joined() }
        guard t.count == 6, let v = UInt32(t, radix: 16) else { return (1, 0.24, 0.6) }
        return (Float((v >> 16) & 0xff) / 255, Float((v >> 8) & 0xff) / 255, Float(v & 0xff) / 255)
    }
}

/// The compiled Clay pipeline (one per process).
public final class ClayRenderer {
    public static let shared: ClayRenderer? = try? ClayRenderer()
    public static let pixelFormat = MTLPixelFormat.bgra8Unorm
    /// Never render above 2x (design §3).
    public static let maxScale: CGFloat = 2

    public let device: MTLDevice
    let queue: MTLCommandQueue
    let pipeline: MTLRenderPipelineState

    public init() throws {
        guard let device = MTLCreateSystemDefaultDevice(), let queue = device.makeCommandQueue() else {
            throw NSError(domain: "ClayRenderer", code: 1, userInfo: [NSLocalizedDescriptionKey: "no Metal device"])
        }
        let lib = try device.makeLibrary(source: BearClaySource.text, options: nil)
        let d = MTLRenderPipelineDescriptor()
        d.vertexFunction = lib.makeFunction(name: "bearClayVertex")
        d.fragmentFunction = lib.makeFunction(name: "bearClayFragment")
        d.colorAttachments[0].pixelFormat = Self.pixelFormat
        pipeline = try device.makeRenderPipelineState(descriptor: d)
        self.device = device; self.queue = queue
    }

    /// Encodes one frame into `pass` (cleared to transparent) on a new command buffer, not yet committed.
    func encode(_ u: ClayUniforms, _ pass: MTLRenderPassDescriptor) -> MTLCommandBuffer? {
        pass.colorAttachments[0].loadAction = .clear
        pass.colorAttachments[0].clearColor = MTLClearColor(red: 0, green: 0, blue: 0, alpha: 0)
        pass.colorAttachments[0].storeAction = .store
        guard let cb = queue.makeCommandBuffer(), let enc = cb.makeRenderCommandEncoder(descriptor: pass) else { return nil }
        var vals = u.v
        enc.setRenderPipelineState(pipeline)
        enc.setFragmentBytes(&vals, length: MemoryLayout<SIMD4<Float>>.stride * vals.count, index: 0)
        enc.drawPrimitives(type: .triangle, vertexStart: 0, vertexCount: 3)
        enc.endEncoding()
        cb.addCompletedHandler { cb in
            let ms = (cb.gpuEndTime - cb.gpuStartTime) * 1000
            if ms > 0 && ms < 1000 { FaceStats.shared.recordGPU(ms: ms) }
        }
        return cb
    }

    /// One frame rendered offscreen (stills, tests). `pixels` is the square side.
    public func image(_ u: ClayUniforms, pixels: Int) -> CGImage? {
        let side = max(8, min(2048, pixels))
        let td = MTLTextureDescriptor.texture2DDescriptor(pixelFormat: Self.pixelFormat, width: side, height: side, mipmapped: false)
        td.usage = [.renderTarget, .shaderRead]
        #if os(macOS)
        td.storageMode = .managed
        #else
        td.storageMode = .shared
        #endif
        guard let tex = device.makeTexture(descriptor: td) else { return nil }
        let pass = MTLRenderPassDescriptor()
        pass.colorAttachments[0].texture = tex
        guard let cb = encode(u, pass) else { return nil }
        #if os(macOS)
        if let blit = cb.makeBlitCommandEncoder() { blit.synchronize(resource: tex); blit.endEncoding() }
        #endif
        cb.commit()
        cb.waitUntilCompleted()
        let row = side * 4
        var bytes = [UInt8](repeating: 0, count: row * side)
        tex.getBytes(&bytes, bytesPerRow: row, from: MTLRegionMake2D(0, 0, side, side), mipmapLevel: 0)
        let info = CGBitmapInfo(rawValue: CGImageAlphaInfo.premultipliedFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue)
        guard let provider = CGDataProvider(data: Data(bytes) as CFData) else { return nil }
        return CGImage(width: side, height: side, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: row,
                       space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: info, provider: provider,
                       decode: nil, shouldInterpolate: true, intent: .defaultIntent)
    }

    /// Clay GPU budget per frame: phone 4 ms (≈24% GPU duty at 60 fps, only while speaking), Mac 1 ms. A device
    /// over it walks the `ClayBudget` ladder (2x → 1.5x → 1x) before switching to Plush.
    public static var budgetMs: Double {
        #if os(macOS)
        return 1.0
        #else
        return 4.0
        #endif
    }
}

/// A transparent MTKView that renders at ≤ 2x and only when its uniforms change.
final class ClayMTKView: MTKView, MTKViewDelegate {
    var uniforms: ClayUniforms? { didSet { if uniforms != drawn { requestDraw() } } }
    private var drawn: ClayUniforms?
    private let renderer: ClayRenderer

    init(renderer: ClayRenderer) {
        self.renderer = renderer
        super.init(frame: .zero, device: renderer.device)
        colorPixelFormat = ClayRenderer.pixelFormat
        clearColor = MTLClearColor(red: 0, green: 0, blue: 0, alpha: 0)
        framebufferOnly = true
        isPaused = true
        enableSetNeedsDisplay = true
        autoResizeDrawable = false
        delegate = self
        #if os(macOS)
        wantsLayer = true
        layer?.isOpaque = false
        (layer as? CAMetalLayer)?.colorspace = CGColorSpace(name: CGColorSpace.sRGB)
        #else
        isOpaque = false
        backgroundColor = .clear
        layer.isOpaque = false
        #endif
    }

    required init(coder: NSCoder) { fatalError("init(coder:) is not used") }

    private func requestDraw() {
        #if os(macOS)
        needsDisplay = true
        #else
        setNeedsDisplay()
        #endif
    }

    private func resize() {
        #if os(macOS)
        let screen = window?.backingScaleFactor ?? 2
        #else
        let screen = window?.screen.scale ?? traitCollection.displayScale
        #endif
        let scale = min(screen, ClayRenderer.maxScale, CGFloat(FaceStats.shared.clayScale))
        let want = CGSize(width: (bounds.width * scale).rounded(), height: (bounds.height * scale).rounded())
        if want.width > 0, want.height > 0, want != drawableSize { drawableSize = want; drawn = nil; requestDraw() }
    }

    #if os(macOS)
    override func layout() { super.layout(); resize() }
    override func viewDidMoveToWindow() { super.viewDidMoveToWindow(); resize() }
    #else
    override func layoutSubviews() { super.layoutSubviews(); resize() }
    override func didMoveToWindow() { super.didMoveToWindow(); resize() }
    #endif

    /// Picks up a budget step's new scale (cheap when unchanged).
    func refreshScale() { resize() }

    func mtkView(_ view: MTKView, drawableSizeWillChange size: CGSize) { drawn = nil }

    func draw(in view: MTKView) {
        guard let u = uniforms, drawableSize.width > 0, let pass = currentRenderPassDescriptor,
              let drawable = currentDrawable, let cb = renderer.encode(u, pass) else { return }
        cb.present(drawable)
        cb.commit()
        drawn = u
    }

    /// The current frame rendered offscreen at the drawable's size (window captures: a CAMetalLayer's contents
    /// never reach `cacheDisplay`).
    func snapshot() -> CGImage? {
        guard let u = uniforms ?? drawn else { return nil }
        let px = max(drawableSize.width, bounds.width * ClayRenderer.maxScale)
        return renderer.image(u, pixels: Int(px.rounded()))
    }
}

#if os(macOS)
/// Window captures without Screen Recording (`NSView.cacheDisplay`) that include the Clay bear: `cacheDisplay` draws
/// views and Core Animation layers but not a CAMetalLayer's drawable, so every Clay view gets a temporary image
/// subview of its current frame for the capture. A subview sits above the Metal layer and below the view's later
/// siblings (the fx overlay), so the composite keeps the on-screen z-order.
public enum ClayCapture {
    @MainActor public static func cacheDisplay(_ view: NSView, in rect: NSRect? = nil) -> NSBitmapImageRep? {
        let rect = rect ?? view.bounds
        var stand: [NSView] = []
        for clay in clayViews(in: view) {
            guard let img = clay.snapshot() else { continue }
            let iv = NSImageView(frame: clay.bounds)
            iv.image = NSImage(cgImage: img, size: clay.bounds.size)
            iv.imageScaling = .scaleAxesIndependently
            iv.autoresizingMask = [.width, .height]
            clay.addSubview(iv); stand.append(iv)
        }
        defer { stand.forEach { $0.removeFromSuperview() } }
        view.layoutSubtreeIfNeeded()
        guard let bitmap = view.bitmapImageRepForCachingDisplay(in: rect) else { return nil }
        view.cacheDisplay(in: rect, to: bitmap)
        return bitmap
    }

    @MainActor static func clayViews(in view: NSView) -> [ClayMTKView] {
        if let c = view as? ClayMTKView { return [c] }
        return view.subviews.flatMap { clayViews(in: $0) }
    }
}
#endif

#if os(macOS)
struct ClayMetalLayer: NSViewRepresentable {
    var uniforms: ClayUniforms
    let renderer: ClayRenderer
    func makeNSView(context: Context) -> ClayMTKView { ClayMTKView(renderer: renderer) }
    func updateNSView(_ v: ClayMTKView, context: Context) { v.refreshScale(); v.uniforms = uniforms }
}
#else
struct ClayMetalLayer: UIViewRepresentable {
    var uniforms: ClayUniforms
    let renderer: ClayRenderer
    func makeUIView(context: Context) -> ClayMTKView {
        let v = ClayMTKView(renderer: renderer)
        v.isUserInteractionEnabled = false
        return v
    }
    func updateUIView(_ v: ClayMTKView, context: Context) { v.refreshScale(); v.uniforms = uniforms }
}
#endif

/// Backdrop + contact shadow, and the fx overlay, around a Clay bear (SwiftUI Canvas, same 360 design space).
struct ClayChrome: View, Equatable {
    enum Layer { case back, front }
    let layer: Layer
    let pose: BearPose
    let key: Int
    var plan: BearScenePlan? = nil
    static func == (a: ClayChrome, b: ClayChrome) -> Bool { a.layer == b.layer && a.key == b.key }

    var body: some View {
        Canvas { g, size in
            let side = Double(min(size.width, size.height))
            var c = g
            c.translateBy(x: (size.width - side) / 2, y: (size.height - side) / 2)
            c.scaleBy(x: side / 360, y: side / 360)
            switch layer {
            case .back:
                BearFaceRig.drawBackdrop(c, pose)
                if let plan { BearFaceRig.drawSceneBack(c, pose, plan: plan) }
                else { BearFaceRig.drawContactShadow(c, BearShot(pose)) }
            case .front:
                BearFaceRig.drawOverlay(c, pose, plan: plan)
            }
        }
    }
}

/// The Clay bear for one pose. The caller drives time (BearFaceView applies the frame policy).
public struct ClayBearView: View {
    public var pose: BearPose
    public var plan: BearScenePlan?
    public var backdrop: Bool
    public init(pose: BearPose, plan: BearScenePlan? = nil, backdrop: Bool = true) {
        self.pose = pose; self.plan = plan; self.backdrop = backdrop
    }

    public var body: some View {
        if let r = ClayRenderer.shared {
            let shot = BearShot(pose)
            ZStack {
                if backdrop { ClayChrome(layer: .back, pose: pose, key: shot.backdropKey(pose) &+ (plan?.key ?? 0), plan: plan).equatable() }
                ClayMetalLayer(uniforms: ClayUniforms(pose), renderer: r).aspectRatio(1, contentMode: .fit)
                    .modifier(ClaySceneStage(plan: plan))
                ClayChrome(layer: .front, pose: pose, key: shot.overlayKey &+ (plan?.key ?? 0), plan: plan).equatable()
            }
            .aspectRatio(1, contentMode: .fit)
        } else {
            BearPlushFace(pose: pose, plan: plan, backdrop: backdrop).equatable()
        }
    }
}

/// With a scene the Clay bear shrinks to leave room for the orbit (head centre onto the orbit's centre) and takes
/// its form's tint.
struct ClaySceneStage: ViewModifier {
    let plan: BearScenePlan?
    func body(content: Content) -> some View {
        if let plan {
            let t = plan.form.tint
            GeometryReader { geo in
                content
                    .grayscale(t.grayscale).saturation(t.saturate).hueRotation(.degrees(t.hue))
                    .contrast(t.contrast).brightness(t.brightness - 1)
                    .scaleEffect(BearScenePlan.bearScale, anchor: UnitPoint(x: 0.5, y: 192.0 / 360))
                    .offset(y: geo.size.height * (BearScenePlan.orbitCenterY - 192) / 360)
                    .frame(width: geo.size.width, height: geo.size.height)
            }
        } else {
            content
        }
    }
}

/// One still Clay frame rendered offscreen (stills, wrist-down, ImageRenderer tests): works where an MTKView
/// can't be captured.
public struct ClayBearStill: View {
    public var pose: BearPose
    /// Rendered side in pixels (capped at 2x of the on-screen size by the caller).
    public var pixels: Int
    public var plan: BearScenePlan?
    public var backdrop: Bool
    public init(pose: BearPose, pixels: Int = 480, plan: BearScenePlan? = nil, backdrop: Bool = true) {
        self.pose = pose; self.pixels = pixels; self.plan = plan; self.backdrop = backdrop
    }

    public var body: some View {
        ZStack {
            if backdrop { ClayChrome(layer: .back, pose: pose, key: 0, plan: plan) }
            if let img = ClayRenderer.shared?.image(ClayUniforms(pose), pixels: pixels) {
                Image(decorative: img, scale: 1).resizable().interpolation(.high).aspectRatio(1, contentMode: .fit)
                    .modifier(ClaySceneStage(plan: plan))
            }
            ClayChrome(layer: .front, pose: pose, key: BearShot(pose).overlayKey &+ (plan?.key ?? 0), plan: plan)
        }
        .aspectRatio(1, contentMode: .fit)
    }
}
#endif