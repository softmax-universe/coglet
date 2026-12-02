import AppKit
import MetalKit
import simd

/// Embeddable in the existing floating card. The stage store is its sole lifetime owner.
/// GPU work is event-driven (no display link); clear waits for submitted work before release.
@MainActor
public final class OverlayMetalStageView: MTKView, @preconcurrency MTKViewDelegate {
    private struct Mesh {
        let positions: MTLBuffer
        let normals: MTLBuffer
        let uvs: MTLBuffer
        let indices: MTLBuffer
        let count: Int
        let primitive: MTLPrimitiveType
    }
    private var meshes: [Mesh] = []
    private var queue: MTLCommandQueue?
    private var pipeline: MTLRenderPipelineState?
    private var depth: MTLDepthStencilState?
    private var lastCommand: MTLCommandBuffer?
    private var labels: [(CATextLayer, SIMD3<Float>)] = []
    private var yaw: Float = 0.45
    private var pitch: Float = -0.25
    private var zoom: Float = 3
    public var interactive = true
    public private(set) var isCleared = false
    public var allocatedBufferCount: Int { meshes.count * 4 }

    public init(frame: CGRect, scene: OverlayThreeScene, interactive: Bool = true) throws {
        try OverlayThreeKernel.validate(scene)
        guard let gpu = MTLCreateSystemDefaultDevice() else { throw OverlayThreeError.metalUnavailable }
        super.init(frame: frame, device: gpu)
        self.interactive = interactive
        isPaused = true
        enableSetNeedsDisplay = true
        framebufferOnly = true
        colorPixelFormat = .bgra8Unorm
        depthStencilPixelFormat = .depth32Float
        clearColor = MTLClearColor(red: 0.04, green: 0.055, blue: 0.075, alpha: 1)
        wantsLayer = true
        do {
            guard let q = gpu.makeCommandQueue() else { throw OverlayThreeError.metalUnavailable }
            queue = q
            let lib = try gpu.makeLibrary(source: Self.shader, options: nil)
            let descriptor = MTLRenderPipelineDescriptor()
            descriptor.vertexFunction = lib.makeFunction(name: "overlay_vertex")
            descriptor.fragmentFunction = lib.makeFunction(name: "overlay_fragment")
            descriptor.colorAttachments[0].pixelFormat = colorPixelFormat
            descriptor.depthAttachmentPixelFormat = depthStencilPixelFormat
            pipeline = try gpu.makeRenderPipelineState(descriptor: descriptor)
            let depthDescriptor = MTLDepthStencilDescriptor()
            depthDescriptor.depthCompareFunction = .less
            depthDescriptor.isDepthWriteEnabled = true
            depth = gpu.makeDepthStencilState(descriptor: depthDescriptor)
            var low = SIMD3<Float>(repeating: .greatestFiniteMagnitude)
            var high = SIMD3<Float>(repeating: -.greatestFiniteMagnitude)
            for part in scene.parts {
                for i in stride(from: 0, to: part.positions.count, by: 3) {
                    let v = SIMD3(part.positions[i], part.positions[i+1], part.positions[i+2])
                    low = simd_min(low, v); high = simd_max(high, v)
                }
            }
            let center = (low + high) / 2
            let scale = max(simd_length(high - low), 0.001) / 2
            func buffer<T>(_ values: [T]) throws -> MTLBuffer {
                let result = values.withUnsafeBytes { bytes in
                    gpu.makeBuffer(bytes: bytes.baseAddress!, length: bytes.count, options: .storageModeShared)
                }
                guard let result else { throw OverlayThreeError.resourceExhausted }
                return result
            }
            for part in scene.parts {
                var positions = part.positions
                for i in stride(from: 0, to: positions.count, by: 3) {
                    let v = (SIMD3(positions[i], positions[i+1], positions[i+2]) - center) / scale
                    positions[i] = v.x; positions[i+1] = v.y; positions[i+2] = v.z
                }
                meshes.append(try Mesh(positions: buffer(positions), normals: buffer(part.normals),
                                       uvs: buffer(part.uvs), indices: buffer(part.indices),
                                       count: part.index_count, primitive: part.primitive == "lines" ? .line : .triangle))
                if let text = part.label {
                    let label = CATextLayer()
                    label.string = text; label.fontSize = 13
                    label.foregroundColor = NSColor.white.cgColor
                    label.alignmentMode = .center
                    label.contentsScale = NSScreen.main?.backingScaleFactor ?? 2
                    self.layer?.addSublayer(label)
                    labels.append((label, (SIMD3(part.positions[0], part.positions[1], part.positions[2]) - center) / scale))
                }
            }
            delegate = self
            needsDisplay = true
        } catch {
            clear()
            throw error
        }
    }

    required init(coder: NSCoder) { fatalError("Use init(frame:scene:interactive:)") }

    public func clear() {
        guard !isCleared else { return }
        isCleared = true
        isPaused = true
        delegate = nil
        lastCommand?.waitUntilCompleted()
        lastCommand = nil
        meshes.removeAll()
        for (label, _) in labels { label.removeFromSuperlayer() }
        labels.removeAll()
        pipeline = nil; depth = nil; queue = nil
        releaseDrawables()
        device = nil
    }

