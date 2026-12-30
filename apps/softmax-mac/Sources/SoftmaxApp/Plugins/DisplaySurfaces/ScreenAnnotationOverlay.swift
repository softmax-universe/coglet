import AppKit
import SoftmaxCore

/// Never key or main, so showing marks cannot take the keyboard from the person's app.
final class ScreenAnnotationPanel: NSPanel {
    override var canBecomeKey: Bool { false }
    override var canBecomeMain: Bool { false }
    /// Each panel covers exactly its own display.
    override func constrainFrameRect(_ frameRect: NSRect, to screen: NSScreen?) -> NSRect { frameRect }
}

/// One click-through panel per display. Marks go away after their lifetime, on Escape, from the status
/// menu's Dismiss Overlay, when the displays change, or when Display surfaces is switched off.
@MainActor final class ScreenAnnotationOverlay: ScreenAnnotationHosting {
    private(set) var panels: [ScreenAnnotationPanel] = []
    var onVisibilityChanged: ((Bool) -> Void)?
    private let screens: () -> [CGRect]
    /// Escape where macOS delivers it (other apps' keys need existing Accessibility trust; never prompts).
    private let escape: any OverlayEscapeKeyMonitor
    private var expiry: Timer?
    private var animation: Timer?
    private var screenObserver: NSObjectProtocol?

    /// `screens` are AppKit frames with the primary display first.
    init(screens: @escaping () -> [CGRect] = { NSScreen.screens.map(\.frame) },
         escape: any OverlayEscapeKeyMonitor = AppKitOverlayEscapeKeyMonitor()) {
        self.screens = screens
        self.escape = escape
    }

    @discardableResult
    func show(_ annotations: ScreenAnnotations) -> Int {
        guard (try? annotations.validate()) != nil else { return 0 }
        clear()
        let displays = screens()
        guard let primaryTop = displays.first?.maxY else { return 0 }
        let visible = annotations.marks.filter { mark in
            let rect = ScreenAnnotationCanvas.globalFrame(mark.frame, target: annotations.targetFrame, primaryTop: primaryTop)
            return displays.contains { $0.intersects(rect) }
        }.count
        guard visible > 0 else { return 0 }
        let stored = UserDefaults.standard.double(forKey: "textScale")
        for (index, screen) in displays.enumerated() {
            let panel = Self.makePanel(frame: screen)
            panel.contentView = ScreenAnnotationCanvas(batch: annotations, screenFrame: screen, primaryTop: primaryTop,
                                                       textScale: [1.0, 1.3, 1.6].contains(stored) ? stored : 1,
                                                       displays: displays, displayIndex: index)
            SoftmaxWindowExclusionRegistry.shared.register(panel)
            panels.append(panel)
            panel.orderFrontRegardless() // never activates the app or makes the panel key
        }
        escape.start { [weak self] in
            guard let self, !self.panels.isEmpty else { return false }
            self.clear()
            return true
        }
        screenObserver = NotificationCenter.default.addObserver(
            forName: NSApplication.didChangeScreenParametersNotification, object: nil, queue: .main
        ) { [weak self] _ in Task { @MainActor [weak self] in self?.clear() } }
        expiry = schedule(after: annotations.lifetime, repeats: false) { [weak self] in self?.clear() }
        if annotations.marks.contains(where: { $0.kind == .pointer }),
           !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion {
            animation = schedule(after: 1 / 30, repeats: true) { [weak self] in
                self?.panels.forEach { $0.contentView?.needsDisplay = true }
            }
        }
        onVisibilityChanged?(true)
        return visible
    }

    /// `.common` modes, so marks still expire while a menu is being tracked.
    private func schedule(after interval: TimeInterval, repeats: Bool,
                          _ action: @escaping @MainActor @Sendable () -> Void) -> Timer {
        let timer = Timer(timeInterval: interval, repeats: repeats) { _ in MainActor.assumeIsolated { action() } }
        RunLoop.main.add(timer, forMode: .common)
        return timer
    }

