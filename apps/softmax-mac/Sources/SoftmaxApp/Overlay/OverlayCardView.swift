import AppKit
import Foundation
import SwiftUI

// MARK: - Card Wire & Presentation Models

public struct OverlayCardActionButton: Equatable, Sendable {
    public let actionID: String
    public let label: String

    public init(actionID: String, label: String) throws {
        guard !actionID.isEmpty, actionID.count <= OverlayLimits.maxIDLength else {
            throw OverlayError.invalidArgument("card action_id must be 1...64 characters")
        }
        guard !label.isEmpty, label.count <= OverlayLimits.maxLabelLength else {
            throw OverlayError.invalidArgument("card action label must be 1...128 characters")
        }
        self.actionID = actionID
        self.label = label
    }
}

/// Wire event matching `overlay.action {id, action_id}` in `overlay.catalog.v1.json`.
public struct OverlayActionEvent: Equatable, Sendable {
    public let id: String
    public let actionID: String

    public init(id: String, actionID: String) {
        self.id = id
        self.actionID = actionID
    }
}

public struct OverlayCardState: Equatable, Sendable, Identifiable {
    public let id: String
    public let displayID: UInt64
    public let anchor: OverlayMilliPoint
    public let title: String
    public let markdown: String
    public let pinnable: Bool
    public let actions: [OverlayCardActionButton]
    public var isPinned: Bool
    public var dragOffset: CGSize
    public let resolvedFrame: CGRect

    /// Line breaks would spend the two title lines early.
    var displayTitle: String {
        title.split(whereSeparator: \.isNewline).joined(separator: " ")
    }

    public var effectiveFrame: CGRect {
        resolvedFrame.offsetBy(dx: dragOffset.width, dy: dragOffset.height)
    }

    public func displayRect(in display: OverlayDisplayDescriptor) -> OverlayDisplayRect {
        let frame = effectiveFrame
        return OverlayDisplayRect(
            displayID: display.displayID,
            x: Int64((display.frame.origin.x + frame.origin.x).rounded()),
            y: Int64((display.frame.origin.y + frame.origin.y).rounded()),
            width: UInt64(max(1, min(32_768, Int(frame.size.width.rounded())))),
            height: UInt64(max(1, min(32_768, Int(frame.size.height.rounded())))),
            scaleMilli: display.scaleMilli
        )
    }
}

// MARK: - Card Store & Native Hosting Coordinator

/// Manages draggable pinned Markdown/artifact cards (`overlay.card`), enforcing
/// hard limits of 8 live cards and 4 action buttons per card (`resource_exhausted` on overflow),
/// and emitting `overlay.action` when the user clicks a card button.
@MainActor
public final class OverlayCardStore {
    public static let defaultCardSize = CGSize(width: 340, height: 220)

    private var cardsByID: [String: OverlayCardState] = [:]
    private var hostedViews: [String: NSView] = [:]
    // Frames are canvas-local; global display origins must not enter drag arithmetic.
    private var displayBoundsByID: [String: CGRect] = [:]
    private weak var canvasByCardIDLookup: OverlayWindowManager?

    /// Read once per shown card.
    public var style: @MainActor () -> OverlayCardStyle = { .system }
    var onElementFrame: ((OverlayCardElement, CGRect) -> Void)?
    private var layouts: [String: (style: OverlayCardStyle, scrollsActions: Bool)] = [:]

    public var onAction: (@MainActor (OverlayActionEvent) -> Void)?
    public var onUserClose: (@MainActor (String) -> Void)?

    public init(
        onAction: (@MainActor (OverlayActionEvent) -> Void)? = nil,
        onUserClose: (@MainActor (String) -> Void)? = nil
    ) {
        self.onAction = onAction
        self.onUserClose = onUserClose
    }

    private var images: [String: CGImage] = [:]
    func setImage(_ image: CGImage, id: String, canvas: OverlayCanvasView) {
        images[id] = image
        if let card = cardsByID[id] { mountCardView(card, on: canvas) }
    }

    public var count: Int {
        cardsByID.count
    }

    public func card(for id: String) -> OverlayCardState? {
        cardsByID[id]
    }

    public func liveCardCount(on displayID: UInt64) -> Int {
        cardsByID.values.filter { $0.displayID == displayID }.count
    }

