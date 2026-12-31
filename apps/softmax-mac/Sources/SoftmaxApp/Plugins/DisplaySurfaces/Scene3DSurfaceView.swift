import AppKit
@preconcurrency import SceneKit
import SoftmaxCore
import SwiftUI

/// Owns one window's SceneKit graph and camera. `release()` drops every GPU-backed object.
@MainActor final class Scene3DSession: ObservableObject {
    struct Callout: Equatable { let label: String; let point: SIMD3<Double> }

    let graph = SCNScene()
    let camera = SCNNode()
    private let lights = SCNNode()
    private var content = SCNNode()
    private(set) var description: DisplayScene3D?
    private(set) var parts: [String] = []
    private(set) var released = false
    private(set) var home = SceneOrbit()
    private var flight: Task<Void, Never>?
    // The detached worker owns its graph exclusively until its single main-actor handoff.
    struct Prepared: @unchecked Sendable { let root: SCNNode }
    typealias Preparation = @Sendable (DisplayScene3D) async -> Prepared?
    private let prepare: Preparation
    private var preparation: Task<Prepared?, Never>?
    private var publication: Task<Void, Never>?
    private var generation = 0
    @Published private(set) var loading = false

    /// Also used by native tests to await a particular request, not by the UI.
    func finishPreparation() async { await publication?.value }

    private var viewport = CGSize(width: 1, height: 1)
    private var manuallySteered = false
    private var emissions: [ObjectIdentifier: Any?] = [:]
    @Published private(set) var orbit = SceneOrbit()
    @Published private(set) var callouts: [Callout] = []
    @Published private(set) var failure: String?
    weak var nativeView: SCNView?
    var reducesMotion: () -> Bool = { NSWorkspace.shared.accessibilityDisplayShouldReduceMotion }

    init(scene: DisplayScene3D, prepare: @escaping Preparation = { scene in
        build(scene).map { Prepared(root: $0) }
    }) {
        self.prepare = prepare
        let lens = SCNCamera()
        lens.fieldOfView = SceneOrbit.fieldOfView
        lens.projectionDirection = .vertical
        camera.camera = lens
        graph.rootNode.addChildNode(camera)
        graph.rootNode.addChildNode(lights)
        graph.rootNode.addChildNode(content)
        update(scene)
    }

    /// Keeps the person's view unless the model or the requested camera changed.
    /// A model that cannot be read leaves what is shown untouched.
    @discardableResult
    func update(_ scene: DisplayScene3D) -> Bool {
        guard !released else { return false }
        generation += 1
        let request = generation
        preparation?.cancel(); preparation = nil
        publication?.cancel(); publication = nil
        loading = false
        let previous = description
        let rebuild = previous == nil || previous?.model != scene.model || previous?.parts != scene.parts
        if rebuild, scene.model != nil {
            loading = true
            failure = nil
            let prepare = self.prepare
            let worker = Task.detached(priority: .userInitiated) { await prepare(scene) }
            preparation = worker
            publication = Task { @MainActor [weak self] in
                let result = await worker.value
                guard let self, !self.released, self.generation == request, !Task.isCancelled else { return }
                self.loading = false
                self.preparation = nil
                if let result {
                    self.present(scene, next: result.root, previous: previous, rebuild: true)
                } else {
                    self.failure = "This model could not be opened."
                }
            }
            return true // Accepted for preparation; failure is presented without discarding the old model.
        }
        let next = rebuild ? Self.build(scene) : nil
        if rebuild, next == nil { failure = "This model could not be opened."; return false }
        present(scene, next: next, previous: previous, rebuild: rebuild)
        return true
    }