    public override func removeFromSuperview() {
        clear()
        super.removeFromSuperview()
    }

    public override func mouseDragged(with event: NSEvent) {
        guard interactive, !isCleared else { return }
        yaw += Float(event.deltaX) * 0.01
        pitch = min(1.5, max(-1.5, pitch + Float(event.deltaY) * 0.01))
        needsDisplay = true
    }

    public override func scrollWheel(with event: NSEvent) {
        guard interactive, !isCleared else { return }
        zoom = min(12, max(1.3, zoom + Float(event.scrollingDeltaY) * 0.025))
        needsDisplay = true
    }

    public func mtkView(_ view: MTKView, drawableSizeWillChange size: CGSize) { needsDisplay = true }

    public func draw(in view: MTKView) {
        guard !isCleared, drawableSize.width > 0, drawableSize.height > 0,
              let pipeline, let queue, let pass = currentRenderPassDescriptor,
              let drawable = currentDrawable, let command = queue.makeCommandBuffer(),
              let encoder = command.makeRenderCommandEncoder(descriptor: pass) else { return }
        var camera = SIMD4<Float>(yaw, pitch, zoom, Float(drawableSize.width / drawableSize.height))
        encoder.setRenderPipelineState(pipeline)
        encoder.setDepthStencilState(depth)
        encoder.setVertexBytes(&camera, length: MemoryLayout<SIMD4<Float>>.stride, index: 3)
        for mesh in meshes {
            encoder.setVertexBuffer(mesh.positions, offset: 0, index: 0)
            encoder.setVertexBuffer(mesh.normals, offset: 0, index: 1)
            encoder.setVertexBuffer(mesh.uvs, offset: 0, index: 2)
            encoder.drawIndexedPrimitives(type: mesh.primitive, indexCount: mesh.count,
                                          indexType: .uint32, indexBuffer: mesh.indices, indexBufferOffset: 0)
        }
        encoder.endEncoding()
        command.present(drawable)
        command.commit()
        lastCommand = command
        CATransaction.begin(); CATransaction.setDisableActions(true)
        for (label, v) in labels {
            let x = cos(yaw)*v.x + sin(yaw)*v.z
            let z = -sin(yaw)*v.x + cos(yaw)*v.z
            let y = cos(pitch)*v.y - sin(pitch)*z
            let distance = zoom - (sin(pitch)*v.y + cos(pitch)*z)
            label.isHidden = distance <= 0.1
            let px = (x * 1.8 / camera.w / distance + 1) * Float(bounds.width) / 2
            let py = (y * 1.8 / distance + 1) * Float(bounds.height) / 2
            label.frame = CGRect(x: CGFloat(px)-100, y: CGFloat(py), width: 200, height: 22)
        }
        CATransaction.commit()
    }

    private static let shader = """
    #include <metal_stdlib>
    using namespace metal;
    struct Out { float4 position [[position]]; float3 normal; float2 uv; };
    float3 rotate(float3 v, float4 c) {
        float3 a = float3(cos(c.x)*v.x+sin(c.x)*v.z,v.y,-sin(c.x)*v.x+cos(c.x)*v.z);
        return float3(a.x,cos(c.y)*a.y-sin(c.y)*a.z,sin(c.y)*a.y+cos(c.y)*a.z);
    }
    vertex Out overlay_vertex(uint id [[vertex_id]], const device packed_float3 *p [[buffer(0)]],
      const device packed_float3 *n [[buffer(1)]], const device packed_float2 *uv [[buffer(2)]],
      constant float4 &c [[buffer(3)]]) {
        float3 v = rotate(float3(p[id]),c); float w = c.z-v.z;
        Out o; o.position=float4(v.x*1.8/c.w,v.y*1.8,(w-0.1)*100.0/99.9,w);
        o.normal=rotate(float3(n[id]),c); o.uv=float2(uv[id]); return o;
    }
    fragment float4 overlay_fragment(Out in [[stage_in]]) {
        float light=0.3+0.7*abs(dot(normalize(in.normal),normalize(float3(0.4,0.7,1))));
        return float4(float3(0.35,0.8,0.72)*light,1);
    }
    """
}

/// No caller can admit a third live stage through this store. Replacement is transactional.
@MainActor
public final class OverlayMetalStageStore {
    public static let maximumStages = 2
    private var stages: [String: OverlayMetalStageView] = [:]
    public init() {}
    public var count: Int { stages.count }
    public var ids: [String] { stages.keys.sorted() }
    public func stage(for id: String) -> OverlayMetalStageView? { stages[id] }

    @discardableResult
    public func install(id: String, scene: OverlayThreeScene, frame: CGRect,
                        interactive: Bool = true) throws -> OverlayMetalStageView {
        guard stages[id] != nil || stages.count < Self.maximumStages else {
            throw OverlayThreeError.resourceExhausted
        }
        let stage = try OverlayMetalStageView(frame: frame, scene: scene, interactive: interactive)
        stages.removeValue(forKey: id)?.clear()
        stages[id] = stage
        return stage
    }
    public func clear(id: String? = nil) {
        if let id { stages.removeValue(forKey: id)?.clear() }
        else {
            for stage in stages.values { stage.clear() }
            stages.removeAll()
        }
    }
}