    /// Inserts or replaces a card, enforcing max 8 live cards and max 4 action buttons.
    @discardableResult
    public func upsertCard(
        id: String,
        display: OverlayDisplayDescriptor,
        anchor: OverlayMilliPoint,
        title: String,
        markdown: String,
        pinnable: Bool,
        actions: [OverlayCardActionButton],
        canvas: OverlayCanvasView? = nil,
        windowManager: OverlayWindowManager? = nil
    ) throws -> OverlayCardState {
        guard !id.isEmpty, id.count <= OverlayLimits.maxIDLength else {
            throw OverlayError.invalidArgument("card id must be 1...64 characters")
        }
        guard !title.isEmpty, title.count <= OverlayLimits.maxLabelLength else {
            throw OverlayError.invalidArgument("card title must be 1...128 characters")
        }
        guard !markdown.isEmpty, markdown.count <= OverlayLimits.maxMarkdownLength else {
            throw OverlayError.invalidArgument("card markdown must be 1...8192 characters")
        }
        guard actions.count <= OverlayLimits.maxButtonsPerCard else {
            throw OverlayError.resourceExhausted(
                "card \(id) requested \(actions.count) buttons; max is \(OverlayLimits.maxButtonsPerCard)"
            )
        }
        if cardsByID[id] == nil && cardsByID.count >= OverlayLimits.maxLiveCards {
            throw OverlayError.resourceExhausted(
                "live overlay card cap reached (\(OverlayLimits.maxLiveCards))"
            )
        }

        let existing = cardsByID[id]
        func makeState(frame: CGRect) -> OverlayCardState {
            OverlayCardState(
                id: id,
                displayID: display.displayID,
                anchor: anchor,
                title: title,
                markdown: markdown,
                pinnable: pinnable,
                actions: actions,
                isPinned: existing?.isPinned ?? pinnable,
                dragOffset: existing?.dragOffset ?? .zero,
                resolvedFrame: frame
            )
        }

        let cardStyle = style()
        let layout = Self.layout(for: makeState(frame: .zero), style: cardStyle, in: display.frame.size)
        let cardSize = layout.size
        let originPoint = anchor.point(in: display.frame.size)
        func clamped(_ point: CGPoint) -> CGPoint {
            CGPoint(x: max(8, min(point.x, max(8, display.frame.size.width - cardSize.width - 8))),
                    y: max(8, min(point.y, max(8, display.frame.size.height - cardSize.height - 8))))
        }
        let bounds = CGRect(origin: .zero, size: display.frame.size)
        displayBoundsByID[id] = bounds
        var state = makeState(frame: CGRect(origin: clamped(originPoint), size: cardSize))
        // Re-clamp every replacement, even at the same size (the anchor/display may change).
        Self.constrain(&state, to: bounds)
        layouts[id] = (cardStyle, layout.scrollsActions)

        cardsByID[id] = state
        images[id] = nil
        canvasByCardIDLookup = windowManager

        if let canvas {
            mountCardView(state, on: canvas)
            windowManager?.setInteractiveCardCount(liveCardCount(on: display.displayID), for: display.displayID)
        }
        return state
    }

    /// Card size for one style and display. Width and height grow with Text size; width also grows
    /// until the title fits two lines, and height until the title and buttons fit. Neither passes the
    /// display minus an 8 pt margin; if the buttons then cannot all fit, they scroll with the body.
    private static func layout(
        for card: OverlayCardState, style: OverlayCardStyle, in display: CGSize
    ) -> (size: CGSize, scrollsActions: Bool) {
        let scale = style.textScale
        let maxWidth = max(1, display.width - 16)
        let maxHeight = max(1, display.height - 16)
        var width = min(maxWidth, (defaultCardSize.width * scale).rounded())

        let font = NSFont.systemFont(ofSize: 14 * scale, weight: .semibold)
        let lineHeight = NSLayoutManager().defaultLineHeight(for: font)
        // Padding, spacing, drag grip, pin and close buttons beside the title.
        let chrome = 52 + 60 * scale
        let title = card.displayTitle as NSString
        while width < maxWidth && title.boundingRect(
            with: CGSize(width: max(1, width - chrome), height: .greatestFiniteMagnitude),
            options: [.usesLineFragmentOrigin, .usesFontLeading],
            attributes: [.font: font]
        ).height > lineHeight * 2.5 {
            width = min(maxWidth, width + 20)
        }

        let measure = NSHostingView(rootView: OverlayCardView(card: card, style: style, measuring: true)
            .frame(width: width)
            .fixedSize(horizontal: false, vertical: true))
        let needed = measure.fittingSize.height.rounded(.up)
        let height = min(maxHeight, max((defaultCardSize.height * scale).rounded(), needed))
        return (CGSize(width: width, height: height), needed > maxHeight)
    }

