import Foundation
import Metal
import simd

/// Everything a bear needs, loaded once and shared by every view that shows it.
public final class BearAssets {
    public let device: MTLDevice
    public let behaviors: BearBehaviors, schemes: BearSchemes, props: BearProps
    public let bears: [(file: String, number: Int, name: String)]
    let allocator: BearMetalAllocator
    let folder: URL
    let propV, propI: MTLBuffer
    let pipes: Pipelines
    private var cache: [Int: BearGPU] = [:]

    /// `folder` holds the .bear files, props.bear, behaviors.json and schemes.json.
    public convenience init(folder: URL, device: MTLDevice? = MTLCreateSystemDefaultDevice()) throws {
        try self.init(folder: folder, device: device, allocator: BearMetalAllocator())
    }
    init(folder: URL, device: MTLDevice?, allocator: BearMetalAllocator) throws {
        self.allocator = allocator
        guard let d = device else { throw BearError.metal("no GPU") }
        self.device = d; self.folder = folder
        behaviors = try BearBehaviors(url: folder.appending(path: "behaviors.json")); schemes = try BearSchemes(url: folder.appending(path: "schemes.json")); props = try BearProps(url: folder.appending(path: "props.bear"))
        propV = try allocator.buffer(d, data: props.vertices); propI = try allocator.buffer(d, data: props.indices)
        pipes = try Pipelines(d, allocator)
        let files = try FileManager.default.contentsOfDirectory(atPath: folder.path).filter { $0.hasSuffix(".bear") && $0 != "props.bear" }.sorted()
        bears = files.compactMap { f in let p = f.dropLast(5).split(separator: "-", maxSplits: 1); return p.count == 2 ? Int(p[0]).map { (f, $0, p[1].prefix(1).uppercased() + p[1].dropFirst()) } : nil }
    }
    func bear(_ n: Int) throws -> BearGPU {
        if let b = cache[n] { return b }
        guard let f = bears.first(where: { $0.number == n }) else { throw BearError.missing("bear \(n)") }
        let b = try BearGPU(BearModel(url: folder.appending(path: f.file)), device, allocator); cache[n] = b; return b
    }
}

final class BearGPU {
    let model: BearModel, v, i, morph: MTLBuffer, tex: MTLTexture
    init(_ m: BearModel, _ d: MTLDevice, _ allocator: BearMetalAllocator) throws {
        model = m
        v = try allocator.buffer(d, data: m.vertices); i = try allocator.buffer(d, data: m.indices); morph = try allocator.buffer(d, data: m.morphs)
        let w = m.h.tex, t = MTLTextureDescriptor.texture2DDescriptor(pixelFormat: .rgba8Unorm, width: w, height: w, mipmapped: true); t.mipmapLevelCount = 3; t.usage = .shaderRead
        tex = try allocator.texture(d, t)
        var px = [UInt8](m.texture), n = w
        for l in 0..<3 {   // box-filtered mips made here, so no command queue is needed to load
            tex.replace(region: MTLRegionMake2D(0, 0, n, n), mipmapLevel: l, withBytes: px, bytesPerRow: n * 4)
            let h = n / 2; var q = [UInt8](repeating: 0, count: h * h * 4)
            for y in 0..<h { for x in 0..<h { for c in 0..<4 { let a = (y * 2 * n + x * 2) * 4 + c; q[(y * h + x) * 4 + c] = UInt8((Int(px[a]) + Int(px[a + 4]) + Int(px[a + n * 4]) + Int(px[a + n * 4 + 4]) + 2) / 4) } } }
            px = q; n = h
        }
    }
}

final class Pipelines {
    let bear, fur, prop, ground, shadow: MTLRenderPipelineState, depth, noDepth: MTLDepthStencilState
    static let color = MTLPixelFormat.bgra8Unorm, z = MTLPixelFormat.depth32Float, samples = 4
    init(_ d: MTLDevice, _ allocator: BearMetalAllocator) throws {
        let lib = try d.makeLibrary(source: shaderSource, options: nil)
        func make(_ v: String, _ f: String?, blend: Bool = false, a2c: Bool = false) throws -> MTLRenderPipelineState {
            let p = MTLRenderPipelineDescriptor(); p.label = v; p.vertexFunction = lib.makeFunction(name: v); p.depthAttachmentPixelFormat = Self.z
            if let f {
                p.fragmentFunction = lib.makeFunction(name: f); p.rasterSampleCount = Self.samples; p.isAlphaToCoverageEnabled = a2c; p.isAlphaToOneEnabled = a2c
                let c = p.colorAttachments[0]!; c.pixelFormat = Self.color
                if blend { c.isBlendingEnabled = true; c.sourceRGBBlendFactor = .one; c.sourceAlphaBlendFactor = .one; c.destinationRGBBlendFactor = .oneMinusSourceAlpha; c.destinationAlphaBlendFactor = .oneMinusSourceAlpha }
            }
            return try d.makeRenderPipelineState(descriptor: p)
        }
        bear = try make("bearVertex", "bearFragment"); fur = try make("furVertex", "furFragment", a2c: true); prop = try make("propVertex", "propFragment"); ground = try make("groundVertex", "groundFragment", blend: true); shadow = try make("shadowVertex", nil)
        let s = MTLDepthStencilDescriptor(); s.depthCompareFunction = .lessEqual; s.isDepthWriteEnabled = true; depth = try allocator.depth(d, s)
        let q = MTLDepthStencilDescriptor(); q.depthCompareFunction = .always; noDepth = try allocator.depth(d, q)
    }
}

