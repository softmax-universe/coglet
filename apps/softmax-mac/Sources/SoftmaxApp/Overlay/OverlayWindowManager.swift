import AppKit
import CoreGraphics
import Foundation

// MARK: - Shared Overlay Error & Resource Constants

/// Standard Coglet wire error codes emitted by `display.overlay`.
public enum OverlayError: Error, Equatable, Sendable {
    /// Bad message shape, out-of-range milli-coordinates, float values, or invalid enum/string bounds.
    case invalidArgument(String)
    /// Exclusive `display.overlay` resource owned by another coglet, or conflicting state.
    case conflict(String)
    /// Caller lacks authority or attempted to release another owner's lease.
    case permissionDenied(String)
    /// Live item cap (64), live card cap (8), card button cap (4), or display cap (16) exceeded.
    case resourceExhausted(String)
    /// Requested overlay item or display does not exist.
    case notFound(String)
    /// Unsupported operation for this overlay slice.
    case unsupported(String)

    public var wireCode: String {
        switch self {
        case .invalidArgument: return "invalid_argument"
        case .conflict: return "conflict"
        case .permissionDenied: return "permission_denied"
        case .resourceExhausted: return "resource_exhausted"
        case .notFound: return "not_found"
        case .unsupported: return "unsupported"
        }
    }
}

public enum OverlayLimits {
    public static let minMilli: Int = 0
    public static let maxMilli: Int = 10_000
    public static let minExtent: Int = 1
    public static let maxExtent: Int = 10_000
    public static let minPointDurationMS: UInt64 = 500
    public static let maxPointDurationMS: UInt64 = 30_000
    public static let maxIDLength: Int = 64
    public static let maxLabelLength: Int = 128
    public static let maxAnchorWindowLength: Int = 256
    public static let maxMarkdownLength: Int = 8_192
    public static let maxSayIndex: UInt64 = 65_535
    public static let maxLiveItems: Int = 64
    public static let maxLiveCards: Int = 8
    public static let maxButtonsPerCard: Int = 4
    public static let maxDisplays: Int = 16
    public static let exclusiveResourceName: String = "display.overlay"
    public static let catalogSurfaceResourceName: String = "overlay.surface"
}

// MARK: - Self-Contained Screen-Capture Exclusion Hook

/// Self-contained hook invoked whenever an overlay `NSPanel` is created or closed so
/// `screen.capture` (`SoftmaxWindowExclusion`) can exclude every overlay window number
/// without creating a compile-time dependency between `Overlay/` and `Screen/`.
@MainActor
public protocol OverlayWindowExclusionHook: AnyObject {
    func registerOverlayWindowNumber(_ windowNumber: Int)
    func unregisterOverlayWindowNumber(_ windowNumber: Int)
}

// MARK: - Display Descriptors & Provider

/// Integer-scaled display descriptor mapping macOS `NSScreen` geometry to `overlay-rect`.
public struct OverlayDisplayDescriptor: Equatable, Sendable {
    public let displayID: UInt64
    public let frame: CGRect
    public let scaleMilli: UInt64

    public init(displayID: UInt64, frame: CGRect, scaleMilli: UInt64 = 2_000) {
        self.displayID = displayID
        self.frame = frame
        self.scaleMilli = max(1_000, min(4_000, scaleMilli))
    }

    /// Integer bounds matching `overlay-rect` (`RectPx`).
    public var overlayRect: OverlayDisplayRect {
        OverlayDisplayRect(
            displayID: displayID,
            x: Int64(frame.origin.x.rounded()),
            y: Int64(frame.origin.y.rounded()),
            width: UInt64(max(1, min(32_768, Int(frame.size.width.rounded())))),
            height: UInt64(max(1, min(32_768, Int(frame.size.height.rounded())))),
            scaleMilli: scaleMilli
        )
    }
}

/// Closed integer rectangle matching `overlay-rect` in `overlay.catalog.v1.json`.
public struct OverlayDisplayRect: Equatable, Sendable {
    public let displayID: UInt64
    public let x: Int64
    public let y: Int64
    public let width: UInt64
    public let height: UInt64
    public let scaleMilli: UInt64

    public init(
        displayID: UInt64,
        x: Int64,
        y: Int64,
        width: UInt64,
        height: UInt64,
        scaleMilli: UInt64
    ) {
        self.displayID = displayID
        self.x = x
        self.y = y
        self.width = width
        self.height = height
        self.scaleMilli = scaleMilli
    }
}