    private func present(_ scene: DisplayScene3D, next: SCNNode?, previous: DisplayScene3D?, rebuild: Bool) {
        if let next {
            content.removeFromParentNode()
            content = next
            graph.rootNode.addChildNode(next)
            emissions = [:]
            parts = Self.names(in: next)
        }
        description = scene
        failure = nil
        if rebuild || previous?.lighting != scene.lighting { light(scene.lighting ?? .studio) }
        highlight(Set(scene.highlight ?? []))
        callouts = (scene.pins ?? []).compactMap { pin in
            if let p = pin.position, p.count == 3 { return Callout(label: pin.label, point: SIMD3(p[0], p[1], p[2])) }
            return pin.part.flatMap(bounds(of:)).map { Callout(label: pin.label, point: $0.center) }
        }
        if rebuild || previous?.camera != scene.camera {
            manuallySteered = false
            refreshHome()
            if previous == nil { apply(home) } else { fly(to: home) }
        }
    }

    private func refreshHome() {
        let focus = description?.camera?.part.flatMap(bounds(of:)) ?? Self.bounds(content)
        home = SceneOrbit.home(description?.camera, center: focus?.center ?? .zero, radius: focus?.radius ?? 1,
                               width: Double(viewport.width), height: Double(viewport.height))
    }

    /// Native view bounds exclude the HUD and caption. Never move a manually steered camera on resize.
    func resizeViewport(_ size: CGSize) {
        guard !released, size.width.isFinite, size.height.isFinite,
              size.width > 0, size.height > 0, size != viewport else { return }
        viewport = size
        refreshHome()
        if !manuallySteered {
            flight?.cancel()
            apply(home)
        }
    }

    func reset() {
        guard !released else { return }
        manuallySteered = false
        refreshHome()
        fly(to: home)
    }

    /// A gesture: it ends any fly-to in progress.
    func steer(_ change: (inout SceneOrbit) -> Void) {
        guard !released else { return }
        manuallySteered = true
        flight?.cancel()
        var next = orbit
        change(&next)
        apply(next)
    }

    private func fly(to end: SceneOrbit) {
        flight?.cancel()
        guard !released else { return }
        if reducesMotion() { apply(end); return }
        let start = orbit
        flight = Task { @MainActor [weak self] in
            for frame in 1...36 {
                try? await Task.sleep(nanoseconds: 16_000_000)
                guard !Task.isCancelled, let self else { return }
                self.apply(start.flying(to: end, progress: Double(frame) / 36))
            }
        }
    }

    private func apply(_ next: SceneOrbit) {
        orbit = next
        camera.position = Self.vector(next.position)
        camera.look(at: Self.vector(next.target))
        camera.camera?.zNear = max(next.distance * 0.01, 0.001)
        camera.camera?.zFar = max(next.distance * 100, 1000)
    }

    func release() {
        guard !released else { return }
        released = true
        generation += 1
        preparation?.cancel(); preparation = nil
        publication?.cancel(); publication = nil
        loading = false
        flight?.cancel(); flight = nil
        if let view = nativeView {
            view.isPlaying = false
            view.pointOfView = nil
            view.scene = nil
        }
        nativeView = nil
        graph.rootNode.childNodes.forEach { $0.removeFromParentNode() }
        lights.childNodes.forEach { $0.removeFromParentNode() }
        camera.camera = nil
        description = nil
        content = SCNNode()
        emissions = [:]
        parts = []
        callouts = []
    }

    private func light(_ preset: DisplayScene3D.Lighting) {
        lights.childNodes.forEach { $0.removeFromParentNode() }
        let (ambient, key, tilt): (CGFloat, CGFloat, CGFloat)
        switch preset {
        case .studio: (ambient, key, tilt) = (450, 800, -0.8)
        case .soft: (ambient, key, tilt) = (800, 300, -1.2)
        case .dramatic: (ambient, key, tilt) = (80, 1300, -0.35)
        }
        for (type, intensity) in [(SCNLight.LightType.ambient, ambient), (.directional, key)] {
            let node = SCNNode()
            node.light = SCNLight()
            node.light?.type = type
            node.light?.intensity = intensity
            node.eulerAngles = SCNVector3(tilt, 0.6, 0)
            lights.addChildNode(node)
        }
    }