/// One bear on screen: a player, a rig and the buffers to draw it. Not thread-safe; use it from one thread.
public final class BearRenderer {
    public let assets: BearAssets
    public private(set) var player: BearPlayer
    public private(set) var bearNumber: Int
    public private(set) var schemeName = "original"
    /// Draws the soft shadow under the bear.
    public var groundShadow = true
    /// Most fur layers to draw. Fewer are used at small sizes.
    public var maxShells = 22
    private var gpu: BearGPU, rig: Rig, pal: Palette
    private var palBuf, propPal: MTLBuffer
    private var ring: [MTLBuffer] = [], slot = 0
    private let gate = DispatchSemaphore(value: 3)
    private var msaa: MTLTexture?, zbuf: MTLTexture?, shadowMap: MTLTexture
    private static let shadowSize = 512, propCap = 96, frameBytes = 1024, nodeBytes = 112

    public init(assets: BearAssets, bear: Int, scheme: String = "original") throws {
        self.assets = assets; bearNumber = bear; gpu = try assets.bear(bear); rig = Rig(gpu.model.h, assets.behaviors)
        player = BearPlayer(assets.behaviors, points: gpu.model.h.points, num: bear, skip: Set(gpu.model.h.skipProps)); pal = Palette(gpu.model.h, nil)
        let d = assets.device, a = assets.allocator; palBuf = try a.buffer(d, length: 16 * 32); propPal = try a.buffer(d, length: 16 * max(1, assets.props.h.palette.count))
        ring = try (0..<3).map { _ in try a.buffer(d, length: Self.frameBytes + (Rig.nodeCount + Self.propCap) * 256 + 4096) }
        let t = MTLTextureDescriptor.texture2DDescriptor(pixelFormat: Pipelines.z, width: Self.shadowSize, height: Self.shadowSize, mipmapped: false); t.usage = [.renderTarget, .shaderRead]; t.storageMode = .private; shadowMap = try a.texture(d, t)
        try setScheme(scheme)
    }
    /// Swaps the bear and keeps the scheme and the state it was in.
    public func setBear(_ n: Int) throws {
        guard n != bearNumber else { return }
        let base = player.baseName, level = player.level, gaze = player.gaze
        gpu = try assets.bear(n); bearNumber = n; rig = Rig(gpu.model.h, assets.behaviors)
        player = BearPlayer(assets.behaviors, points: gpu.model.h.points, num: n, skip: Set(gpu.model.h.skipProps), base: base.hasPrefix("thinking") || base == "searching" ? "thinking" : base)
        player.level = level; player.gaze = gaze; try setScheme(schemeName)
    }
    public func setScheme(_ name: String) throws {
        let next = Palette(gpu.model.h, assets.schemes[name]), d = assets.device
        var c = next.colors.map { SIMD4<Float>($0, 1) }; c += [SIMD4<Float>](repeating: .one, count: 32 - c.count)
        let q = assets.props.h.palette.map { SIMD4<Float>(Palette.prop($0, mono: next.mono), 1) }
        let colors = try assets.allocator.buffer(d, data: c.withUnsafeBytes { Data($0) })
        let props = try assets.allocator.buffer(d, data: q.withUnsafeBytes { Data($0) })
        // Publish together; frames in flight keep the previous buffers.
        palBuf = colors; propPal = props; pal = next; schemeName = name
    }
    /// The scheme's own backdrop colour, sRGB 0...1, for previews.
    public var backdrop: SIMD3<Double> { pal.backdrop }
    /// Starts again from a calm idle.
    public func reset() { player = BearPlayer(assets.behaviors, points: gpu.model.h.points, num: bearNumber, skip: Set(gpu.model.h.skipProps)) }
    /// A settled pose for Reduce Motion: the behaviour a moment in, or a one-shot at its high point. Time does not move after this.
    public func settle(_ name: String, at seconds: Double? = nil) {
        let b = assets.behaviors.find(name, bear: bearNumber)
        let gaze = player.gaze; reset(); player.gaze = gaze; player.setBase(b.loop ? name : "idle")
        for _ in 0..<480 { player.step() }
        if !b.loop { player.play(name) }
        for _ in 0..<Int((seconds ?? min(b.length * 0.45, 2.4)) * 240) { player.step() }
    }