    /// Translates a card by drag delta while keeping it attached to its overlay surface.
    public func moveCard(id: String, delta: CGSize) {
        guard var card = cardsByID[id] else { return }
        card.dragOffset = CGSize(
            width: card.dragOffset.width + delta.width,
            height: card.dragOffset.height + delta.height
        )
        if let bounds = displayBoundsByID[id] { Self.constrain(&card, to: bounds) }
        cardsByID[id] = card
        hostedViews[id]?.frame = card.effectiveFrame
    }

    /// Keep the actual offset bounded, not just the hosted frame, so reversing a drag
    /// responds immediately instead of unwinding an arbitrarily large overshoot.
    private static func constrain(_ card: inout OverlayCardState, to bounds: CGRect) {
        let frame = card.effectiveFrame
        let x = max(8, min(frame.minX, max(8, bounds.width - frame.width - 8)))
        let y = max(8, min(frame.minY, max(8, bounds.height - frame.height - 8)))
        card.dragOffset = CGSize(width: x - card.resolvedFrame.minX,
                                 height: y - card.resolvedFrame.minY)
    }

    /// Toggles pin state on a pinnable card.
    public func setPinned(id: String, pinned: Bool) {
        guard var card = cardsByID[id], card.pinnable else { return }
        card.isPinned = pinned
        cardsByID[id] = card
        if let hosting = hostedViews[id] as? NSHostingView<OverlayCardView> {
            hosting.rootView = makeSwiftUIView(for: card)
        }
    }

    /// Emits `overlay.action {id, action_id}` for a valid button on a live card.
    public func triggerAction(cardID: String, actionID: String) throws {
        guard let card = cardsByID[cardID] else {
            throw OverlayError.notFound("card \(cardID) not found")
        }
        guard card.actions.contains(where: { $0.actionID == actionID }) else {
            throw OverlayError.notFound("action \(actionID) not found on card \(cardID)")
        }
        onAction?(OverlayActionEvent(id: cardID, actionID: actionID))
    }

    /// Removes a single card and unregisters its interactive view from the display canvas.
    @discardableResult
    public func removeCard(id: String) -> Bool {
        guard let removed = cardsByID.removeValue(forKey: id) else { return false }
        layouts[id] = nil
        displayBoundsByID[id] = nil
        images[id] = nil
        unmountCardView(id: id, displayID: removed.displayID)
        return true
    }

    /// Clears all live cards and unmounts all interactive views immediately.
    public func clearAll() {
        let affectedDisplays = Set(cardsByID.values.map(\.displayID))
        for (id, view) in hostedViews {
            if let canvas = view.superview as? OverlayCanvasView {
                canvas.unregisterInteractiveView(view)
            }
            view.removeFromSuperview()
            hostedViews.removeValue(forKey: id)
        }
        cardsByID.removeAll()
        images.removeAll()
        layouts.removeAll()
        displayBoundsByID.removeAll()
        for displayID in affectedDisplays {
            canvasByCardIDLookup?.setInteractiveCardCount(0, for: displayID)
        }
    }

    private func mountCardView(_ card: OverlayCardState, on canvas: OverlayCanvasView) {
        if let existing = hostedViews[card.id] as? NSHostingView<OverlayCardView> {
            existing.rootView = makeSwiftUIView(for: card)
            existing.appearance = appearance(for: card)
            existing.frame = card.effectiveFrame
            if existing.superview !== canvas {
                (existing.superview as? OverlayCanvasView)?.unregisterInteractiveView(existing)
                existing.removeFromSuperview()
                canvas.addSubview(existing)
                canvas.registerInteractiveView(existing)
            }
            return
        }

        let hosting = NSHostingView(rootView: makeSwiftUIView(for: card))
        // The store owns the size, so the reported bounds are the drawn ones.
        hosting.sizingOptions = []
        hosting.safeAreaRegions = []
        hosting.appearance = appearance(for: card)
        hosting.frame = card.effectiveFrame
        hosting.wantsLayer = true
        hosting.layer?.backgroundColor = NSColor.clear.cgColor
        canvas.addSubview(hosting)
        canvas.registerInteractiveView(hosting)
        hostedViews[card.id] = hosting
    }

    private func unmountCardView(id: String, displayID: UInt64) {
        if let view = hostedViews.removeValue(forKey: id) {
            if let canvas = view.superview as? OverlayCanvasView {
                canvas.unregisterInteractiveView(view)
            }
            view.removeFromSuperview()
        }
        canvasByCardIDLookup?.setInteractiveCardCount(liveCardCount(on: displayID), for: displayID)
    }

    private func appearance(for card: OverlayCardState) -> NSAppearance? {
        layouts[card.id]?.style.appearance.flatMap { NSAppearance(named: $0) }
    }