@MainActor
public protocol OverlayDisplayProvider: AnyObject {
    func activeDisplays() -> [OverlayDisplayDescriptor]
}

@MainActor
public final class SystemOverlayDisplayProvider: OverlayDisplayProvider {
    public init() {}

    public func activeDisplays() -> [OverlayDisplayDescriptor] {
        NSScreen.screens.prefix(OverlayLimits.maxDisplays).enumerated().map { index, screen in
            let screenNumber = (screen.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? NSNumber)?.uint64Value
                ?? UInt64(index)
            let scale = UInt64(max(1_000, min(4_000, Int((screen.backingScaleFactor * 1_000.0).rounded()))))
            return OverlayDisplayDescriptor(
                displayID: screenNumber,
                frame: screen.frame,
                scaleMilli: scale
            )
        }
    }
}

// MARK: - Overlay Panel & Click-Through Canvas View

/// Flipped transparent root view inside each overlay panel.
/// Click-through everywhere except inside mounted interactive card subviews.
@MainActor
public final class OverlayCanvasView: NSView {
    private var interactiveViews: [NSView] = []

    public override var isFlipped: Bool { true }

    public override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        wantsLayer = true
        layer?.backgroundColor = NSColor.clear.cgColor
    }

    @available(*, unavailable)
    public required init?(coder: NSCoder) {
        fatalError("init(coder:) is unavailable")
    }

    public func registerInteractiveView(_ view: NSView) {
        if !interactiveViews.contains(where: { $0 === view }) {
            interactiveViews.append(view)
        }
    }

    public func unregisterInteractiveView(_ view: NSView) {
        interactiveViews.removeAll { $0 === view }
    }

    public var hasInteractiveViews: Bool {
        !interactiveViews.isEmpty
    }

    public override func hitTest(_ point: NSPoint) -> NSView? {
        let selfPoint = superview.map { convert(point, from: $0) } ?? point
        for view in interactiveViews.reversed() where !view.isHidden {
            if view.frame.contains(selfPoint) {
                return view.hitTest(selfPoint) ?? view
            }
        }
        return nil
    }
}

/// Abstract panel surface so unit tests can inspect real `NSPanel` properties or run headless fakes.
@MainActor
public protocol OverlaySurfaceWindow: AnyObject {
    var displayID: UInt64 { get }
    var overlayWindowNumber: Int { get }
    var overlayFrame: CGRect { get }
    var overlayLevel: NSWindow.Level { get }
    var overlayCollectionBehavior: NSWindow.CollectionBehavior { get }
    var isOverlayOpaque: Bool { get }
    var overlayIgnoresMouseEvents: Bool { get set }
    var isOverlayVisible: Bool { get }
    var canvasView: OverlayCanvasView { get }

    func updateFrame(_ frame: CGRect)
    func showOverlay()
    func hideOverlay()
    func closeOverlay()
}

/// Non-activating, transparent, `.screenSaver`-level `NSPanel` spanning a single display.
@MainActor
public final class OverlaySurfacePanel: NSPanel, OverlaySurfaceWindow {
    public let displayID: UInt64
    public let canvasView: OverlayCanvasView
    private var allowsKeyForInteractiveCards = false

    public init(display: OverlayDisplayDescriptor) {
        self.displayID = display.displayID
        self.canvasView = OverlayCanvasView(frame: CGRect(origin: .zero, size: display.frame.size))
        super.init(
            contentRect: display.frame,
            styleMask: [.borderless, .nonactivatingPanel],
            backing: .buffered,
            defer: false
        )
        title = "Softmax Overlay (\(display.displayID))"
        identifier = NSUserInterfaceItemIdentifier("softmax.overlay.\(display.displayID)")
        level = .screenSaver
        collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .stationary, .ignoresCycle]
        isOpaque = false
        backgroundColor = .clear
        hasShadow = false
        hidesOnDeactivate = false
        isReleasedWhenClosed = false
        ignoresMouseEvents = true
        contentView = canvasView
    }

    public override var canBecomeKey: Bool { allowsKeyForInteractiveCards }
    public override var canBecomeMain: Bool { false }

    public var overlayWindowNumber: Int { windowNumber }
    public var overlayFrame: CGRect { frame }
    public var overlayLevel: NSWindow.Level { level }
    public var overlayCollectionBehavior: NSWindow.CollectionBehavior { collectionBehavior }
    public var isOverlayOpaque: Bool { isOpaque }
    public var overlayIgnoresMouseEvents: Bool {
        get { ignoresMouseEvents }
        set {
            ignoresMouseEvents = newValue
            allowsKeyForInteractiveCards = !newValue
        }
    }
    public var isOverlayVisible: Bool { isVisible }

    public func updateFrame(_ frame: CGRect) {
        setFrame(frame, display: true)
        canvasView.frame = CGRect(origin: .zero, size: frame.size)
    }

    public func showOverlay() {
        orderFrontRegardless()
    }

    public func hideOverlay() {
        orderOut(nil)
    }

    public func closeOverlay() {
        orderOut(nil)
        close()
    }
}

