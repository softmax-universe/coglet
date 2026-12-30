import AppKit
import CoreText
import SoftmaxCore
import SwiftUI
import UniformTypeIdentifiers

struct WhiteboardSurfaceView: View {
    @ObservedObject var session: WhiteboardSession
    @State private var tool = WhiteboardCanvas.Tool.draw
    @State private var note = ""
    @State private var message = ""
    @State private var zoom = 1.0
    @StateObject private var saver = WhiteboardSaveController()
    var body: some View {
        VStack(spacing: 0) {
            ScrollView(.horizontal) {
                HStack(spacing: 12) {
                    Picker("Tool", selection: $tool) {
                        ForEach(WhiteboardCanvas.Tool.allCases, id: \.self) { Text($0.rawValue).tag($0) }
                    }.frame(width: 180)
                    Button("−") { zoom = max(0.1, zoom / 1.25) }.accessibilityLabel("Zoom out")
                    Text("\(Int(zoom * 100))%").monospacedDigit()
                    Button("+") { zoom = min(8, zoom * 1.25) }.accessibilityLabel("Zoom in")
                    Button("Undo") { edit(.undo) }
                    Button("Clear") { edit(.clear) }
                    Button("Previous step") { edit(.step(max(0, session.board.step - 1))) }
                    Button("Next step") { edit(.step(min(1000, session.board.step + 1))) }
                    Text("Step \(session.board.step)")
                    Menu("Export") {
                        Button("Save PNG…") { save(png: true) }
                        Button("Save SVG…") { save(png: false) }
                    }
                    Text("Drag SVG").onDrag { provider(png: false) }
                    Text("Drag PNG").onDrag { provider(png: true) }
                }.padding(12)
            }.fixedSize(horizontal: false, vertical: true)
            HStack {
                TextField("Sticky note (then click canvas)", text: $note).textFieldStyle(.roundedBorder)
                    .accessibilityLabel("Sticky note text")
                    .onChange(of: note) { _, value in
                        if value.utf8.count > 2048 { note = String(value.prefix(256)) }
                    }
            }.padding(.horizontal, 12).padding(.bottom, 8)
            Divider()
            WhiteboardNativeCanvas(session: session, tool: tool, note: note, zoom: $zoom,
                                   message: $message)
            Text(message.isEmpty ? "Draw or circle to annotate. Pan with the Pan tool or scroll; pinch to zoom. Notes are included in the Cogent’s next snapshot." : message)
                .fixedSize(horizontal: false, vertical: true).frame(maxWidth: .infinity, alignment: .leading).padding(10)
        }.softmaxFont(SoftmaxDesignTokens.fontBody)
            .background(WhiteboardExportWindow(saver: saver))
            .onDisappear { saver.invalidate() }
    }
    private func edit(_ command: WhiteboardSession.Command) {
        do { try session.apply([command], user: true); message = "" }
        catch { message = "Cannot edit this whiteboard: it is closed or full." }
    }
    private func export(png: Bool) -> Data? {
        png ? WhiteboardPainter.png(session.board) : WhiteboardExport.svg(session.board)
    }
    private func provider(png: Bool) -> NSItemProvider {
        let item = NSItemProvider()
        guard let data = export(png: png) else { message = "Could not render export."; return item }
        item.suggestedName = png ? "Whiteboard.png" : "Whiteboard.svg"
        item.registerDataRepresentation(forTypeIdentifier: png ? UTType.png.identifier : UTType.svg.identifier,
                                         visibility: .all) { completion in completion(data, nil); return nil }
        return item
    }
    private func save(png: Bool) {
        saver.save(session: session, png: png) { message = $0 }
    }
}

// Resolve the actual hosting window, never the app's key window (which may be voice UI).
private struct WhiteboardExportWindow: NSViewRepresentable {
    let saver: WhiteboardSaveController
    func makeNSView(context: Context) -> WindowView { WindowView(saver: saver) }
    func updateNSView(_ view: WindowView, context: Context) {}
    final class WindowView: NSView {
        let saver: WhiteboardSaveController
        init(saver: WhiteboardSaveController) { self.saver = saver; super.init(frame: .zero) }
        required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }
        override func viewDidMoveToWindow() { super.viewDidMoveToWindow(); saver.attach(window) }
    }
}

