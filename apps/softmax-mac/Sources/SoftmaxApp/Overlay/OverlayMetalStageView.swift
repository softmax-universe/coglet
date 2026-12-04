import AppKit
import MetalKit
import simd

/// Embeddable in the existing floating card. The stage store is its sole lifetime owner.
/// GPU work is event-driven (no display link); clear waits for submitted work before release.
@MainActor
public final class OverlayMetalStageView: MTKView, @preconcurrency MTKViewDelegate {
    private struct Mesh {
        let partID: String
        let positions: MTLBuffer
        let normals: MTLBuffer
        let uvs: MTLBuffer
        let indices: MTLBuffer
        let count: Int
        let primitive: MTLPrimitiveType
        var color: SIMD3<Float>
        var highlight: Float
        var translation: SIMD3<Float>
        var scale: Float
        var visible: Bool
    }
    private var meshes: [Mesh] = []
    private var queue: MTLCommandQueue?
    private var pipeline: MTLRenderPipelineState?
    private var depth: MTLDepthStencilState?
    private var lastCommand: MTLCommandBuffer?
    private struct Label {
        let layer: CATextLayer
        let partID: String
        let position: SIMD3<Float>
        var translation: SIMD3<Float> = .zero
        var scale: Float = 1
        var visible = true
    }
    private var labels: [Label] = []
    private var geometry: [OverlayThreePart] = []
    // Internal fault injection and diagnostics for native transaction regression tests.
    var rejectNextUpload = false
    var renderedGeometry: [OverlayThreePart] { geometry }
    var renderedLabelLayers: [CATextLayer] { labels.map(\.layer) }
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
            try upload(scene, gpu: gpu)
            delegate = self
            needsDisplay = true
        } catch {
            clear()
            throw error
        }
    }

    required init(coder: NSCoder) { fatalError("Use init(frame:scene:interactive:)") }

    /// Rebuild meshes on this same MTKView. Throws before mutating GPU state.
    public func replaceScene(_ scene: OverlayThreeScene, frame: CGRect? = nil, interactive: Bool? = nil) throws {
        guard !isCleared, let gpu = device else { throw OverlayThreeError.metalUnavailable }
        try OverlayThreeKernel.validate(scene)
        if rejectNextUpload { rejectNextUpload = false; throw OverlayThreeError.resourceExhausted }
        let built = try Self.makeMeshes(scene: scene, gpu: gpu)
        lastCommand?.waitUntilCompleted()
        lastCommand = nil
        for label in labels { label.layer.removeFromSuperlayer() }
        labels.removeAll()
        geometry = scene.parts
        meshes = built.meshes
        labels = built.labels
        for label in labels { layer?.addSublayer(label.layer) }
        if let frame { self.frame = frame }
        if let interactive { self.interactive = interactive }
        needsDisplay = true
    }

    /// Pushes transactional figure edits onto existing meshes. Geometry identity changes
    /// (`add` / `redraw`) rebuild buffers; appearance/transform edits stay on this view.
    public func apply(_ parts: [OverlayFigurePartState]) throws {
        guard !isCleared, device != nil else { throw OverlayThreeError.metalUnavailable }
        let visible = parts.filter(\.visible)
        let needsRebuild = geometry != parts.map(\.geometry)
        if needsRebuild {
            if parts.isEmpty {
                lastCommand?.waitUntilCompleted()
                lastCommand = nil
                meshes.removeAll()
                geometry.removeAll()
                for label in labels { label.layer.removeFromSuperlayer() }
                labels.removeAll()
            } else {
                try replaceScene(OverlayThreeScene(parts: parts.map(\.geometry)))
            }
        }
        let visibleIDs = Set(visible.map(\.partID))
        var next = meshes
        for index in next.indices {
            let id = next[index].partID
            next[index].visible = visibleIDs.contains(id)
            guard let part = parts.first(where: { $0.partID == id }) else { continue }
            next[index].color = part.tone.metalRGB
            next[index].highlight = part.highlighted ? 1 : 0
            next[index].translation = part.translation
            next[index].scale = part.scale
        }
        meshes = next
        for index in labels.indices {
            guard let part = parts.first(where: { $0.partID == labels[index].partID }) else {
                labels[index].visible = false
                labels[index].layer.isHidden = true
                continue
            }
            labels[index].visible = part.visible
            labels[index].layer.isHidden = !part.visible
            let rgb = part.tone.metalRGB
            labels[index].layer.foregroundColor = NSColor(srgbRed: CGFloat(rgb.x), green: CGFloat(rgb.y), blue: CGFloat(rgb.z), alpha: 1).cgColor
            labels[index].layer.fontSize = 13 * CGFloat(part.scale)
            labels[index].layer.shadowOpacity = part.highlighted ? 0.8 : 0
            labels[index].translation = part.translation
            labels[index].scale = part.scale
        }
        needsDisplay = true
    }

    public func clear() {
        guard !isCleared else { return }
        isCleared = true
        isPaused = true
        delegate = nil
        lastCommand?.waitUntilCompleted()
        lastCommand = nil
        meshes.removeAll()
        geometry.removeAll()
        for label in labels { label.layer.removeFromSuperlayer() }
        labels.removeAll()
        pipeline = nil; depth = nil; queue = nil
        releaseDrawables()
        device = nil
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
        for mesh in meshes where mesh.visible {
            var part = SIMD4<Float>(mesh.color.x, mesh.color.y, mesh.color.z, mesh.highlight)
            var extra = SIMD4<Float>(mesh.translation.x, mesh.translation.y, mesh.translation.z, mesh.scale)
            encoder.setVertexBuffer(mesh.positions, offset: 0, index: 0)
            encoder.setVertexBuffer(mesh.normals, offset: 0, index: 1)
            encoder.setVertexBuffer(mesh.uvs, offset: 0, index: 2)
            encoder.setVertexBytes(&part, length: MemoryLayout<SIMD4<Float>>.stride, index: 4)
            encoder.setVertexBytes(&extra, length: MemoryLayout<SIMD4<Float>>.stride, index: 5)
            encoder.drawIndexedPrimitives(type: mesh.primitive, indexCount: mesh.count,
                                          indexType: .uint32, indexBuffer: mesh.indices, indexBufferOffset: 0)
        }
        encoder.endEncoding()
        command.present(drawable)
        command.commit()
        lastCommand = command
        CATransaction.begin(); CATransaction.setDisableActions(true)
        for item in labels {
            let label = item.layer
            let v = item.position * item.scale + item.translation
            let x = cos(yaw)*v.x + sin(yaw)*v.z
            let z = -sin(yaw)*v.x + cos(yaw)*v.z
            let y = cos(pitch)*v.y - sin(pitch)*z
            let distance = zoom - (sin(pitch)*v.y + cos(pitch)*z)
            label.isHidden = !item.visible || distance <= 0.1
            let px = (x * 1.8 / camera.w / distance + 1) * Float(bounds.width) / 2
            let py = (y * 1.8 / distance + 1) * Float(bounds.height) / 2
            label.frame = CGRect(x: CGFloat(px)-100, y: CGFloat(py), width: 200, height: 22)
        }
        CATransaction.commit()
    }

    private func upload(_ scene: OverlayThreeScene, gpu: MTLDevice) throws {
        if rejectNextUpload { rejectNextUpload = false; throw OverlayThreeError.resourceExhausted }
        let built = try Self.makeMeshes(scene: scene, gpu: gpu)
        geometry = scene.parts
        meshes = built.meshes
        labels = built.labels
        for label in labels { layer?.addSublayer(label.layer) }
    }

    private static func makeMeshes(scene: OverlayThreeScene, gpu: MTLDevice) throws -> (meshes: [Mesh], labels: [Label]) {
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
        var meshes: [Mesh] = []
        var labels: [Label] = []
        for part in scene.parts {
            var positions = part.positions
            for i in stride(from: 0, to: positions.count, by: 3) {
                let v = (SIMD3(positions[i], positions[i+1], positions[i+2]) - center) / scale
                positions[i] = v.x; positions[i+1] = v.y; positions[i+2] = v.z
            }
            meshes.append(Mesh(
                partID: part.part_id,
                positions: try buffer(positions),
                normals: try buffer(part.normals),
                uvs: try buffer(part.uvs),
                indices: try buffer(part.indices),
                count: part.index_count,
                primitive: part.primitive == "lines" ? .line : .triangle,
                color: OverlayToneToken.mint.metalRGB,
                highlight: 0,
                translation: .zero,
                scale: 1,
                visible: true
            ))
            if let text = part.label {
                let label = CATextLayer()
                label.string = text; label.fontSize = 13
                label.foregroundColor = NSColor.white.cgColor
                label.alignmentMode = .center
                label.contentsScale = NSScreen.main?.backingScaleFactor ?? 2
                labels.append(Label(layer: label, partID: part.part_id, position: (SIMD3(part.positions[0], part.positions[1], part.positions[2]) - center) / scale))
            }
        }
        return (meshes, labels)
    }

    private static let shader = """
    #include <metal_stdlib>
    using namespace metal;
    struct Out { float4 position [[position]]; float3 normal; float2 uv; float3 color; float highlight; };
    float3 rotate(float3 v, float4 c) {
        float3 a = float3(cos(c.x)*v.x+sin(c.x)*v.z,v.y,-sin(c.x)*v.x+cos(c.x)*v.z);
        return float3(a.x,cos(c.y)*a.y-sin(c.y)*a.z,sin(c.y)*a.y+cos(c.y)*a.z);
    }
    vertex Out overlay_vertex(uint id [[vertex_id]], const device packed_float3 *p [[buffer(0)]],
      const device packed_float3 *n [[buffer(1)]], const device packed_float2 *uv [[buffer(2)]],
      constant float4 &c [[buffer(3)]], constant float4 &part [[buffer(4)]], constant float4 &extra [[buffer(5)]]) {
        float3 local = float3(p[id]) * extra.w + extra.xyz;
        float3 v = rotate(local,c); float w = c.z-v.z;
        Out o; o.position=float4(v.x*1.8/c.w,v.y*1.8,(w-0.1)*100.0/99.9,w);
        o.normal=rotate(float3(n[id]),c); o.uv=float2(uv[id]);
        o.color=part.xyz; o.highlight=part.w; return o;
    }
    fragment float4 overlay_fragment(Out in [[stage_in]]) {
        float light=0.3+0.7*abs(dot(normalize(in.normal),normalize(float3(0.4,0.7,1))));
        float3 color = mix(in.color, float3(1.0), in.highlight * 0.25);
        if (in.highlight > 0.5) color *= 1.12;
        return float4(color*light,1);
    }
    """
}

extension OverlayToneToken {
    public var metalRGB: SIMD3<Float> {
        switch self {
        case .ink: return SIMD3(0.09, 0.14, 0.11)
        case .mint: return SIMD3(0.35, 0.80, 0.72)
        case .amber: return SIMD3(0.92, 0.64, 0.10)
        case .coral: return SIMD3(0.91, 0.34, 0.30)
        case .sky: return SIMD3(0.16, 0.56, 0.92)
        case .violet: return SIMD3(0.53, 0.35, 0.88)
        case .grey: return SIMD3(0.42, 0.47, 0.45)
        }
    }
}

/// No caller can admit a third live stage through this store. Same-id replacement reuses the view.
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
        if let existing = stages[id] {
            try existing.replaceScene(scene, frame: frame, interactive: interactive)
            return existing
        }
        let stage = try OverlayMetalStageView(frame: frame, scene: scene, interactive: interactive)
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
