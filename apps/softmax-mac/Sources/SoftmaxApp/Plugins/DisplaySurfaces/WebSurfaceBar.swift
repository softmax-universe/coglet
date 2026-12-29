import AppKit
import SwiftUI

/// The bar above a web page: Back, the current host and Open in Browser. Native AppKit controls,
/// outside the page and not in the app control registry, so only the person presses them. It sets its
/// own view appearance and leaves the window, and so the page, alone.
struct WebSurfaceBarControls: NSViewRepresentable {
    let address: String
    let canGoBack: Bool
    let canOpen: Bool
    let textScale: Double
    let appearance: String
    var back: () -> Void
    var openInBrowser: () -> Void

    final class Bar: NSView {
        let backButton = NSButton(title: "Back", target: nil, action: nil)
        let addressLabel = NSTextField(labelWithString: "")
        let openButton = NSButton(title: "Open in Browser", target: nil, action: nil)
        var back: () -> Void = {}
        var openInBrowser: () -> Void = {}
        private let margin: CGFloat = 8, gap: CGFloat = 8, rowGap: CGFloat = 4

        override init(frame: NSRect) {
            super.init(frame: frame)
            addressLabel.textColor = surfaceColor(light: SoftmaxDesignTokens.Light.ink,
                                                  dark: SoftmaxDesignTokens.Dark.ink)
            addressLabel.alignment = .center
            // The end of a host says whose it is, so a long one loses its start.
            addressLabel.lineBreakMode = .byTruncatingHead
            addressLabel.maximumNumberOfLines = 1
            addressLabel.setAccessibilityIdentifier("webBarAddress")
            backButton.setAccessibilityIdentifier("webBarBack")
            openButton.setAccessibilityIdentifier("webBarOpenInBrowser")
            for button in [backButton, openButton] {
                button.bezelStyle = .flexiblePush // Grows with its title, unlike `.rounded`.
                button.target = self
            }
            backButton.action = #selector(pressBack)
            openButton.action = #selector(pressOpen)
            addSubview(backButton)
            addSubview(addressLabel)
            addSubview(openButton)
        }
        required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

        func show(address: String, canGoBack: Bool, canOpen: Bool, textScale: Double, appearance name: String) {
            appearance = name == "Dark" ? NSAppearance(named: .darkAqua)
                : name == "Light" ? NSAppearance(named: .aqua) : nil
            let font = NSFont.systemFont(ofSize: SoftmaxDesignTokens.fontBody * textScale)
            addressLabel.stringValue = address
            addressLabel.toolTip = address
            addressLabel.font = font
            backButton.font = font
            openButton.font = font
            backButton.isEnabled = canGoBack
            openButton.isHidden = !canOpen
            invalidateIntrinsicContentSize() // The height follows the font and the address.
            needsLayout = true
        }

        /// Frames measured from the top of the bar, and the bar's height, for a width. The address
        /// takes a row of its own when it does not fit between the buttons.
        private func arrangement(width: CGFloat) -> (back: NSRect, address: NSRect, open: NSRect, height: CGFloat) {
            let inner = max(0, width - 2 * margin)
            func size(_ button: NSButton) -> NSSize {
                let title = button.cell?.cellSize ?? .zero
                let line = button.font.map { ceil($0.ascender - $0.descender + $0.leading) } ?? 0
                return NSSize(width: min(ceil(title.width) + 16, inner), height: max(ceil(title.height), line + 12))
            }
            let backSize = size(backButton)
            let openSize = openButton.isHidden ? .zero : size(openButton)
            let text = addressLabel.cell?.cellSize ?? .zero
            let textWidth = ceil(text.width), textHeight = ceil(text.height)
            let row = max(backSize.height, openSize.height)
            var back = NSRect(origin: NSPoint(x: margin, y: margin), size: backSize)
            var open = NSRect(origin: NSPoint(x: width - margin - openSize.width, y: margin), size: openSize)
            var bottom = margin + row
            let stacked = !openButton.isHidden && backSize.width + gap + openSize.width > inner
            if stacked {
                open.origin = NSPoint(x: margin, y: bottom + rowGap)
                bottom = open.maxY
            }
            let left = back.maxX + gap
            let right = openButton.isHidden ? width - margin : open.minX - gap
            let address: NSRect
            if !stacked, textWidth <= right - left {
                back.origin.y = margin + floor((row - backSize.height) / 2)
                address = NSRect(x: left, y: margin + floor((row - textHeight) / 2),
                                 width: right - left, height: textHeight)
            } else {
                address = NSRect(x: margin, y: bottom + rowGap, width: inner, height: textHeight)
                bottom = address.maxY
            }
            return (back, address, open, bottom + margin)
        }

        func height(width: CGFloat) -> CGFloat { arrangement(width: width).height }

        override func setFrameSize(_ newSize: NSSize) {
            super.setFrameSize(newSize)
            needsLayout = true
        }

        override func layout() {
            super.layout()
            let frames = arrangement(width: bounds.width)
            func place(_ frame: NSRect) -> NSRect {
                NSRect(x: frame.minX, y: bounds.height - frame.maxY, width: frame.width, height: frame.height)
            }
            backButton.frame = place(frames.back)
            addressLabel.frame = place(frames.address)
            openButton.frame = place(frames.open)
        }

        override func draw(_ dirtyRect: NSRect) {
            surfaceColor(light: SoftmaxDesignTokens.Light.surface, dark: SoftmaxDesignTokens.Dark.surface).setFill()
            bounds.fill()
            surfaceColor(light: SoftmaxDesignTokens.Light.border, dark: SoftmaxDesignTokens.Dark.border).setFill()
            NSRect(x: 0, y: 0, width: bounds.width, height: 1).fill()
        }
        @objc private func pressBack() { back() }
        @objc private func pressOpen() { openInBrowser() }
    }

    func makeNSView(context: Context) -> Bar { Bar(frame: NSRect(x: 0, y: 0, width: 320, height: 48)) }
    func updateNSView(_ view: Bar, context: Context) {
        view.back = back
        view.openInBrowser = openInBrowser
        view.show(address: address, canGoBack: canGoBack, canOpen: canOpen,
                  textScale: textScale, appearance: appearance)
    }
    func sizeThatFits(_ proposal: ProposedViewSize, nsView: Bar, context: Context) -> CGSize? {
        let width = proposal.replacingUnspecifiedDimensions(by: CGSize(width: 320, height: 240)).width
        return CGSize(width: width, height: nsView.height(width: width))
    }
}