    // MARK: drawing
    private func f4(_ v: V3, _ w: Double = 0) -> SIMD4<Float> { SIMD4<Float>(SIMD4<Double>(v, w)) }
    private func look(_ e: V3, _ at: V3) -> M4 {
        let f = simd_normalize(at - e), s = simd_normalize(simd_cross(f, V3(0, 0, 1))), u = simd_cross(s, f)
        return M4(SIMD4(s.x, u.x, -f.x, 0), SIMD4(s.y, u.y, -f.y, 0), SIMD4(s.z, u.z, -f.z, 0), SIMD4(-simd_dot(s, e), -simd_dot(u, e), simd_dot(f, e), 1))
    }
    private func write(_ m: M4, _ p: UnsafeMutableRawPointer) {
        let q = p.bindMemory(to: SIMD4<Float>.self, capacity: 7)
        q[0] = SIMD4<Float>(m.columns.0); q[1] = SIMD4<Float>(m.columns.1); q[2] = SIMD4<Float>(m.columns.2); q[3] = SIMD4<Float>(m.columns.3)
        let a = V3(m.columns.0.x, m.columns.0.y, m.columns.0.z), b = V3(m.columns.1.x, m.columns.1.y, m.columns.1.z), c = V3(m.columns.2.x, m.columns.2.y, m.columns.2.z)
        let k = 1 / max(1e-30, simd_dot(a, simd_cross(b, c)))   // inverse transpose
        q[4] = f4(simd_cross(b, c) * k * 1e-3); q[5] = f4(simd_cross(c, a) * k * 1e-3); q[6] = f4(simd_cross(a, b) * k * 1e-3)
    }
    /// Draws the current pose. Call `player.advance` first. The target must be bgra8Unorm; the result is premultiplied, on clear.
    /// `clear` fills the background instead, for previews.
    public func draw(into target: MTLTexture, commandBuffer cb: MTLCommandBuffer, clear: SIMD3<Double>? = nil) throws {
        gate.wait(); let g = gate; var encoded = false
        defer { if !encoded { g.signal() } }
        let P = rig.pose(player.out, props: player.props), h = gpu.model.h, w = target.width, ht = target.height, d = assets.device
        if msaa?.width != w || msaa?.height != ht {
            func tex(_ f: MTLPixelFormat) throws -> MTLTexture {
                let t = MTLTextureDescriptor.texture2DDescriptor(pixelFormat: f, width: w, height: ht, mipmapped: false); t.textureType = .type2DMultisample; t.sampleCount = Pipelines.samples; t.usage = .renderTarget
                t.storageMode = d.supportsFamily(.apple1) ? .memoryless : .private; return try assets.allocator.texture(d, t)
            }
            let color = try tex(Pipelines.color), depth = try tex(Pipelines.z)
            msaa = color; zbuf = depth
        }
        // camera: the framing of lib/stage.py, fitted to the shorter side
        let top = h.rig.top + max(h.camera.headroom, 1), H = max(top + 0.22, h.camera.minw), cz = (top - 0.22) / 2, dist = H * 80 / 36 + 0.9, eye = V3(0, -dist, cz + dist * 0.075), asp = Double(w) / Double(ht), t = 18.0 / 80
        let (sx, sy) = asp >= 1 ? (1 / (t * asp), 1 / t) : (1 / t, asp / t), n = dist - 4, f = dist + 5
        let proj = M4(SIMD4(sx, 0, 0, 0), SIMD4(0, sy, 0, 0), SIMD4(0, 0, f / (n - f), -1), SIMD4(0, 0, n * f / (n - f), 0)), vp = proj * look(eye, V3(0, 0, cz))
        let kp = V3(-3.4, -4.6, 6), kd = simd_length(kp - V3(0, 0, 1.5)), ls = 1 / tan(asin(2.35 / kd)), lp = M4(SIMD4(ls, 0, 0, 0), SIMD4(0, ls, 0, 0), SIMD4(0, 0, (kd + 3) / -6, -1), SIMD4(0, 0, (kd - 3) * (kd + 3) / -6, 0)), lvp = lp * look(kp, V3(0, 0, 1.5))
        // uniforms, in the order of struct Frame
        slot = (slot + 1) % 3; let buf = ring[slot], raw = buf.contents(); var U: [SIMD4<Float>] = []; U.reserveCapacity(64)
        for m in [vp, lvp] { for c in [m.columns.0, m.columns.1, m.columns.2, m.columns.3] { U.append(SIMD4<Float>(c)) } }
        U.append(f4(eye))
        let L = h.look, bg = pal.background, bk = SIMD3<Float>(pow(bg.x, Float(L.bgk)), pow(bg.y, Float(L.bgk)), pow(bg.z, Float(L.bgk)))
        U.append(SIMD4((bk * 0.5 + 0.5) * Float(L.ambient), 0)); U.append(SIMD4(bk * 0.85, 0))
        let lights: [(V3, V3, Double, Double, String)] = [(kp, V3(0, 0, 1.5), 2.6, 560, "#fff2e2"), (V3(4.2, -5, 2.6), V3(0, 0, 1.5), 4, 130, L.fill), (V3(3.2, 2.6, 4.6), V3(0, 0, 2), 1.8, 300, L.rim), (V3(-3.4, 2.4, 3.6), V3(0, 0, 1.8), 1.6, 150, L.rim)]
        for l in lights { U.append(f4(l.0, l.3 * L.light / .pi)) }
        for l in lights { let c = linear(rgb(l.4)), y = simd_dot(c, SIMD3(0.2126, 0.7152, 0.0722)); U.append(SIMD4(pal.mono ? c * 0.3 + y * 0.7 : c, Float(l.2))) }   // black and white stays neutral
        for l in lights { U.append(f4(simd_normalize(l.1 - l.0))) }
        for b in P.balls { U.append(SIMD4<Float>(b)) }
        U.append(SIMD4(P.morph[0], P.morph[1], P.morph[2], P.morph[3])); U.append(SIMD4(P.morph[4], P.morph[5], P.morph[6], P.morph[7]))
        let px = Double(min(w, ht)) / H, len = h.fur["len"] ?? 0, shells = len > 0 ? min(maxShells, max(3, Int((len * px * 1.1).rounded(.up)) + 2)) : 0, S = Self.surface(h.kind)
        U.append(SIMD4(Float(pal.ri), Float(pal.rp), Float(((h.kind == "boucle" ? (h.fur["n"] ?? 0) * 0.6 : h.fur["clump"] ?? 0) / 25).squareRoot()), len > 0 ? 0 : 1)); U.append(SIMD4(Float(len), Float(((h.fur["n"] ?? 0) / 25).squareRoot()), Float(h.fur["gain"] ?? 1.7), Float(shells))); U.append(S)
        U.append(SIMD4(Float(px), Float(pal.mainLum), Float(min(1.2, h.fur["bend"] ?? 0)), Float(h.roles.firstIndex(of: "iris") ?? 0)))
        U.append(SIMD4(Float(bitPattern: UInt32(h.morph.first)), Float(bitPattern: UInt32(h.morph.count)), 0, 0))
        for a in P.arms { U.append(f4(a.elbowRest)); U.append(f4(a.elbow, a.stretch)); U.append(SIMD4<Float>(a.upper.vector)); U.append(SIMD4<Float>(a.lower.vector)) }
        precondition(U.count * 16 <= Self.frameBytes); U.withUnsafeBytes { raw.copyMemory(from: $0.baseAddress!, byteCount: $0.count) }
        for (i, m) in P.nodes.enumerated() { write(m, raw + Self.frameBytes + i * Self.nodeBytes) }
        let propAt = Self.frameBytes + (Rig.nodeCount * Self.nodeBytes + 255) / 256 * 256, props = P.props.prefix(Self.propCap)
        for (i, p) in props.enumerated() { write(p.m, raw + propAt + i * 256) }

        func bind(_ e: MTLRenderCommandEncoder) { e.setVertexBuffer(gpu.v, offset: 0, index: 0); e.setVertexBuffer(buf, offset: 0, index: 1); e.setVertexBuffer(buf, offset: Self.frameBytes, index: 2); e.setVertexBuffer(gpu.morph, offset: 0, index: 3) }
        func group(_ e: MTLRenderCommandEncoder, _ k: String, _ copies: Int = 1) { if let r = h.index[k], r[1] > 0, copies > 0 { e.drawIndexedPrimitives(type: .triangle, indexCount: r[1], indexType: .uint32, indexBuffer: gpu.i, indexBufferOffset: r[0] * 4, instanceCount: copies) } }
        let sd = MTLRenderPassDescriptor(); sd.depthAttachment.texture = shadowMap; sd.depthAttachment.loadAction = .clear; sd.depthAttachment.clearDepth = 1; sd.depthAttachment.storeAction = .store
        guard let shadowEncoder = cb.makeRenderCommandEncoder(descriptor: sd) else { throw BearError.metal("shadow encoder") }
        do { let e = shadowEncoder; e.label = "Bear shadow"; e.setRenderPipelineState(assets.pipes.shadow); e.setDepthStencilState(assets.pipes.depth); bind(e); group(e, "base"); group(e, "fur"); e.endEncoding() }
        let rd = MTLRenderPassDescriptor(), c = rd.colorAttachments[0]!; c.texture = msaa; c.resolveTexture = target; c.loadAction = .clear; c.storeAction = .multisampleResolve; c.clearColor = clear.map { MTLClearColor(red: $0.x, green: $0.y, blue: $0.z, alpha: 1) } ?? MTLClearColor(red: 0, green: 0, blue: 0, alpha: 0)
        rd.depthAttachment.texture = zbuf; rd.depthAttachment.loadAction = .clear; rd.depthAttachment.clearDepth = 1; rd.depthAttachment.storeAction = .dontCare
        guard let e = cb.makeRenderCommandEncoder(descriptor: rd) else { throw BearError.metal("bear encoder") }
        e.label = "Bear"; e.setFrontFacing(.counterClockwise)
        if groundShadow {
            var gd = SIMD4<Float>(Float(P.shiftX), -0.2, Float(1.15 + P.lift * 0.4), Float(0.42 / (1 + P.lift * 3)))
            e.setRenderPipelineState(assets.pipes.ground); e.setDepthStencilState(assets.pipes.noDepth); e.setVertexBuffer(buf, offset: 0, index: 1); e.setVertexBytes(&gd, length: 16, index: 2); e.setFragmentBytes(&gd, length: 16, index: 2); e.drawPrimitives(type: .triangleStrip, vertexStart: 0, vertexCount: 4)
        }
        e.setDepthStencilState(assets.pipes.depth); e.setFragmentBuffer(buf, offset: 0, index: 1); e.setFragmentBuffer(buf, offset: Self.frameBytes, index: 2); e.setFragmentTexture(gpu.tex, index: 0); e.setFragmentTexture(shadowMap, index: 1); e.setVertexTexture(shadowMap, index: 1)
        if !props.isEmpty {
            e.setRenderPipelineState(assets.pipes.prop); e.setVertexBuffer(assets.propV, offset: 0, index: 0); e.setVertexBuffer(buf, offset: 0, index: 1); e.setFragmentBuffer(propPal, offset: 0, index: 4)
            for (i, p) in props.enumerated() { guard let r = assets.props.h.meshes[p.mesh], r[1] > 0 else { continue }; e.setVertexBuffer(buf, offset: propAt + i * 256, index: 2); e.drawIndexedPrimitives(type: .triangle, indexCount: r[1], indexType: .uint32, indexBuffer: assets.propI, indexBufferOffset: r[0] * 4) }
        }
        bind(e); e.setFragmentBuffer(palBuf, offset: 0, index: 4)
        if shells > 0 { e.setCullMode(.back); e.setRenderPipelineState(assets.pipes.fur); group(e, h.index["shell"].map { $0[1] > 0 } == true ? "shell" : "fur", shells) }
        e.setCullMode(.back); e.setRenderPipelineState(assets.pipes.bear); group(e, "fur"); group(e, "eye"); e.setCullMode(.none); group(e, "base")
        e.endEncoding()
        cb.addCompletedHandler { _ in g.signal() }; encoded = true
    }
    /// Roughness, coat, sheen and light bleed for each cloth, after lib/mats.py.
    private static func surface(_ kind: String) -> SIMD4<Float> {
        switch kind {
        case "clay": return SIMD4(0.52, 0, 0, 0.1)
        case "vinyl": return SIMD4(0.3, 0.8, 0, 0.06)
        case "mochi": return SIMD4(0.48, 0, 0.25, 0.22)
        case "knit": return SIMD4(0.9, 0, 0.4, 0)
        case "cord": return SIMD4(0.85, 0, 0.6, 0)
        case "flock": return SIMD4(1, 0, 0.8, 0)
        case "boucle": return SIMD4(0.94, 0, 0.3, 0)
        case "felt": return SIMD4(0.95, 0, 0.5, 0)
        default: return SIMD4(0.95, 0, 0.3, 0)
        }
    }
}
