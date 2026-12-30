import AppKit
import Combine
import CoreImage
import ImageIO
import SoftmaxCore
import UniformTypeIdentifiers

/// Decodes at most 4096 pixels on either edge before any editable bitmap is allocated.
/// ImageIO applies EXIF orientation once; recipe coordinates refer to that oriented image.
enum ImageEditorRenderer {
    static func decode(_ data: Data) throws -> CGImage {
        guard let source = CGImageSourceCreateWithData(data as CFData, nil),
              let image = CGImageSourceCreateThumbnailAtIndex(source, 0, [
                kCGImageSourceCreateThumbnailFromImageAlways: true,
                kCGImageSourceCreateThumbnailWithTransform: true,
                kCGImageSourceThumbnailMaxPixelSize: 4096,
                kCGImageSourceShouldCacheImmediately: true
              ] as CFDictionary) else { throw URLError(.cannotDecodeContentData) }
        return image
    }

    static func render(_ original: CGImage, recipe: DisplayImageEdit) throws -> NSImage {
        try recipe.validate()
        let width = CGFloat(original.width), height = CGFloat(original.height)
        let crop = CGRect(x: recipe.crop.x * width, y: recipe.crop.y * height,
                          width: recipe.crop.width * width, height: recipe.crop.height * height)
        let outWidth = min(CGFloat(recipe.outputWidth ?? Int(crop.width.rounded(.up))), 4096)
        let scale = min(outWidth / crop.width, 4096 / crop.height)
        // Positive finite recipe coordinates can still overflow when divided (for
        // example a subnormal crop). Fail before allocating an AppKit image or
        // installing a non-finite transform in its drawing context.
        guard scale.isFinite, scale > 0 else { throw DisplaySurfaceError.invalidImageEdit }
        let size = NSSize(width: max(1, (crop.width * scale).rounded()), height: max(1, (crop.height * scale).rounded()))
        guard size.width.isFinite, size.height.isFinite,
              (size.width / crop.width).isFinite, (size.height / crop.height).isFinite else {
            throw DisplaySurfaceError.invalidImageEdit
        }
        let source = NSImage(cgImage: original, size: NSSize(width: width, height: height))
        let context = CIContext(options: [.cacheIntermediates: false])
        let result = NSImage(size: size, flipped: true) { _ in
            guard let cg = NSGraphicsContext.current?.cgContext else { return false }
            cg.scaleBy(x: size.width / crop.width, y: size.height / crop.height)
            cg.translateBy(x: -crop.minX, y: -crop.minY)
            source.draw(in: CGRect(x: 0, y: 0, width: width, height: height), from: .zero,
                        operation: .copy, fraction: 1, respectFlipped: true, hints: nil)
            // Redactions sample only the original; later strokes never reveal source underneath.
            for item in recipe.annotations {
                let r = CGRect(x: item.rect.x * width, y: item.rect.y * height,
                               width: item.rect.width * width, height: item.rect.height * height)
                let line = max(2, min(width, height) / 200)
                NSColor.systemRed.setStroke()
                switch item.kind {
                case .box:
                    let path = NSBezierPath(rect: r); path.lineWidth = line; path.stroke()
                case .arrow:
                    let path = NSBezierPath(); path.lineWidth = line
                    path.move(to: r.origin); path.line(to: NSPoint(x: r.maxX, y: r.maxY))
                    let angle = atan2(r.height, r.width), length = max(12, line * 6)
                    for delta in [-0.5, 0.5] as [CGFloat] {
                        path.move(to: NSPoint(x: r.maxX - length * cos(angle + delta), y: r.maxY - length * sin(angle + delta)))
                        path.line(to: NSPoint(x: r.maxX, y: r.maxY))
                    }
                    path.stroke()
                case .text:
                    NSColor.black.setFill(); r.fill()
                    (item.text ?? "").draw(in: r.insetBy(dx: line, dy: line), withAttributes: [
                        .font: NSFont.systemFont(ofSize: max(12, r.height / 3)), .foregroundColor: NSColor.white])
                case .blur, .pixelate:
                    let ci = CIImage(cgImage: original)
                    let filtered = item.kind == .blur
                        ? ci.clampedToExtent().applyingFilter("CIGaussianBlur", parameters: [kCIInputRadiusKey: 24])
                        : ci.applyingFilter("CIPixellate", parameters: [kCIInputScaleKey: 32])
                    // Core Image has a bottom-left origin; the editor has a top-left origin.
                    let region = CGRect(x: r.minX, y: height - r.maxY, width: r.width, height: r.height)
                    guard let redacted = context.createCGImage(filtered, from: region) else { return false }
                    NSImage(cgImage: redacted, size: r.size).draw(in: r, from: .zero,
                        operation: .copy, fraction: 1, respectFlipped: true, hints: nil)
                }
            }
            return true
        }
        // Materialize now, not inside a later drag or pasteboard callback.
        guard let tiff = result.tiffRepresentation, let bitmap = NSBitmapImageRep(data: tiff),
              let png = bitmap.representation(using: .png, properties: [:]), let image = NSImage(data: png)
        else { throw URLError(.cannotDecodeContentData) }
        return image
    }