    static func makePanel(frame: CGRect) -> ScreenAnnotationPanel {
        let panel = ScreenAnnotationPanel(contentRect: frame,
            styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        panel.isReleasedWhenClosed = false
        panel.isOpaque = false; panel.backgroundColor = .clear; panel.hasShadow = false
        panel.ignoresMouseEvents = true
        panel.hidesOnDeactivate = false
        panel.level = .screenSaver
        panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .ignoresCycle]
        return panel
    }

    func clear() {
        expiry?.invalidate(); animation?.invalidate()
        expiry = nil; animation = nil
        if let screenObserver { NotificationCenter.default.removeObserver(screenObserver) }
        screenObserver = nil
        escape.stop()
        guard !panels.isEmpty else { return }
        for panel in panels {
            panel.orderOut(nil)
            SoftmaxWindowExclusionRegistry.shared.unregister(panel)
            panel.contentView = nil
            panel.close()
        }
        panels.removeAll()
        onVisibilityChanged?(false)
    }
}

/// Draws the marks of one display. Black and white strokes and badges do not depend on appearance and
/// stay legible over light and dark content (badge text is 21:1).
@MainActor final class ScreenAnnotationCanvas: NSView {
    static let badgeForeground = NSColor.white
    static let badgeBackground = NSColor.black
    let batch: ScreenAnnotations
    private let screenFrame: CGRect
    private let primaryTop: CGFloat
    private let textScale: Double
    private let displayIndex: Int
    private let badgeOwners: [Int?]