    /// Highlights a named node and everything below it.
    private func highlight(_ names: Set<String>) {
        func visit(_ node: SCNNode, _ inherited: Bool) {
            let lit = inherited || node.name.map(names.contains) == true
            for material in node.geometry?.materials ?? [] {
                let key = ObjectIdentifier(material)
                if emissions[key] == nil { emissions.updateValue(material.emission.contents, forKey: key) }
                let original: Any? = emissions[key] ?? nil
                material.emission.contents = lit ? NSColor.systemOrange as Any : original
            }
            node.childNodes.forEach { visit($0, lit) }
        }
        visit(content, false)
    }

    func bounds(of name: String) -> (center: SIMD3<Double>, radius: Double)? {
        content.childNode(withName: name, recursively: true).flatMap(Self.bounds)
    }

    nonisolated static func build(_ scene: DisplayScene3D) -> SCNNode? {
        guard !Task.isCancelled else { return nil }
        let root = SCNNode()
        if let url = scene.modelURL {
            let file = url.resolvingSymlinksInPath()
            guard let data = try? Scene3DModelReader.read(file) else { return nil }
            if file.pathExtension.lowercased() == "obj" {
                // Parse geometry only. Never let OBJ's mtllib/map_* references read other files or URLs.
                guard let obj = Self.obj(data) else { return nil }
                root.addChildNode(obj)
            } else {
                // No source URL/base directory: dependencies must be inside the USDZ package.
                guard let source = SCNSceneSource(data: data, options: nil),
                      let loaded = try? source.scene(options: [.checkConsistency: true]) else { return nil }
                loaded.rootNode.childNodes.forEach { root.addChildNode($0) }
                root.enumerateHierarchy { node, _ in
                    guard let geometry = node.geometry?.copy() as? SCNGeometry else { return }
                    // Copies, so highlighting one part does not light others that share a material.
                    geometry.materials = geometry.materials.map { $0.copy() as? SCNMaterial ?? $0 }
                    node.geometry = geometry
                }
            }
            guard bounds(root) != nil else { return nil }
        }
        for part in scene.parts ?? [] {
            let geometry: SCNGeometry
            // The unit geometry's extent, so that `size` is the extent of every shape.
            var extent = SIMD3<Double>(1, 1, 1)
            switch part.shape {
            case .box: geometry = SCNBox(width: 1, height: 1, length: 1, chamferRadius: 0)
            case .sphere: geometry = SCNSphere(radius: 0.5)
            case .cylinder: geometry = SCNCylinder(radius: 0.5, height: 1)
            case .cone: geometry = SCNCone(topRadius: 0, bottomRadius: 0.5, height: 1)
            case .capsule: geometry = SCNCapsule(capRadius: 0.25, height: 1); extent = SIMD3(0.5, 1, 0.5)
            case .torus: geometry = SCNTorus(ringRadius: 0.35, pipeRadius: 0.15); extent = SIMD3(1, 0.3, 1)
            case .plane: geometry = SCNBox(width: 1, height: 0.01, length: 1, chamferRadius: 0); extent = SIMD3(1, 0.01, 1)
            }
            geometry.materials = [material(part.color)]
            let node = SCNNode(geometry: geometry)
            node.name = part.id
            if let p = part.position, p.count == 3 { node.position = vector(SIMD3(p[0], p[1], p[2])) }
            if let s = part.size, s.count == 3 { node.scale = vector(SIMD3(s[0], s[1], s[2]) / extent) }
            if let r = part.rotation, r.count == 3 { node.eulerAngles = vector(SIMD3(r[0], r[1], r[2]) * (.pi / 180)) }
            root.addChildNode(node)
        }
        return root
    }