    private func makeSwiftUIView(for card: OverlayCardState) -> OverlayCardView {
        OverlayCardView(
            card: card,
            style: layouts[card.id]?.style ?? .system,
            image: images[card.id],
            scrollsActions: layouts[card.id]?.scrollsActions ?? false,
            onElementFrame: onElementFrame,
            onDragDelta: { [weak self] delta in
                self?.moveCard(id: card.id, delta: delta)
            },
            onTogglePin: { [weak self] in
                guard let self, let current = self.cardsByID[card.id] else { return }
                self.setPinned(id: card.id, pinned: !current.isPinned)
            },
            onClose: { [weak self] in
                self?.onUserClose?(card.id)
            },
            onButtonClick: { [weak self] actionID in
                try? self?.triggerAction(cardID: card.id, actionID: actionID)
            }
        )
    }
}

// MARK: - Card Style

public struct OverlayCardPalette: Sendable {
    public let background, ink, accent, accentInk, border: Color

    public init(background: Color, ink: Color, accent: Color, accentInk: Color, border: Color) {
        self.background = background
        self.ink = ink
        self.accent = accent
        self.accentInk = accentInk
        self.border = border
    }
}

/// Text size, Appearance and colours of one card. The store reads it when a card is shown, so a
/// later settings change applies to the next card and never reflows a card that is already placed.
public struct OverlayCardStyle: Sendable {
    public let textScale: CGFloat
    /// `nil` follows the system.
    public let appearance: NSAppearance.Name?
    public let light: OverlayCardPalette
    public let dark: OverlayCardPalette

    public init(textScale: CGFloat, appearance: NSAppearance.Name?, light: OverlayCardPalette, dark: OverlayCardPalette) {
        self.textScale = textScale
        self.appearance = appearance
        self.light = light
        self.dark = dark
    }

    /// For hosts without the app's design tokens. The app supplies its own style.
    public static let system: OverlayCardStyle = {
        let palette = OverlayCardPalette(
            background: Color(nsColor: .windowBackgroundColor), ink: .primary,
            accent: Color(nsColor: .controlAccentColor), accentInk: .white,
            border: Color(nsColor: .separatorColor))
        return OverlayCardStyle(textScale: 1, appearance: nil, light: palette, dark: palette)
    }()
}

/// Parts of a card whose laid-out frames native tests read.
public enum OverlayCardElement: Hashable, Sendable {
    case title
    case pin
    case dismiss
    case action(String)
}

// MARK: - SwiftUI Card View

private struct OverlayCardButtonStyle: ButtonStyle {
    let fill: Color
    let ink: Color

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .foregroundStyle(ink)
            .padding(.horizontal, 10)
            .padding(.vertical, 5)
            .background(fill, in: RoundedRectangle(cornerRadius: 6, style: .continuous))
            .contentShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
            .opacity(configuration.isPressed ? 0.75 : 1)
    }
}

/// Floating, draggable Markdown/artifact overlay card with up to 4 interactive buttons.
public struct OverlayCardView: View {
    public let card: OverlayCardState
    public let style: OverlayCardStyle
    public let image: CGImage?
    /// Scrolls the buttons with the body when the display is too small to hold them all.
    let scrollsActions: Bool
    /// Lays out at natural height, with the least body room, so the store can size the card.
    let measuring: Bool
    let onElementFrame: ((OverlayCardElement, CGRect) -> Void)?
    public let onDragDelta: (CGSize) -> Void
    public let onTogglePin: () -> Void
    public let onClose: () -> Void
    public let onButtonClick: (String) -> Void

    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @State private var lastDragTranslation: CGSize = .zero

    public init(
        card: OverlayCardState,
        style: OverlayCardStyle = .system,
        image: CGImage? = nil,
        scrollsActions: Bool = false,
        measuring: Bool = false,
        onElementFrame: ((OverlayCardElement, CGRect) -> Void)? = nil,
        onDragDelta: @escaping (CGSize) -> Void = { _ in },
        onTogglePin: @escaping () -> Void = {},
        onClose: @escaping () -> Void = {},
        onButtonClick: @escaping (String) -> Void = { _ in }
    ) {
        self.card = card
        self.style = style
        self.image = image
        self.scrollsActions = scrollsActions
        self.measuring = measuring
        self.onElementFrame = onElementFrame
        self.onDragDelta = onDragDelta
        self.onTogglePin = onTogglePin
        self.onClose = onClose
        self.onButtonClick = onButtonClick
    }