// MARK: - Overlay Window Manager

/// Manages one transparent, non-activating `.screenSaver`-level `NSPanel` (`.canJoinAllSpaces`)
/// per active display, coordinating click-through vs interactive card regions and invoking the
/// exclusion hook on every panel lifecycle transition.
@MainActor
public final class OverlayWindowManager {
    public typealias PanelFactory = @MainActor (OverlayDisplayDescriptor) -> any OverlaySurfaceWindow

    private let displayProvider: any OverlayDisplayProvider
    private let panelFactory: PanelFactory
    private var descriptors: [UInt64: OverlayDisplayDescriptor] = [:]
    private var panels: [UInt64: any OverlaySurfaceWindow] = [:]
    private var registeredWindowNumbersByDisplay: [UInt64: Int] = [:]
    private var interactiveCardCountsByDisplay: [UInt64: Int] = [:]
    private var screenObserver: NSObjectProtocol?

    /// Protocol-based exclusion hook (preferred when integrating `SoftmaxWindowExclusion`).
    public weak var exclusionHook: (any OverlayWindowExclusionHook)?

    /// Closure-based exclusion hook: `(windowNumber, isRegistered)`.
    public var onWindowNumberChanged: (@MainActor (Int, Bool) -> Void)?

    public init(
        displayProvider: any OverlayDisplayProvider = SystemOverlayDisplayProvider(),
        observeScreenChanges: Bool = true,
        exclusionHook: (any OverlayWindowExclusionHook)? = nil,
        onWindowNumberChanged: (@MainActor (Int, Bool) -> Void)? = nil,
        panelFactory: PanelFactory? = nil
    ) {
        self.displayProvider = displayProvider
        self.exclusionHook = exclusionHook
        self.onWindowNumberChanged = onWindowNumberChanged
        self.panelFactory = panelFactory ?? { descriptor in
            OverlaySurfacePanel(display: descriptor)
        }
        refreshDisplayDescriptors()

        if observeScreenChanges {
            screenObserver = NotificationCenter.default.addObserver(
                forName: NSApplication.didChangeScreenParametersNotification,
                object: nil,
                queue: .main
            ) { [weak self] _ in
                Task { @MainActor [weak self] in
                    self?.reconcileDisplays()
                }
            }
        }
    }

    /// Snapshot of currently known active display IDs, ordered deterministically.
    public var activeDisplayIDs: [UInt64] {
        descriptors.keys.sorted()
    }

    /// Snapshot of all currently registered overlay panel window numbers.
    public var registeredWindowNumbers: Set<Int> {
        Set(registeredWindowNumbersByDisplay.values)
    }

    /// True if any overlay panel is currently visible on screen.
    public var hasVisiblePanels: Bool {
        panels.values.contains { $0.isOverlayVisible }
    }

    /// Look up display descriptor by ID, refreshing display inventory if needed.
    public func descriptor(for displayID: UInt64) -> OverlayDisplayDescriptor? {
        if let cached = descriptors[displayID] {
            return cached
        }
        refreshDisplayDescriptors()
        return descriptors[displayID]
    }

    /// Ensures a transparent `.screenSaver`-level panel exists for `displayID`,
    /// registers its window number with the exclusion hook, and orders it front.
    @discardableResult
    public func ensurePanel(for displayID: UInt64, show: Bool = true) throws -> any OverlaySurfaceWindow {
        if let existing = panels[displayID] {
            if let descriptor = descriptors[displayID] {
                existing.updateFrame(descriptor.frame)
            }
            if show {
                existing.showOverlay()
            }
            registerWindowNumberIfNeeded(for: displayID, panel: existing)
            return existing
        }

        guard let descriptor = descriptor(for: displayID) else {
            throw OverlayError.notFound("unknown display_id \(displayID)")
        }

        let panel = panelFactory(descriptor)
        panels[displayID] = panel
        panel.overlayIgnoresMouseEvents = (interactiveCardCountsByDisplay[displayID] ?? 0) == 0
        registerWindowNumberIfNeeded(for: displayID, panel: panel)
        if show {
            panel.showOverlay()
            registerWindowNumberIfNeeded(for: displayID, panel: panel)
        }
        return panel
    }