    /// Bounded Wavefront geometry; material libraries, textures and unsupported statements are never followed.
    nonisolated static func obj(_ data: Data) -> SCNNode? {
        guard let text = String(data: data, encoding: .utf8) else { return nil }
        var vertices: [SCNVector3] = [], indices: [Int32] = []
        // Whole-model budget: flushing a group must not grant another geometry allocation budget.
        var totalIndices = 0
        let maxIndices = 600_000
        let root = SCNNode()
        var name = "model"
        func flush() {
            guard !indices.isEmpty else { return }
            // OBJ indices address the whole file. Keep each group's vertex source compact so
            // SceneKit bounds (camera framing and part pins) exclude other groups' vertices.
            var localVertices: [SCNVector3] = [], remapped: [Int32] = []
            var localIndex: [Int32: Int32] = [:]
            for index in indices {
                if localIndex[index] == nil {
                    localIndex[index] = Int32(localVertices.count)
                    localVertices.append(vertices[Int(index)])
                }
                remapped.append(localIndex[index]!)
            }
            let element = SCNGeometryElement(indices: remapped, primitiveType: .triangles)
            let geometry = SCNGeometry(sources: [SCNGeometrySource(vertices: localVertices)], elements: [element])
            geometry.materials = [material(nil)]
            let node = SCNNode(geometry: geometry); node.name = name
            root.addChildNode(node); indices = []
        }
        for line in text.split(whereSeparator: \.isNewline) {
            guard !Task.isCancelled else { return nil }
            let fields = line.split(whereSeparator: \.isWhitespace)
            guard let command = fields.first else { continue }
            switch command {
            case "v":
                guard fields.count >= 4, vertices.count < 200_000 else { return nil }
                let xyz = fields[1...3].compactMap { Double($0) }
                guard xyz.count == 3, xyz.allSatisfy({ $0.isFinite && abs($0) <= 10_000 }) else { return nil }
                vertices.append(vector(SIMD3(xyz[0], xyz[1], xyz[2])))
            case "o", "g":
                flush()
                guard root.childNodes.count < DisplayScene3D.maxParts else { return nil }
                let label = fields.dropFirst().joined(separator: " ")
                name = DisplayScene3D.validName(label) ? label : "part-\(root.childNodes.count + 1)"
            case "f":
                guard (4...257).contains(fields.count) else { return nil }
                // Fan triangulation adds n-2 triangles. Reject the whole face before allocating
                // or appending indices, including when only part of it would fit the budget.
                let addedIndices = (fields.count - 3) * 3
                guard addedIndices <= maxIndices - totalIndices else { return nil }
                totalIndices += addedIndices
                var face: [Int32] = []
                for field in fields.dropFirst() {
                    guard let token = field.split(separator: "/", omittingEmptySubsequences: false).first,
                          let raw = Int(token), raw != 0, raw >= -vertices.count, raw <= vertices.count else { return nil }
                    let index = raw > 0 ? raw - 1 : vertices.count + raw
                    face.append(Int32(index))
                }
                for i in 1..<(face.count - 1) { indices += [face[0], face[i], face[i + 1]] }
            default: break
            }
        }
        flush()
        return root.childNodes.isEmpty ? nil : root
    }

    nonisolated static func material(_ hex: String?) -> SCNMaterial {
        let value = hex.flatMap { UInt32($0.dropFirst(), radix: 16) } ?? 0x9AA5B1
        let material = SCNMaterial()
        material.diffuse.contents = NSColor(srgbRed: CGFloat((value >> 16) & 255) / 255,
            green: CGFloat((value >> 8) & 255) / 255, blue: CGFloat(value & 255) / 255, alpha: 1)
        material.emission.contents = NSColor.black
        return material
    }

    nonisolated static func names(in root: SCNNode) -> [String] {
        var seen: [String] = []
        root.enumerateHierarchy { node, stop in
            guard let name = node.name, DisplayScene3D.validName(name), !seen.contains(name) else { return }
            seen.append(name)
            if seen.count == DisplayScene3D.maxParts { stop.pointee = true }
        }
        return seen
    }

    nonisolated static func bounds(_ root: SCNNode) -> (center: SIMD3<Double>, radius: Double)? {
        var low = SIMD3<Double>(repeating: .infinity), high = SIMD3<Double>(repeating: -.infinity)
        root.enumerateHierarchy { node, _ in
            guard node.geometry != nil else { return }
            let box = node.boundingBox
            for x in [box.min.x, box.max.x] {
                for y in [box.min.y, box.max.y] {
                    for z in [box.min.z, box.max.z] {
                        let world = node.convertPosition(SCNVector3(x, y, z), to: nil)
                        let point = SIMD3(Double(world.x), Double(world.y), Double(world.z))
                        low = SIMD3(min(low.x, point.x), min(low.y, point.y), min(low.z, point.z))
                        high = SIMD3(max(high.x, point.x), max(high.y, point.y), max(high.z, point.z))
                    }
                }
            }
        }
        guard low.x <= high.x, low.y <= high.y, low.z <= high.z else { return nil }
        let half = (high - low) / 2
        return ((high + low) / 2, (half * half).sum().squareRoot())
    }

