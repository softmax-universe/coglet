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
    private var cardOrder: [String] = []
    private var hostedViews: [String: NSView] = [:]
    private weak var canvasByCardIDLookup: OverlayWindowManager?

    public var onAction: (@MainActor (OverlayActionEvent) -> Void)?
    public var onUserClose: (@MainActor (String) -> Void)?

    public init(
        onAction: (@MainActor (OverlayActionEvent) -> Void)? = nil,
        onUserClose: (@MainActor (String) -> Void)? = nil
    ) {
        self.onAction = onAction
        self.onUserClose = onUserClose
    }

    public var liveCards: [OverlayCardState] {
        cardOrder.compactMap { cardsByID[$0] }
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

        let originPoint = anchor.point(in: display.frame.size)
        let cardSize = Self.defaultCardSize
        let clampedX = max(8, min(originPoint.x, max(8, display.frame.size.width - cardSize.width - 8)))
        let clampedY = max(8, min(originPoint.y, max(8, display.frame.size.height - cardSize.height - 8)))
        let frame = CGRect(x: clampedX, y: clampedY, width: cardSize.width, height: cardSize.height)

        let existing = cardsByID[id]
        let state = OverlayCardState(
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

        if existing == nil {
            cardOrder.append(id)
        }
        cardsByID[id] = state
        images[id] = nil
        canvasByCardIDLookup = windowManager

        if let canvas {
            mountCardView(state, on: canvas)
            windowManager?.setInteractiveCardCount(liveCardCount(on: display.displayID), for: display.displayID)
        }
        return state
    }

    /// Translates a card by drag delta while keeping it attached to its overlay surface.
    public func moveCard(id: String, delta: CGSize) {
        guard var card = cardsByID[id] else { return }
        card.dragOffset = CGSize(
            width: card.dragOffset.width + delta.width,
            height: card.dragOffset.height + delta.height
        )
        cardsByID[id] = card
        hostedViews[id]?.frame = card.effectiveFrame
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
        cardOrder.removeAll { $0 == id }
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
        cardOrder.removeAll()
        for displayID in affectedDisplays {
            canvasByCardIDLookup?.setInteractiveCardCount(0, for: displayID)
        }
    }

    private func mountCardView(_ card: OverlayCardState, on canvas: OverlayCanvasView) {
        if let existing = hostedViews[card.id] as? NSHostingView<OverlayCardView> {
            existing.rootView = makeSwiftUIView(for: card)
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

    private func makeSwiftUIView(for card: OverlayCardState) -> OverlayCardView {
        OverlayCardView(
            card: card,
            image: images[card.id],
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

// MARK: - SwiftUI Card View

/// Floating, draggable Markdown/artifact overlay card with up to 4 interactive buttons.
public struct OverlayCardView: View {
    public let card: OverlayCardState
    public let image: CGImage?
    public let onDragDelta: (CGSize) -> Void
    public let onTogglePin: () -> Void
    public let onClose: () -> Void
    public let onButtonClick: (String) -> Void

    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var lastDragTranslation: CGSize = .zero

    public init(
        card: OverlayCardState,
        image: CGImage? = nil,
        onDragDelta: @escaping (CGSize) -> Void = { _ in },
        onTogglePin: @escaping () -> Void = {},
        onClose: @escaping () -> Void = {},
        onButtonClick: @escaping (String) -> Void = { _ in }
    ) {
        self.card = card
        self.image = image
        self.onDragDelta = onDragDelta
        self.onTogglePin = onTogglePin
        self.onClose = onClose
        self.onButtonClick = onButtonClick
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            header
            Divider()
            ScrollView {
                if let image {
                    OverlayImageCardView(image: image, caption: card.markdown)
                } else {
                    markdownBody.frame(maxWidth: .infinity, alignment: .leading)
                }
            }
            if !card.actions.isEmpty {
                actionBar
            }
        }
        .padding(14)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(
                    reduceMotion ? Color.primary.opacity(0.65) : Color.primary.opacity(0.18),
                    lineWidth: reduceMotion ? 2 : 1
                )
        )
        .shadow(color: Color.black.opacity(0.22), radius: 14, y: 6)
        .accessibilityElement(children: .contain)
        .accessibilityLabel(card.title)
    }

    private var header: some View {
        HStack(spacing: 8) {
            Image(systemName: "line.3.horizontal")
                .font(.caption)
                .foregroundStyle(.secondary)
                .accessibilityHidden(true)
            Text(card.title)
                .font(.system(size: 14, weight: .semibold))
                .lineLimit(1)
            Spacer(minLength: 4)
            if card.pinnable {
                Button(action: onTogglePin) {
                    Image(systemName: card.isPinned ? "pin.fill" : "pin")
                        .font(.caption)
                }
                .buttonStyle(.borderless)
                .accessibilityLabel(card.isPinned ? "Unpin card" : "Pin card")
            }
            Button(action: onClose) {
                Image(systemName: "xmark")
                    .font(.caption.weight(.semibold))
            }
            .buttonStyle(.borderless)
            .accessibilityLabel("Dismiss card")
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
    private var markdownBody: some View {
        if let attributed = try? AttributedString(
            markdown: card.markdown,
            options: AttributedString.MarkdownParsingOptions(interpretedSyntax: .inlineOnlyPreservingWhitespace)
        ) {
            Text(attributed)
                .font(.system(size: 13))
                .textSelection(.enabled)
        } else {
            Text(card.markdown)
                .font(.system(size: 13))
                .textSelection(.enabled)
        }
    }

    private var actionBar: some View {
        HStack(spacing: 8) {
            ForEach(card.actions.prefix(OverlayLimits.maxButtonsPerCard), id: \.actionID) { action in
                Button(action.label) {
                    onButtonClick(action.actionID)
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.small)
                .accessibilityIdentifier("overlay.card.\(card.id).action.\(action.actionID)")
            }
        }
    }
}