@MainActor final class WhiteboardSaveController: NSObject, ObservableObject {
    typealias Present = @MainActor (NSSavePanel, NSWindow, @escaping @MainActor (URL?) -> Void) -> Void
    typealias Render = @Sendable (DisplayWhiteboard, Bool) async -> Data?
    typealias Write = @Sendable (Data, URL) async throws -> Void
    weak var window: NSWindow?
    private var generation = UUID()
    private var panel: NSSavePanel?
    private var busy = false
    private(set) var operation: Task<Void, Never>?
    private let present: Present
    private let render: Render
    private let write: Write

    init(present: @escaping Present = { panel, window, completion in
        panel.beginSheetModal(for: window) { response in
            completion(response == .OK ? panel.url : nil)
        }
    }, render: @escaping Render = { board, png in
        await Task.detached(priority: .utility) {
            // Each export owns its bitmap and thread-local graphics context. No live view is drawn.
            png ? WhiteboardPainter.png(board) : WhiteboardExport.svg(board)
        }.value
    }, write: @escaping Write = { data, url in
        try await Task.detached(priority: .utility) { try data.write(to: url, options: .atomic) }.value
    }) {
        self.present = present; self.render = render; self.write = write
        super.init()
    }
    func attach(_ window: NSWindow?) {
        guard self.window !== window else { return }
        invalidate()
        NotificationCenter.default.removeObserver(self)
        self.window = window
        if let window {
            NotificationCenter.default.addObserver(self, selector: #selector(closed),
                name: NSWindow.willCloseNotification, object: window)
        }
    }
    @objc private func closed() { invalidate(); window = nil }
    func invalidate() {
        generation = UUID(); busy = false
        let old = panel; panel = nil
        old?.cancel(nil)
    }
    func save(session: WhiteboardSession, png: Bool, report: @escaping @MainActor (String) -> Void) {
        guard !session.released, !busy, let window else { return }
        busy = true
        let token = generation
        let panel = NSSavePanel()
        self.panel = panel
        panel.allowedContentTypes = [png ? .png : .svg]
        panel.nameFieldStringValue = png ? "Whiteboard.png" : "Whiteboard.svg"
        present(panel, window) { [weak self, weak session, weak window, weak panel] url in
            guard let self, self.generation == token, let session, !session.released,
                  let window, self.window === window, self.panel === panel else { return }
            self.panel = nil
            guard let url else { self.busy = false; return }
            // Snapshot only after acceptance; cancellation does no export or file work.
            let board = session.board
            operation = Task { [weak self, weak session, weak window] in
                guard let self else { return }
                @MainActor func current() -> Bool {
                    self.generation == token && session?.released == false && window != nil && self.window === window
                }
                guard current() else { return }
                let data = await self.render(board, png)
                guard current() else { return }
                guard let data else { self.busy = false; report("Could not render export."); return }
                do {
                    try await self.write(data, url)
                    guard current() else { return }
                    self.busy = false; report("Export saved.")
                } catch {
                    guard current() else { return }
                    self.busy = false; report("Could not save export: \(error.localizedDescription)")
                }
            }
        }
    }
}

private struct WhiteboardNativeCanvas: NSViewRepresentable {
    @ObservedObject var session: WhiteboardSession
    let tool: WhiteboardCanvas.Tool
    let note: String
    @Binding var zoom: Double
    @Binding var message: String
    func makeNSView(context: Context) -> WhiteboardCanvas { WhiteboardCanvas(frame: .zero) }
    func updateNSView(_ view: WhiteboardCanvas, context: Context) {
        view.session = session; view.tool = tool; view.note = note
        view.setZoom(zoom)
        view.onZoom = { zoom = $0 }; view.onError = { message = $0 }
        view.needsDisplay = true
    }
    static func dismantleNSView(_ view: WhiteboardCanvas, coordinator: ()) {
        view.session = nil; view.onZoom = nil; view.onError = nil; view.points.removeAll()
    }
}