    static func png(_ image: NSImage) -> Data? {
        guard let tiff = image.tiffRepresentation, let bitmap = NSBitmapImageRep(data: tiff) else { return nil }
        return bitmap.representation(using: .png, properties: [:])
    }
}

// Shared serial executor bounds bitmap work across editor windows. Each session keeps
// only one active request and one replaceable pending request, not a task per edit.
private enum ImageEditorExecutor {
    static let queue = DispatchQueue(label: "softmax.image-editor", qos: .userInitiated)
    static func run(_ request: ImageEditorSession.Request,
                    render: @escaping ImageEditorSession.Render) async -> Result<ImageEditorSession.Output, Error> {
        await withCheckedContinuation { continuation in
            queue.async {
                continuation.resume(returning: Result {
                    try autoreleasepool {
                        switch request {
                        case .decode(let data, _): return .decoded(try ImageEditorRenderer.decode(data))
                        case .render(let image, let recipe, _, _):
                            let preview = try render(image, recipe)
                            guard let png = ImageEditorRenderer.png(preview) else { throw URLError(.cannotDecodeContentData) }
                            return .rendered(preview, png)
                        }
                    }
                })
            }
        }
    }
}

@MainActor final class ImageEditorSession: ObservableObject {
    // The session retains this closure while the serial executor uses it off-main.
    // Require sendable captures rather than transferring a main-actor-owned closure.
    typealias Render = @Sendable (CGImage, DisplayImageEdit) throws -> NSImage
    enum Request {
        case decode(Data, UUID)
        case render(CGImage, DisplayImageEdit, UUID, UUID)
        var generation: UUID {
            switch self { case .decode(_, let g), .render(_, _, let g, _): return g }
        }
    }
    enum Output { case decoded(CGImage), rendered(NSImage, Data) }
    @Published private(set) var recipe: DisplayImageEdit
    @Published private(set) var preview: NSImage?
    @Published private(set) var original: CGImage?
    @Published private(set) var failed = false
    @Published private(set) var busy = false
    private(set) var previewPNG: Data?
    private(set) var revision = UUID()
    private var publishedRevision: UUID?
    private var history: [DisplayImageEdit] = []
    private var task: Task<Void, Never>?
    private var generation = UUID()
    private var pending: Request?
    private(set) var working = false
    private let render: Render
    init(recipe: DisplayImageEdit = .init(), original: CGImage? = nil,
         render: @escaping Render = ImageEditorRenderer.render) {
        self.recipe = recipe; self.original = original; self.render = render
        if original != nil { refresh() }
    }
    deinit { task?.cancel() }
    var canExport: Bool { !busy && !failed && publishedRevision == revision && previewPNG != nil }
    func exportPNG(for token: UUID) -> Data? { canExport && token == revision ? previewPNG : nil }

    func open(_ url: URL, policy: DisplayURLPolicy) {
        task?.cancel(); let token = UUID(); generation = token
        revision = UUID(); pending = nil; original = nil; history.removeAll()
        busy = false; failed = false
        guard policy.allowsNavigation(to: url) else { failed = true; return }
        busy = true
        task = Task { [weak self] in
            do {
                let data = try await ImageSurfaceLoader.load(url, policy: policy)
                guard let self, self.generation == token, !Task.isCancelled else { return }
                self.enqueue(.decode(data, token))
            } catch {
                guard let self, self.generation == token, !Task.isCancelled else { return }
                self.failed = true; self.busy = false
            }
        }
    }
    func replace(_ value: DisplayImageEdit) {
        guard (try? value.validate()) != nil else { return }
        history.append(recipe); if history.count > 50 { history.removeFirst() }
        recipe = value; refresh()
    }
    func undo() { if let prior = history.popLast() { recipe = prior; refresh() } }
    var canUndo: Bool { !history.isEmpty }
    func release() {
        generation = UUID(); revision = UUID(); task?.cancel(); task = nil; pending = nil
        original = nil; preview = nil; previewPNG = nil; publishedRevision = nil
        history.removeAll(); busy = false; failed = false
    }
    func retry() { refresh() }
    private func refresh() {
        revision = UUID(); failed = false
        guard let original else { return }
        busy = true
        enqueue(.render(original, recipe, generation, revision))
    }
    private func enqueue(_ request: Request) {
        pending = request
        startNext()
    }
    private func startNext() {
        guard !working, let request = pending else { return }
        pending = nil; working = true
        let render = render
        Task { [weak self] in
            let result = await ImageEditorExecutor.run(request, render: render)
            guard let self else { return }
            self.working = false
            if request.generation == self.generation {
                switch request {
                case .decode:
                    switch result {
                    case .success(.decoded(let image)): self.original = image; self.refresh()
                    default: self.failed = true; self.busy = false
                    }
                case .render(_, _, _, let revision) where revision == self.revision:
                    switch result {
                    case .success(.rendered(let image, let png)):
                        self.preview = image; self.previewPNG = png; self.publishedRevision = revision
                        self.failed = false
                    default: self.failed = true
                    }
                    self.busy = false
                default: break
                }
            }
            self.startNext()
        }
    }
}