    init(batch: ScreenAnnotations, screenFrame: CGRect, primaryTop: CGFloat, textScale: Double,
         displays: [CGRect]? = nil, displayIndex: Int = 0) {
        self.batch = batch; self.screenFrame = screenFrame; self.primaryTop = primaryTop; self.textScale = textScale
        self.displayIndex = displayIndex
        badgeOwners = batch.marks.map {
            Self.badgeOwner(mark: Self.globalFrame($0.frame, target: batch.targetFrame, primaryTop: primaryTop),
                            displays: displays ?? [screenFrame])
        }
        super.init(frame: CGRect(origin: .zero, size: screenFrame.size))
        setAccessibilityElement(true)
        setAccessibilityLabel((["Screen annotations"] + batch.marks.compactMap(\.label)).joined(separator: ", "))
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    /// Top-left, y-down points to AppKit's global y-up points.
    static func globalFrame(_ frame: ScreenAnnotations.Frame, target: ScreenAnnotations.Frame?,
                            primaryTop: CGFloat) -> CGRect {
        CGRect(x: frame.x + (target?.x ?? 0), y: primaryTop - (frame.y + (target?.y ?? 0)) - frame.height,
               width: frame.width, height: frame.height)
    }

    func localFrame(_ mark: ScreenAnnotations.Mark) -> CGRect {
        Self.globalFrame(mark.frame, target: batch.targetFrame, primaryTop: primaryTop)
            .offsetBy(dx: -screenFrame.minX, dy: -screenFrame.minY)
    }

    /// Use display order (primary first) to break ties, including overlapping displays.
    /// Only intersecting displays qualify; a centre in a gap must still get one badge.
    static func badgeOwner(mark: CGRect, displays: [CGRect]) -> Int? {
        let intersecting = displays.indices.filter { displays[$0].intersects(mark) }
        let centre = CGPoint(x: mark.midX, y: mark.midY)
        return intersecting.first { displays[$0].contains(centre) } ?? intersecting.first
    }

    /// Callouts are numbered in order; other marks show their label alone, or nothing.
    static func badgeTexts(_ marks: [ScreenAnnotations.Mark]) -> [String?] {
        var number = 0
        return marks.map { mark in
            guard mark.kind == .callout else { return mark.label }
            number += 1
            return mark.label.map { "\(number) · \($0)" } ?? "\(number)"
        }
    }

    /// Above the marked area, else below it, always inside `bounds`. Long labels wrap.
    static func badge(text: String, mark: CGRect, bounds: CGRect, scale: Double) -> (frame: CGRect, font: NSFont) {
        let font = NSFont.systemFont(ofSize: 14 * scale, weight: .semibold)
        let limit = max(1, min(bounds.width, 320 * scale) - 20)
        let measured = (text as NSString).boundingRect(with: CGSize(width: limit, height: .greatestFiniteMagnitude),
            options: [.usesLineFragmentOrigin, .usesFontLeading], attributes: [.font: font])
        let width = min(bounds.width, max(32, ceil(measured.width) + 21))
        let height = min(bounds.height, max(32, ceil(measured.height) + 17))
        let above = mark.maxY + 6
        let y = above + height <= bounds.maxY ? above : mark.minY - 6 - height
        return (CGRect(x: min(max(bounds.minX, mark.minX), bounds.maxX - width),
                       y: min(max(bounds.minY, y), bounds.maxY - height), width: width, height: height), font)
    }

    static func arrowEnds(_ rect: CGRect, tail: ScreenAnnotations.Mark.Corner) -> (CGPoint, CGPoint) {
        let left = tail == .topLeft || tail == .bottomLeft
        let bottom = tail == .bottomLeft || tail == .bottomRight
        return (CGPoint(x: left ? rect.minX : rect.maxX, y: bottom ? rect.minY : rect.maxY),
                CGPoint(x: left ? rect.maxX : rect.minX, y: bottom ? rect.maxY : rect.minY))
    }

    override func draw(_ dirtyRect: NSRect) {
        for (index, entry) in zip(batch.marks, Self.badgeTexts(batch.marks)).enumerated() {
            let (mark, text) = entry
            let rect = localFrame(mark)
            guard rect.intersects(bounds) else { continue }
            let path: NSBezierPath
            switch mark.kind {
            case .highlight, .callout: path = NSBezierPath(roundedRect: rect, xRadius: 6, yRadius: 6)
            case .circle: path = NSBezierPath(ovalIn: rect)
            case .pointer:
                let pulse = NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
                    ? 0 : 4 * (1 + sin(ProcessInfo.processInfo.systemUptime * 5))
                path = NSBezierPath(ovalIn: rect.insetBy(dx: -pulse, dy: -pulse))
            case .arrow:
                let (start, tip) = Self.arrowEnds(rect, tail: mark.tail ?? .bottomLeft)
                path = NSBezierPath(); path.move(to: start); path.line(to: tip)
                let angle = atan2(tip.y - start.y, tip.x - start.x)
                for offset in [-0.5, 0.5] {
                    path.move(to: tip)
                    path.line(to: CGPoint(x: tip.x - 16 * cos(angle + offset), y: tip.y - 16 * sin(angle + offset)))
                }
            }
            path.lineCapStyle = .round
            NSColor.black.setStroke(); path.lineWidth = 7; path.stroke()
            NSColor.white.setStroke(); path.lineWidth = 3; path.stroke()
            // Ownership is shared across canvases, even when no display contains the centre.
            guard let text, badgeOwners[index] == displayIndex else { continue }
            let (frame, font) = Self.badge(text: text, mark: rect, bounds: bounds.insetBy(dx: 4, dy: 4), scale: textScale)
            let box = NSBezierPath(roundedRect: frame, xRadius: 8, yRadius: 8)
            Self.badgeBackground.setFill(); box.fill()
            NSColor.white.setStroke(); box.lineWidth = 1; box.stroke()
            (text as NSString).draw(with: frame.insetBy(dx: 10, dy: 8),
                options: [.usesLineFragmentOrigin, .usesFontLeading],
                attributes: [.font: font, .foregroundColor: Self.badgeForeground])
        }
    }
}