@MainActor final class WhiteboardCanvas: NSView {
    enum Tool: String, CaseIterable { case draw = "Draw", circle = "Circle", sticky = "Sticky", pan = "Pan" }
    weak var session: WhiteboardSession?
    var tool: Tool = .draw
    var note = ""
    var onZoom: ((Double) -> Void)?
    var onError: ((String) -> Void)?
    private(set) var zoom = 1.0
    private(set) var offset = CGPoint(x: 24, y: 24)
    var points: [DisplayWhiteboard.Point] = []
    private var previous = CGPoint.zero
    override var isFlipped: Bool { true }
    override var acceptsFirstResponder: Bool { true }
    override init(frame: NSRect) {
        super.init(frame: frame)
        setAccessibilityElement(true)
        setAccessibilityRole(.image)
        setAccessibilityLabel("Interactive whiteboard")
        setAccessibilityHelp("Use the tool picker to draw, circle, add a sticky note, or pan. Scroll to pan; pinch to zoom.")
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }
    func setZoom(_ value: Double) {
        let next = min(8, max(0.1, value))
        // Keep the centre of the viewport fixed when zooming from toolbar or trackpad.
        let centre = CGPoint(x: bounds.midX, y: bounds.midY)
        offset = CGPoint(x: centre.x - (centre.x - offset.x) * next / zoom,
                         y: centre.y - (centre.y - offset.y) * next / zoom)
        zoom = next; needsDisplay = true
    }
    func canvasPoint(_ point: CGPoint) -> DisplayWhiteboard.Point {
        .init((point.x - offset.x) / zoom, (point.y - offset.y) / zoom)
    }
    override func draw(_ dirtyRect: NSRect) {
        NSColor.white.setFill(); bounds.fill()
        guard let session, !session.released, let context = NSGraphicsContext.current?.cgContext else { return }
        context.saveGState()
        context.translateBy(x: offset.x, y: offset.y); context.scaleBy(x: zoom, y: zoom)
        WhiteboardPainter.draw(session.board, context: context)
        if points.count >= 2 {
            let preview = DisplayWhiteboard.Element(kind: tool == .circle ? .circle : .stroke, points: points, author: "user")
            WhiteboardPainter.draw(DisplayWhiteboard(elements: [preview]), context: context)
        }
        context.restoreGState()
    }
    override func mouseDown(with event: NSEvent) {
        window?.makeFirstResponder(self)
        previous = convert(event.locationInWindow, from: nil)
        guard tool != .pan else { return }
        points = [canvasPoint(previous)]
        if tool == .sticky {
            commit(.init(kind: .sticky, points: points, text: note.isEmpty ? "Note" : note))
            points.removeAll()
        }
    }
    override func mouseDragged(with event: NSEvent) {
        let position = convert(event.locationInWindow, from: nil)
        if tool == .pan {
            offset.x += position.x - previous.x; offset.y += position.y - previous.y
        } else if !points.isEmpty, tool != .sticky {
            sample(canvasPoint(position))
        }
        previous = position; needsDisplay = true
    }
    private func sample(_ point: DisplayWhiteboard.Point) {
        guard !points.isEmpty, tool == .draw || tool == .circle else { return }
        guard points.last != point else { return }
        if tool == .circle { points = [points[0], point]; return }
        points.append(point)
        // Over the element limit, drop the one interior point that changes the shape least.
        // This treats old and new parts alike; thinning by age would flatten the start.
        guard points.count > 512 else { return }
        var index = 1, least = Double.infinity
        for candidate in 1..<(points.count - 1) {
            let a = points[candidate - 1], p = points[candidate], b = points[candidate + 1]
            let dx = b.x - a.x, dy = b.y - a.y, length = dx * dx + dy * dy
            // Distance to the segment, not the infinite line, so a reversal is kept.
            let t = length > 0 ? min(1, max(0, ((p.x - a.x) * dx + (p.y - a.y) * dy) / length)) : 0
            let error = hypot(p.x - a.x - t * dx, p.y - a.y - t * dy)
            if error < least { index = candidate; least = error }
        }
        points.remove(at: index)
    }
    override func mouseUp(with event: NSEvent) {
        sample(canvasPoint(convert(event.locationInWindow, from: nil)))
        if points.count >= 2 {
            commit(.init(kind: tool == .circle ? .circle : .stroke, points: points))
        }
        points.removeAll(); needsDisplay = true
    }
    private func commit(_ element: DisplayWhiteboard.Element) {
        guard let session, !session.released else { return }
        var element = element
        element.step = min(session.board.step, 1000)
        do { try session.apply([.put(element)], user: true); onError?("") }
        catch { onError?("Cannot add annotation: canvas limit reached. Undo or clear to continue.") }
        needsDisplay = true
    }
    override func scrollWheel(with event: NSEvent) {
        offset.x -= event.scrollingDeltaX; offset.y -= event.scrollingDeltaY; needsDisplay = true
    }
    override func magnify(with event: NSEvent) { setZoom(zoom * (1 + event.magnification)); onZoom?(zoom) }
}

