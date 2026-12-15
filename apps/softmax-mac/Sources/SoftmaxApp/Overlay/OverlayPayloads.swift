import AppKit
import CoreGraphics
import Foundation

// MARK: - Wire Enums, Payloads & Events (`overlay.catalog.v1.json`)

public enum OverlayItemKind: String, Equatable, Sendable, Codable {
    case point
    case highlight
    case card
    case sketch
    case figure
}

public enum OverlayDismissReason: String, CaseIterable, Equatable, Sendable, Codable {
    case userEscape = "user_escape"
    case userClose = "user_close"
    case expired = "expired"
    case windowClosed = "window_closed"
    case kill = "kill"
}

public struct OverlayDismissedEvent: Equatable, Sendable {
    public let id: String?
    public let reason: OverlayDismissReason

    public init(id: String? = nil, reason: OverlayDismissReason) {
        self.id = id
        self.reason = reason
    }
}

public enum OverlayEvent: Equatable, Sendable {
    case action(OverlayActionEvent)
    case dismissed(OverlayDismissedEvent)

    public var operationName: String {
        switch self {
        case .action: return "overlay.action"
        case .dismissed: return "overlay.dismissed"
        }
    }
}

public enum OverlayActionOutcome: Equatable, Sendable {
    case succeeded
    case cancelled
    case failed(OverlayError)
}

public struct OverlayItemSummary: Equatable, Sendable {
    public let id: String
    public let kind: OverlayItemKind
    public let displayID: UInt64
    public let bounds: OverlayDisplayRect
    public let partCount: UInt64

    public init(
        id: String,
        kind: OverlayItemKind,
        displayID: UInt64,
        bounds: OverlayDisplayRect,
        partCount: UInt64 = 0
    ) {
        self.id = id
        self.kind = kind
        self.displayID = displayID
        self.bounds = bounds
        self.partCount = partCount
    }
}

/// Snapshot matching `overlay-state-result` in `overlay.catalog.v1.json`.
public struct OverlayStateSnapshot: Equatable, Sendable {
    public let visible: Bool
    public let paused: Bool
    public let displayIDs: [UInt64]
    public let items: [OverlayItemSummary]

    public init(
        visible: Bool,
        paused: Bool,
        displayIDs: [UInt64],
        items: [OverlayItemSummary]
    ) {
        self.visible = visible
        self.paused = paused
        self.displayIDs = displayIDs
        self.items = items
    }
}

public struct OverlayPointPayload: Equatable, Sendable {
    public let id: String
    public let displayID: UInt64
    public let point: OverlayMilliPoint
    public let label: String?
    public let durationMS: UInt64
    public let paceStream: String?
    public let sayIndex: UInt64?

    public init(
        id: String,
        displayID: UInt64,
        xMilli: Int,
        yMilli: Int,
        label: String? = nil,
        durationMS: UInt64,
        paceStream: String? = nil,
        sayIndex: UInt64? = nil
    ) throws {
        try OverlayValidation.validateID(id, field: "id")
        let validatedPoint = try OverlayMilliPoint(xMilli: xMilli, yMilli: yMilli)
        if let label { try OverlayValidation.validateLabel(label, field: "label") }
        guard (OverlayLimits.minPointDurationMS...OverlayLimits.maxPointDurationMS).contains(durationMS) else {
            throw OverlayError.invalidArgument("duration_ms \(durationMS) out of range 500...30000")
        }
        if let paceStream { try OverlayValidation.validateStreamID(paceStream) }
        if let sayIndex { try OverlayValidation.validateSayIndex(sayIndex) }

        self.id = id
        self.displayID = displayID
        self.point = validatedPoint
        self.label = label
        self.durationMS = durationMS
        self.paceStream = paceStream
        self.sayIndex = sayIndex
    }
}

public struct OverlayHighlightPayload: Equatable, Sendable {
    public let id: String
    public let displayID: UInt64
    public let rect: OverlayMilliRect
    public let style: OverlayHighlightStyle
    public let tone: OverlayToneToken
    public let label: String?
    public let anchorWindow: String?
    public let paceStream: String?
    public let sayIndex: UInt64?

    public init(
        id: String,
        displayID: UInt64,
        rect: OverlayMilliRect,
        style: OverlayHighlightStyle,
        tone: OverlayToneToken,
        label: String? = nil,
        anchorWindow: String? = nil,
        paceStream: String? = nil,
        sayIndex: UInt64? = nil
    ) throws {
        try OverlayValidation.validateID(id, field: "id")
        if let label { try OverlayValidation.validateLabel(label, field: "label") }
        if let anchorWindow {
            guard !anchorWindow.isEmpty, anchorWindow.count <= OverlayLimits.maxAnchorWindowLength else {
                throw OverlayError.invalidArgument("anchor_window must be 1...256 characters")
            }
        }
        if let paceStream { try OverlayValidation.validateStreamID(paceStream) }
        if let sayIndex { try OverlayValidation.validateSayIndex(sayIndex) }

        self.id = id
        self.displayID = displayID
        self.rect = rect
        self.style = style
        self.tone = tone
        self.label = label
        self.anchorWindow = anchorWindow
        self.paceStream = paceStream
        self.sayIndex = sayIndex
    }
}

public struct OverlayCardPayload: Equatable, Sendable {
    public let id: String
    public let displayID: UInt64
    public let anchor: OverlayMilliPoint
    public let title: String
    public let markdown: String
    public let pinnable: Bool
    public let actions: [OverlayCardActionButton]

    public init(
        id: String,
        displayID: UInt64,
        xMilli: Int,
        yMilli: Int,
        title: String,
        markdown: String,
        pinnable: Bool,
        actions: [OverlayCardActionButton] = []
    ) throws {
        try OverlayValidation.validateID(id, field: "id")
        let validatedAnchor = try OverlayMilliPoint(xMilli: xMilli, yMilli: yMilli)
        try OverlayValidation.validateLabel(title, field: "title")
        guard !markdown.isEmpty, markdown.count <= OverlayLimits.maxMarkdownLength else {
            throw OverlayError.invalidArgument("markdown must be 1...8192 characters")
        }
        guard actions.count <= OverlayLimits.maxButtonsPerCard else {
            throw OverlayError.resourceExhausted("card actions count \(actions.count) exceeds max \(OverlayLimits.maxButtonsPerCard)")
        }

        self.id = id
        self.displayID = displayID
        self.anchor = validatedAnchor
        self.title = title
        self.markdown = markdown
        self.pinnable = pinnable
        self.actions = actions
    }
}

public struct OverlayTargetPayload: Equatable, Sendable {
    public let id: String?

    public init(id: String? = nil) throws {
        if let id { try OverlayValidation.validateID(id, field: "id") }
        self.id = id
    }
}
