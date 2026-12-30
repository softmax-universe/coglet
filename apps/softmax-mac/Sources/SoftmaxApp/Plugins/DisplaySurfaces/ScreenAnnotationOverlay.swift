import AppKit
import SoftmaxCore

/// Never becomes key or main, even when the app is already active.
final class ScreenAnnotationPanel: NSPanel {
    override var canBecomeKey: Bool { false }
    override var canBecomeMain: Bool { false }
}

@MainActor final class ScreenAnnotationOverlay: ScreenAnnotationHosting {
    private(set) var panels: [ScreenAnnotationPanel] = []
    private var timer: Timer?
    private var localMonitor: Any?
    private var globalMonitor: Any?
    private var screenObserver: NSObjectProtocol?
    private var deadline: TimeInterval = 0

    func show(_ annotations: ScreenAnnotations) {
        // Defense in depth for typed callers, not just the tool decoder.
        guard (try? annotations.validate()) != nil else { return }
        clear()
        deadline = ProcessInfo.processInfo.systemUptime + annotations.lifetime
        for screen in NSScreen.screens {
            let panel = Self.makePanel(frame: screen.frame)
            panel.contentView = ScreenAnnotationCanvas(batch: annotations, screenFrame: screen.frame)
            SoftmaxWindowExclusionRegistry.shared.register(panel)
            panels.append(panel)
            panel.orderFrontRegardless() // no activate, makeKey, or app activation-policy change
        }
        localMonitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
            if event.keyCode == 53 { self?.clear() }
            return event // Escape still reaches the user's focused control.
        }
        // This is best-effort: macOS may not deliver global keys without existing accessibility
        // access. Never prompt for it; the status-menu dismissal and hard TTL always work.
        globalMonitor = NSEvent.addGlobalMonitorForEvents(matching: .keyDown) { [weak self] event in
            if event.keyCode == 53 { Task { @MainActor in self?.clear() } }
        }
        screenObserver = NotificationCenter.default.addObserver(
            forName: NSApplication.didChangeScreenParametersNotification, object: nil, queue: .main
        ) { [weak self] _ in Task { @MainActor in self?.clear() } }
        let tick = Timer(timeInterval: 1 / 30, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.refresh() }
        }
        timer = tick
        RunLoop.main.add(tick, forMode: .common)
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
        panel.sharingType = .none
        return panel
    }

    private func refresh() {
        guard ProcessInfo.processInfo.systemUptime < deadline else { clear(); return }
        for panel in panels { panel.contentView?.needsDisplay = true }
    }

    func clear() {
        timer?.invalidate(); timer = nil
        if let localMonitor { NSEvent.removeMonitor(localMonitor) }
        if let globalMonitor { NSEvent.removeMonitor(globalMonitor) }
        if let screenObserver { NotificationCenter.default.removeObserver(screenObserver) }
        localMonitor = nil; globalMonitor = nil; screenObserver = nil
        for panel in panels {
            panel.orderOut(nil)
            SoftmaxWindowExclusionRegistry.shared.unregister(panel)
            panel.contentView = nil
            panel.close()
        }
        panels.removeAll()
    }
}

@MainActor final class ScreenAnnotationCanvas: NSView {
    let batch: ScreenAnnotations
    let screenFrame: CGRect
    init(batch: ScreenAnnotations, screenFrame: CGRect) {
        self.batch = batch; self.screenFrame = screenFrame
        super.init(frame: CGRect(origin: .zero, size: screenFrame.size))
        setAccessibilityLabel("Temporary screen annotations")
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }
    override var isOpaque: Bool { false }

    /// Translation preserves negative display origins and uses points (never backing pixels).
    static func localFrame(_ frame: ScreenAnnotations.Frame, target: ScreenAnnotations.Frame?, screen: CGRect) -> CGRect {
        CGRect(x: frame.x + (target?.x ?? 0) - screen.minX,
               y: frame.y + (target?.y ?? 0) - screen.minY, width: frame.width, height: frame.height)
    }

    static func badge(text: String, anchor: CGPoint, bounds: CGRect, scale: Double) -> (CGRect, NSFont) {
        let font = NSFont.systemFont(ofSize: 14 * scale, weight: .semibold)
        let width = min(bounds.width, max(32, (text as NSString).size(withAttributes: [.font: font]).width + 20))
        let maxText = CGSize(width: max(1, width - 20), height: .greatestFiniteMagnitude)
        let measured = (text as NSString).boundingRect(with: maxText,
            options: [.usesLineFragmentOrigin, .usesFontLeading], attributes: [.font: font])
        let height = min(bounds.height, max(32, ceil(measured.height) + 16))
        return (CGRect(x: min(max(bounds.minX, anchor.x), bounds.maxX - width),
                       y: min(max(bounds.minY, anchor.y), bounds.maxY - height), width: width, height: height), font)
    }

    override func draw(_ dirtyRect: NSRect) {
        let stored = UserDefaults.standard.double(forKey: "textScale")
        let scale = [1.0, 1.3, 1.6].contains(stored) ? stored : 1
        for (index, mark) in batch.marks.enumerated() {
            let rect = Self.localFrame(mark.frame, target: batch.targetFrame, screen: screenFrame)
            guard rect.intersects(bounds) else { continue }
            let path: NSBezierPath
            switch mark.kind {
            case .highlight: path = NSBezierPath(roundedRect: rect, xRadius: 6, yRadius: 6)
            case .circle: path = NSBezierPath(ovalIn: rect)
            case .pointer:
                let reduced = NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
                let pulse = reduced ? 0 : 4 * (1 + sin(ProcessInfo.processInfo.systemUptime * 5))
                path = NSBezierPath(ovalIn: rect.insetBy(dx: -pulse, dy: -pulse))
            case .arrow:
                path = NSBezierPath(); path.move(to: CGPoint(x: rect.minX, y: rect.minY))
                let tip = CGPoint(x: rect.maxX, y: rect.maxY)
                path.line(to: tip)
                let angle = atan2(rect.height, rect.width)
                for offset in [-0.5, 0.5] {
                    path.move(to: tip)
                    path.line(to: CGPoint(x: tip.x - 16 * cos(angle + offset), y: tip.y - 16 * sin(angle + offset)))
                }
            case .callout: path = NSBezierPath(ovalIn: rect)
            }
            // Opaque black halo + white core stays legible over arbitrary light/dark content.
            NSColor.black.setStroke(); path.lineWidth = 7; path.stroke()
            NSColor.white.setStroke(); path.lineWidth = 3; path.stroke()
            if mark.kind == .callout || mark.label != nil {
                let text = "\(index + 1)" + (mark.label.map { " · " + $0 } ?? "")
                // Only one display owns a badge, avoiding duplicated edge-clamped labels.
                guard bounds.contains(rect.origin) else { continue }
                let (badge, font) = Self.badge(text: text, anchor: rect.origin, bounds: bounds.insetBy(dx: 4, dy: 4), scale: scale)
                NSColor.black.setFill(); NSBezierPath(roundedRect: badge, xRadius: 8, yRadius: 8).fill()
                NSColor.white.setStroke(); let outline = NSBezierPath(roundedRect: badge, xRadius: 8, yRadius: 8)
                outline.lineWidth = 1; outline.stroke()
                let paragraph = NSMutableParagraphStyle(); paragraph.lineBreakMode = .byCharWrapping
                (text as NSString).draw(with: badge.insetBy(dx: 10, dy: 8),
                    options: [.usesLineFragmentOrigin, .usesFontLeading],
                    attributes: [.font: font, .foregroundColor: NSColor.white, .paragraphStyle: paragraph])
            }
        }
    }
}