// AppKit bitmap drawing uses a private, thread-local NSGraphicsContext.
// These computed colors avoid sharing mutable AppKit objects across threads.
enum WhiteboardPainter {
    static var ink: NSColor { NSColor(srgbRed: 0.125, green: 0.129, blue: 0.141, alpha: 1) }
    static var paper: NSColor { NSColor(srgbRed: 1, green: 0.941, blue: 0.651, alpha: 1) }
    static func draw(_ board: DisplayWhiteboard, context: CGContext) {
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = NSGraphicsContext(cgContext: context, flipped: true)
        defer { NSGraphicsContext.restoreGraphicsState() }
        context.setLineWidth(2); context.setStrokeColor(ink.cgColor)
        for element in board.elements where element.step <= board.step {
            let rect = WhiteboardExport.shape(element)
            if board.highlighted.contains(element.id) {
                context.setFillColor(paper.cgColor)
                context.fill(WhiteboardExport.bounds(element).insetBy(dx: -5, dy: -5))
            }
            func line(_ points: [DisplayWhiteboard.Point]) {
                context.beginPath()
                context.move(to: CGPoint(x: points[0].x, y: points[0].y))
                points.dropFirst().forEach { context.addLine(to: CGPoint(x: $0.x, y: $0.y)) }
                context.strokePath()
            }
            switch element.kind {
            case .stroke: line(element.points)
            case .arrow: line(element.points); line(WhiteboardExport.arrowHead(element.points))
            case .circle: context.strokeEllipse(in: rect)
            case .box, .sticky:
                context.setFillColor(element.kind == .sticky ? paper.cgColor : NSColor.white.cgColor)
                context.fill(rect); context.stroke(rect)
            default: break
            }
            if !element.text.isEmpty {
                let textRect = WhiteboardExport.textBounds(element)
                var top = textRect.minY + 10
                for line in WhiteboardExport.textLayout(element.text) {
                    let attributed = NSAttributedString(string: line.text, attributes: [
                        NSAttributedString.Key(kCTFontAttributeName as String): CTFontCreateWithName("Menlo" as CFString, 16, nil),
                        NSAttributedString.Key(kCTForegroundColorAttributeName as String): ink.cgColor])
                    context.saveGState()
                    context.translateBy(x: textRect.minX + 12, y: top + line.ascent)
                    context.scaleBy(x: 1, y: -1)
                    context.textMatrix = .identity
                    context.textPosition = .zero
                    CTLineDraw(CTLineCreateWithAttributedString(attributed), context)
                    context.restoreGState()
                    top += line.height
                }
            }
        }
    }
    static func png(_ board: DisplayWhiteboard) -> Data? {
        let rect = WhiteboardExport.bounds(board)
        let scale = min(1, 4096 / max(rect.width, rect.height))
        let width = max(1, Int(ceil(rect.width * scale))), height = max(1, Int(ceil(rect.height * scale)))
        guard let bitmap = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: width, pixelsHigh: height,
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
            bytesPerRow: 0, bitsPerPixel: 0), let graphics = NSGraphicsContext(bitmapImageRep: bitmap) else { return nil }
        NSGraphicsContext.saveGraphicsState(); NSGraphicsContext.current = graphics
        defer { NSGraphicsContext.restoreGraphicsState() }
        let context = graphics.cgContext
        context.setFillColor(NSColor.white.cgColor); context.fill(CGRect(x: 0, y: 0, width: width, height: height))
        context.translateBy(x: 0, y: CGFloat(height)); context.scaleBy(x: scale, y: -scale)
        context.translateBy(x: -rect.minX, y: -rect.minY)
        draw(board, context: context)
        return bitmap.representation(using: .png, properties: [:])
    }
}