    nonisolated static func vector(_ v: SIMD3<Double>) -> SCNVector3 { SCNVector3(CGFloat(v.x), CGFloat(v.y), CGFloat(v.z)) }
}

struct Scene3DSurfaceView: View {
    @ObservedObject var session: Scene3DSession
    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            // At the 320-point window minimum, large Text size must scroll, not clip actions.
            ScrollView(.horizontal) {
                HStack(spacing: 16) {
                    Text("3D scene").softmaxFont(SoftmaxDesignTokens.fontBody, weight: .semibold)
                    Button("Reset view") { session.reset() }
                        .softmaxFont(SoftmaxDesignTokens.fontBody)
                    Text("Drag to orbit, Shift-drag to pan, scroll to zoom")
                        .softmaxFont(SoftmaxDesignTokens.fontCaption)
                }.padding(12)
            }.fixedSize(horizontal: false, vertical: true)
            Divider()
            NativeSceneSurface(session: session)
                .overlay { Scene3DPins(orbit: session.orbit, callouts: session.callouts).allowsHitTesting(false) }
                .clipped()
                .frame(minHeight: 80)
            if !caption.isEmpty { Scene3DStatusCaption(text: caption) }
        }
    }
    /// Every pin in full, so a truncated or off-screen callout can still be read.
    private var caption: String {
        ([session.loading ? "Opening 3D model…" : session.failure].compactMap { $0 } + session.callouts.map(\.label)).joined(separator: "\n")
    }
}

struct Scene3DPins: View {
    let orbit: SceneOrbit
    let callouts: [Scene3DSession.Callout]

    var body: some View {
        GeometryReader { proxy in
            let size = proxy.size
            ForEach(callouts.indices, id: \.self) { index in
                if let at = orbit.project(callouts[index].point, width: size.width, height: size.height),
                   (0...size.width).contains(at.x), (0...size.height).contains(at.y) {
                    Circle().fill(Color.accentColor).frame(width: 8, height: 8).position(x: at.x, y: at.y)
                    Scene3DCalloutLayout(point: CGPoint(x: at.x, y: at.y)) {
                        Scene3DCalloutLabel(text: callouts[index].label)
                    }
                }
            }
        }
    }
}

/// Measure the padded label in the available viewport, not a guessed caption height.
/// Layout performs measurement and placement together, including after Text size changes.
struct Scene3DCalloutLayout: Layout {
    let point: CGPoint

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        proposal.replacingUnspecifiedDimensions()
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        guard let label = subviews.first else { return }
        let inset = min(8, bounds.width / 2, bounds.height / 2)
        let available = bounds.insetBy(dx: inset, dy: inset)
        let labelProposal = ProposedViewSize(width: min(200, available.width), height: available.height)
        let size = label.sizeThatFits(labelProposal)
        let x = min(max(bounds.minX + point.x - size.width / 2, available.minX), available.maxX - size.width)
        let above = bounds.minY + point.y - 8 - size.height
        let preferredY = above >= available.minY ? above : bounds.minY + point.y + 8
        let y = min(max(preferredY, available.minY), available.maxY - size.height)
        label.place(at: CGPoint(x: x, y: y), anchor: .topLeading, proposal: labelProposal)
    }
}

struct Scene3DCalloutLabel: View {
    let text: String
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        Text(verbatim: text)
            .softmaxFont(SoftmaxDesignTokens.fontCaption)
            .lineLimit(2)
            .padding(.horizontal, 8).padding(.vertical, 4)
            // Background follows the measured text and padding, not a separate fixed-width frame.
            .background(scheme == .dark ? SoftmaxDesignTokens.Dark.surface : SoftmaxDesignTokens.Light.surface,
                        in: RoundedRectangle(cornerRadius: 6))
    }
}

