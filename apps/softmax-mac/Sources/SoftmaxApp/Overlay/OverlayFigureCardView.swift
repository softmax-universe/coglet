import AppKit

/// Native floating card: dragging the title moves the card; dragging the Metal content orbits.
/// This is a canvas child, never a WebView or a separate application window.
@MainActor
public final class OverlayFigureCardView: NSView {
    public let stage: OverlayMetalStageView
    public let title: String
    public var onClose: (@MainActor () -> Void)?
    public var onMove: (@MainActor (CGRect) -> Void)?
    private var dragOrigin: CGPoint?
    private var initialOrigin = CGPoint.zero
    private let titleHeight: CGFloat = 30

    public init(frame: CGRect, stage: OverlayMetalStageView, title: String) {
        self.stage = stage
        self.title = title
        super.init(frame: frame)
        wantsLayer = true
        layer?.cornerRadius = 12
        layer?.masksToBounds = true
        layer?.backgroundColor = NSColor.windowBackgroundColor.cgColor
        layer?.borderWidth = 1
        layer?.borderColor = NSColor.separatorColor.cgColor
        addSubview(stage)
        let label = NSTextField(labelWithString: title)
        label.font = .systemFont(ofSize: 12, weight: .semibold)
        label.lineBreakMode = .byTruncatingTail
        label.frame = CGRect(x: 12, y: max(0, frame.height - titleHeight + 7),
                             width: max(0, frame.width - 50), height: 18)
        label.autoresizingMask = [.width, .minYMargin]
        addSubview(label)
        let close = NSButton(title: "×", target: self, action: #selector(closeCard))
        close.bezelStyle = .inline
        close.isBordered = false
        close.setAccessibilityLabel("Close figure")
        close.frame = CGRect(x: max(0, frame.width - 28), y: max(0, frame.height - titleHeight + 3), width: 24, height: 24)
        close.autoresizingMask = [.minXMargin, .minYMargin]
        addSubview(close)
        stage.frame = CGRect(x: 0, y: 0, width: frame.width, height: max(1, frame.height - titleHeight))
        stage.autoresizingMask = [.width, .height]
        setAccessibilityLabel(title)
    }
    required init?(coder: NSCoder) { nil }

    @objc private func closeCard() { onClose?() }

    public override func mouseDown(with event: NSEvent) {
        let point = convert(event.locationInWindow, from: nil)
        guard point.y >= bounds.height - titleHeight, let canvas = superview else { return }
        // Frame origins live in the parent canvas, which is flipped. Window-space
        // deltas have the opposite vertical direction and cannot be added to them.
        dragOrigin = canvas.convert(event.locationInWindow, from: nil)
        initialOrigin = frame.origin
    }
    public override func mouseDragged(with event: NSEvent) {
        guard let start = dragOrigin, let canvas = superview else { return }
        let point = canvas.convert(event.locationInWindow, from: nil)
        let delta = CGPoint(x: point.x - start.x, y: point.y - start.y)
        frame.origin = CGPoint(x: min(max(0, initialOrigin.x + delta.x), max(0, canvas.bounds.width - frame.width)),
                               y: min(max(0, initialOrigin.y + delta.y), max(0, canvas.bounds.height - frame.height)))
        onMove?(frame)
    }
    public override func mouseUp(with event: NSEvent) { dragOrigin = nil }
}