    /// Ensures one panel exists for every currently active display.
    @discardableResult
    public func ensurePanelsForAllActiveDisplays(show: Bool = false) -> [any OverlaySurfaceWindow] {
        refreshDisplayDescriptors()
        var created: [any OverlaySurfaceWindow] = []
        for displayID in activeDisplayIDs {
            if let panel = try? ensurePanel(for: displayID, show: show) {
                created.append(panel)
            }
        }
        return created
    }

    /// Returns the existing panel for `displayID`, if created.
    public func panel(for displayID: UInt64) -> (any OverlaySurfaceWindow)? {
        panels[displayID]
    }

    /// Updates click-through state for a display based on whether interactive card controls are present.
    public func setInteractiveCardCount(_ count: Int, for displayID: UInt64) {
        let clamped = max(0, count)
        interactiveCardCountsByDisplay[displayID] = clamped
        if let panel = panels[displayID] {
            panel.overlayIgnoresMouseEvents = (clamped == 0)
        }
    }

    /// Refreshes active display inventory, updates frames for live displays, and closes + unregisters
    /// panels for any disconnected display.
    public func reconcileDisplays() {
        refreshDisplayDescriptors()
        let activeIDs = Set(descriptors.keys)

        for (displayID, panel) in panels where !activeIDs.contains(displayID) {
            closePanel(for: displayID, panel: panel)
        }

        for (displayID, descriptor) in descriptors {
            if let panel = panels[displayID] {
                panel.updateFrame(descriptor.frame)
            }
        }
    }

    /// Hides all panels without destroying them (keeps exclusion registrations valid while panels exist).
    public func hideAllPanels() {
        for (displayID, panel) in panels {
            interactiveCardCountsByDisplay[displayID] = 0
            panel.overlayIgnoresMouseEvents = true
            panel.hideOverlay()
        }
    }

    /// Closes a single display's overlay panel and unregisters its window number from exclusion.
    public func closePanel(for displayID: UInt64) {
        guard let panel = panels[displayID] else { return }
        closePanel(for: displayID, panel: panel)
    }

    /// Closes all overlay panels and unregisters every window number from the exclusion hook.
    public func closeAllPanels() {
        let currentPanels = panels
        for (displayID, panel) in currentPanels {
            closePanel(for: displayID, panel: panel)
        }
        interactiveCardCountsByDisplay.removeAll()
    }

    /// Tears down screen change observers and closes all panels cleanly.
    public func shutdown() {
        if let observer = screenObserver {
            NotificationCenter.default.removeObserver(observer)
            screenObserver = nil
        }
        closeAllPanels()
    }

    private func refreshDisplayDescriptors() {
        let active = displayProvider.activeDisplays().prefix(OverlayLimits.maxDisplays)
        var next: [UInt64: OverlayDisplayDescriptor] = [:]
        for item in active {
            next[item.displayID] = item
        }
        descriptors = next
    }

    private func registerWindowNumberIfNeeded(for displayID: UInt64, panel: any OverlaySurfaceWindow) {
        let number = panel.overlayWindowNumber
        guard number > 0 else { return }
        if let previous = registeredWindowNumbersByDisplay[displayID] {
            if previous == number {
                return
            }
            unregisterWindowNumber(previous)
        }
        registeredWindowNumbersByDisplay[displayID] = number
        exclusionHook?.registerOverlayWindowNumber(number)
        onWindowNumberChanged?(number, true)
    }

    private func closePanel(for displayID: UInt64, panel: any OverlaySurfaceWindow) {
        panels.removeValue(forKey: displayID)
        interactiveCardCountsByDisplay.removeValue(forKey: displayID)
        if let number = registeredWindowNumbersByDisplay.removeValue(forKey: displayID) {
            unregisterWindowNumber(number)
        }
        panel.closeOverlay()
    }

    private func unregisterWindowNumber(_ number: Int) {
        exclusionHook?.unregisterOverlayWindowNumber(number)
        onWindowNumberChanged?(number, false)
    }
}