    private var palette: OverlayCardPalette { scheme == .dark ? style.dark : style.light }
    private var ink: Color { contrast == .increased ? .primary : palette.ink }
    private var bodyFont: Font { .system(size: 14 * style.textScale) }
    private var captionSize: CGFloat { 11 * style.textScale }
    private static let coordinateSpace = "softmax-overlay-card"

    public var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            header
            Divider()
            if measuring {
                Color.clear.frame(height: 60 * style.textScale)
                actionBar
            } else if scrollsActions {
                ScrollView {
                    VStack(alignment: .leading, spacing: 10) {
                        content
                        actionBar
                    }
                }
            } else {
                ScrollView { content }
                actionBar
            }
        }
        .padding(14)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .font(bodyFont)
        .foregroundStyle(ink)
        .tint(palette.accent)
        .background {
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .fill(palette.background)
                .shadow(color: Color.black.opacity(0.22), radius: 14, y: 6)
        }
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(
                    reduceMotion || contrast == .increased ? ink.opacity(0.65) : palette.border,
                    lineWidth: reduceMotion || contrast == .increased ? 2 : 1
                )
        )
        .coordinateSpace(.named(Self.coordinateSpace))
        .accessibilityElement(children: .contain)
        .accessibilityLabel(card.title)
    }

    private var header: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Image(systemName: "line.3.horizontal")
                .font(.system(size: captionSize))
                .accessibilityHidden(true)
            Text(card.displayTitle)
                .font(.system(size: 14 * style.textScale, weight: .semibold))
                .lineLimit(2)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background { frameReporter(.title) }
                .help(card.title)
            if card.pinnable {
                Button(action: onTogglePin) {
                    Image(systemName: card.isPinned ? "pin.fill" : "pin")
                        .font(.system(size: captionSize))
                }
                .buttonStyle(.plain)
                .accessibilityLabel(card.isPinned ? "Unpin card" : "Pin card")
                .background { frameReporter(.pin) }
            }
            Button(action: onClose) {
                Image(systemName: "xmark")
                    .font(.system(size: captionSize, weight: .semibold))
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Dismiss card")
            .background { frameReporter(.dismiss) }
        }
        .contentShape(Rectangle())
        .gesture(
            DragGesture(minimumDistance: 2)
                .onChanged { value in
                    let delta = CGSize(
                        width: value.translation.width - lastDragTranslation.width,
                        height: value.translation.height - lastDragTranslation.height
                    )
                    lastDragTranslation = value.translation
                    onDragDelta(delta)
                }
                .onEnded { _ in
                    lastDragTranslation = .zero
                }
        )
    }

    @ViewBuilder
    private var content: some View {
        if let image {
            OverlayImageCardView(image: image, caption: card.markdown, captionSize: captionSize)
        } else {
            markdownBody.frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    @ViewBuilder
    private var markdownBody: some View {
        if let attributed = try? AttributedString(
            markdown: card.markdown,
            options: AttributedString.MarkdownParsingOptions(interpretedSyntax: .inlineOnlyPreservingWhitespace)
        ) {
            Text(attributed)
                .textSelection(.enabled)
        } else {
            Text(card.markdown)
                .textSelection(.enabled)
        }
    }

    /// One row when every label fits on one line, otherwise full-width buttons whose labels wrap.
    @ViewBuilder
    private var actionBar: some View {
        if !card.actions.isEmpty {
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 8) { actionButtons(stacked: false) }
                VStack(spacing: 8) { actionButtons(stacked: true) }
            }
        }
    }

    private func actionButtons(stacked: Bool) -> some View {
        ForEach(card.actions.prefix(OverlayLimits.maxButtonsPerCard), id: \.actionID) { action in
            Button {
                onButtonClick(action.actionID)
            } label: {
                Text(action.label)
                    .multilineTextAlignment(.center)
                    .fixedSize(horizontal: !stacked, vertical: true)
                    .frame(maxWidth: stacked ? .infinity : nil)
            }
            .buttonStyle(OverlayCardButtonStyle(fill: palette.accent, ink: palette.accentInk))
            .background { frameReporter(.action(action.actionID)) }
            .accessibilityIdentifier("overlay.card.\(card.id).action.\(action.actionID)")
        }
    }

    @ViewBuilder
    private func frameReporter(_ element: OverlayCardElement) -> some View {
        if let onElementFrame {
            GeometryReader { proxy in
                let frame = proxy.frame(in: .named(Self.coordinateSpace))
                Color.clear
                    .onAppear { onElementFrame(element, frame) }
                    .onChange(of: frame) { _, changed in onElementFrame(element, changed) }
            }
        }
    }
}