final class OrbitSceneView: SCNView {
    weak var session: Scene3DSession? {
        didSet { session?.resizeViewport(bounds.size) }
    }
    override func layout() {
        super.layout()
        session?.resizeViewport(bounds.size)
    }
    override var acceptsFirstResponder: Bool { true }
    override func mouseDown(with event: NSEvent) { window?.makeFirstResponder(self) }
    override func mouseDragged(with event: NSEvent) {
        let pans = !event.modifierFlags.intersection([.shift, .option]).isEmpty
        drag(event.deltaX, event.deltaY, pans: pans)
    }
    override func rightMouseDragged(with event: NSEvent) { drag(event.deltaX, event.deltaY, pans: true) }
    override func scrollWheel(with event: NSEvent) {
        let step = event.hasPreciseScrollingDeltas ? 0.01 : 0.1
        session?.steer { $0.zoom(exp(-Double(event.scrollingDeltaY) * step)) }
    }
    override func magnify(with event: NSEvent) { session?.steer { $0.zoom(1 / (1 + Double(event.magnification))) } }
    override func keyDown(with event: NSEvent) {
        switch event.specialKey {
        case .leftArrow?: drag(-20, 0, pans: false)
        case .rightArrow?: drag(20, 0, pans: false)
        case .upArrow?: drag(0, -20, pans: false)
        case .downArrow?: drag(0, 20, pans: false)
        default:
            switch event.charactersIgnoringModifiers {
            case "+", "=": session?.steer { $0.zoom(0.85) }
            case "-": session?.steer { $0.zoom(1 / 0.85) }
            case "0": session?.reset()
            default: super.keyDown(with: event)
            }
        }
    }
    private func drag(_ dx: CGFloat, _ dy: CGFloat, pans: Bool) {
        let height = Double(bounds.height)
        session?.steer {
            if pans { $0.pan(dx: Double(dx), dy: Double(dy), viewHeight: height) }
            else { $0.orbit(dx: Double(dx), dy: Double(dy)) }
        }
    }
}

struct NativeSceneSurface: NSViewRepresentable {
    let session: Scene3DSession
    @Environment(\.colorScheme) private var scheme

    func makeNSView(context: Context) -> OrbitSceneView {
        let view = OrbitSceneView(frame: .zero, options: nil)
        view.session = session
        view.antialiasingMode = .multisampling4X
        view.setAccessibilityElement(true)
        view.setAccessibilityRole(.image)
        view.setAccessibilityLabel("3D scene. Arrow keys orbit, plus and minus zoom, zero resets the view.")
        if !session.released {
            view.scene = session.graph
            view.pointOfView = session.camera
            session.nativeView = view
        }
        return view
    }
    func updateNSView(_ view: OrbitSceneView, context: Context) {
        view.backgroundColor = scheme == .dark ? NSColor(white: 0.12, alpha: 1) : NSColor(white: 0.93, alpha: 1)
    }
    static func dismantleNSView(_ view: OrbitSceneView, coordinator: ()) {
        view.session?.release()
        view.scene = nil
    }
}

/// A scrolling status/pin transcript leaves room for the scene in a short window.
struct Scene3DStatusCaption: View {
    let text: String
    @Environment(\.colorScheme) private var scheme
    var body: some View {
        ScrollView(.vertical) {
            Text(verbatim: text)
                .softmaxFont(SoftmaxDesignTokens.fontBody)
                .foregroundStyle(scheme == .dark ? SoftmaxDesignTokens.Dark.textPrimary : SoftmaxDesignTokens.Light.textPrimary)
                .frame(maxWidth: .infinity, alignment: .leading)
                .fixedSize(horizontal: false, vertical: true)
                .padding(12)
        }
        .frame(height: 72)
        .background(scheme == .dark ? SoftmaxDesignTokens.Dark.surface : SoftmaxDesignTokens.Light.surface)
        .accessibilityLabel(text)
    }
}
