import AppKit
import CoreGraphics
import Foundation

// MARK: - Hardware Escape Kill-Switch Monitor

/// Abstraction over macOS local + global `Escape` (keyCode 53) monitoring so `OverlayAdapter`
/// clears all overlays immediately without waiting for a coglet step and remains deterministically testable.
@MainActor
public protocol OverlayEscapeKeyMonitor: AnyObject {
    func start(onEscape: @escaping @MainActor () -> Bool)
    func stop()
}

/// Listen-only Escape monitor using local + global `NSEvent` monitors (never prompts for TCC).
@MainActor
public final class AppKitOverlayEscapeKeyMonitor: OverlayEscapeKeyMonitor {
    private static let escapeKeyCode: UInt16 = 53
    private var localMonitor: Any?
    private var globalMonitor: Any?

    public init() {}

    public func start(onEscape: @escaping @MainActor () -> Bool) {
        guard localMonitor == nil else { return }
        localMonitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { event in
            guard event.keyCode == Self.escapeKeyCode else { return event }
            return onEscape() ? nil : event
        }
        globalMonitor = NSEvent.addGlobalMonitorForEvents(matching: .keyDown) { event in
            guard event.keyCode == Self.escapeKeyCode else { return }
            Task { @MainActor in
                _ = onEscape()
            }
        }
    }

    public func stop() {
        if let localMonitor {
            NSEvent.removeMonitor(localMonitor)
            self.localMonitor = nil
        }
        if let globalMonitor {
            NSEvent.removeMonitor(globalMonitor)
            self.globalMonitor = nil
        }
    }
}

// MARK: - Pending Action Record

private struct PendingOverlayAction {
    let actionID: String
    let overlayID: String?
    let owner: String
    let completion: @MainActor (OverlayActionOutcome) -> Void
}

// MARK: - Overlay Adapter (`display.overlay`)

/// Native macOS adapter implementing Slice S3a (`display.overlay` / `overlay.control`):
/// - Exclusive single-owner `display.overlay` resource enforcement
/// - Float-free milli-coordinate (`0...10000`) & closed schema validation
/// - Max-item (64), max-card (8), and max-button (4) cap enforcement (`resource_exhausted`)
/// - Smooth Core Animation pointer/highlights with Reduce Motion static fallback
/// - Draggable pinned Markdown cards emitting `overlay.action`
/// - Optional AX scroll-following and window-close dismissal
/// - Speech pacing (`speech.position`) and barge-in pause without wiping live marks (`speech.barge_in`)
/// - Hardware `Escape` kill switch + menu-bar **Dismiss Overlay** instant clear + pending cancellation
@MainActor
public final class OverlayAdapter {
    public let windowManager: OverlayWindowManager
    public let pointerStage: OverlayPointerStage
    public let cardStore: OverlayCardStore
    public let scrollFollower: OverlayScrollFollower
    public let speechPacer: OverlaySpeechPacer

    public var workerSupervisor: OverlayWorkerSupervisor?
    public let metalStages = OverlayMetalStageStore()
    var sketches: [String: OverlaySketchRuntime] = [:]
    var figures: [String: OverlayFigureRuntime] = [:]
    var proceduralItems: [String: OverlayItemSummary] = [:]
    var buildTickets: [String: UUID] = [:]
    /// Kind of every in-flight build (same keys as `buildTickets`): in-flight builds hold a
    /// reservation against the 64-item and 2-stage caps so concurrent builds cannot overshoot them.
    var buildKinds: [String: OverlayItemKind] = [:]
    /// Sketch ids that asked for `sound_cues`; the cue plays when a part is actually revealed.
    var soundCueSketches: Set<String> = []
    /// Display of every live INTERACTIVE 3D stage (they count as interactive regions next to cards).
    var interactiveStageDisplays: [String: UInt64] = [:]
    /// Opt-in host callback; the host applies mute, settings and speech ducking.
    public var onDrawingCue: (@MainActor () -> Void)?
    /// Reduce Motion probe for the drawing cue (injectable for tests).
    public var drawingCueReduceMotion: @MainActor () -> Bool = { NSWorkspace.shared.accessibilityDisplayShouldReduceMotion }
    private let escapeMonitor: any OverlayEscapeKeyMonitor
    private var activeOwner: String?
    private var liveItemKinds: [String: OverlayItemKind] = [:]
    private var liveItemOrder: [String] = []
    private var pendingActions: [String: PendingOverlayAction] = [:]
    private var pendingOrder: [String] = []

    /// Emits `overlay.action` and `overlay.dismissed` events upward to the runtime session.
    public var onEvent: (@MainActor (OverlayEvent) -> Void)?
    /// Notifies the host UI (e.g. menu bar) whenever overlay visibility changes.
    public var onVisibilityChanged: (@MainActor (Bool) -> Void)?

    public init(
        windowManager: OverlayWindowManager? = nil,
        pointerStage: OverlayPointerStage? = nil,
        cardStore: OverlayCardStore? = nil,
        scrollFollower: OverlayScrollFollower? = nil,
        speechPacer: OverlaySpeechPacer? = nil,
        escapeMonitor: (any OverlayEscapeKeyMonitor)? = nil,
        onEvent: (@MainActor (OverlayEvent) -> Void)? = nil
    ) {
        self.windowManager = windowManager ?? OverlayWindowManager()
        self.pointerStage = pointerStage ?? OverlayPointerStage()
        self.cardStore = cardStore ?? OverlayCardStore()
        self.scrollFollower = scrollFollower ?? OverlayScrollFollower()
        self.speechPacer = speechPacer ?? OverlaySpeechPacer()
        self.escapeMonitor = escapeMonitor ?? AppKitOverlayEscapeKeyMonitor()
        self.onEvent = onEvent
        self.workerSupervisor = try? OverlayWorkerSupervisor.bundled()

        wireSubsystems()
    }

    // MARK: - Observable State

    public var currentOwner: String? {
        activeOwner
    }

    public var isVisible: Bool {
        !liveItemKinds.isEmpty
    }

    public var isPaused: Bool {
        speechPacer.isPaused || pointerStage.isPaused
    }

    public var liveItemCount: Int {
        liveItemKinds.count
    }

    public var pendingActionCount: Int {
        pendingActions.count
    }

    // MARK: - Exclusive `display.overlay` Resource Ownership

    /// Acquires the exclusive `display.overlay` lease for `owner`.
    /// Fails with `OverlayError.conflict` if another coglet currently owns `display.overlay`.
    public func acquireExclusiveResource(owner: String) throws {
        try OverlayValidation.validateOwner(owner)
        if let existing = activeOwner, existing != owner {
            throw OverlayError.conflict("\(OverlayLimits.exclusiveResourceName) is already owned by '\(existing)'")
        }
        activeOwner = owner
    }

    /// Releases the exclusive `display.overlay` lease held by `owner`, clearing its live overlays
    /// and cancelling any pending actions. Fails with `.permissionDenied` if another owner holds it.
    public func releaseExclusiveResource(owner: String, reason: OverlayDismissReason = .kill) throws {
        guard let existing = activeOwner else { return }
        guard existing == owner else {
            throw OverlayError.permissionDenied("owner '\(owner)' cannot release \(OverlayLimits.exclusiveResourceName) held by '\(existing)'")
        }
        if isVisible || !pendingActions.isEmpty || !buildTickets.isEmpty {
            clearEverything(emitDismissed: true, reason: reason)
        }
        activeOwner = nil
    }

    func enforceOwnership(owner: String) throws {
        try OverlayValidation.validateOwner(owner)
        if let existing = activeOwner {
            guard existing == owner else {
                throw OverlayError.conflict("\(OverlayLimits.exclusiveResourceName) is exclusively owned by '\(existing)'")
            }
        } else {
            activeOwner = owner
        }
    }

    // MARK: - Typed Operations

    /// Read `overlay.state` snapshot. Enforces single-owner check when `owner` is supplied.
    public func state(owner: String? = nil) throws -> OverlayStateSnapshot {
        if let owner, let existing = activeOwner, existing != owner {
            throw OverlayError.conflict("\(OverlayLimits.exclusiveResourceName) is exclusively owned by '\(existing)'")
        }

        var summaries: [OverlayItemSummary] = []
        summaries.reserveCapacity(liveItemOrder.count)

        for id in liveItemOrder {
            guard let kind = liveItemKinds[id] else { continue }
            switch kind {
            case .point:
                if let p = pointerStage.activePointers[id],
                   let display = windowManager.descriptor(for: p.displayID) {
                    let bounds = OverlayDisplayRect(
                        displayID: p.displayID,
                        x: Int64((display.frame.origin.x + p.resolvedPosition.x).rounded()),
                        y: Int64((display.frame.origin.y + p.resolvedPosition.y).rounded()),
                        width: 28,
                        height: 28,
                        scaleMilli: display.scaleMilli
                    )
                    summaries.append(OverlayItemSummary(id: id, kind: .point, displayID: p.displayID, bounds: bounds))
                }
            case .highlight:
                if let h = pointerStage.activeHighlights[id],
                   let display = windowManager.descriptor(for: h.displayID) {
                    let frame = h.effectiveFrame
                    let bounds = OverlayDisplayRect(
                        displayID: h.displayID,
                        x: Int64((display.frame.origin.x + frame.origin.x).rounded()),
                        y: Int64((display.frame.origin.y + frame.origin.y).rounded()),
                        width: UInt64(max(1, min(32_768, Int(frame.size.width.rounded())))),
                        height: UInt64(max(1, min(32_768, Int(frame.size.height.rounded())))),
                        scaleMilli: display.scaleMilli
                    )
                    summaries.append(OverlayItemSummary(id: id, kind: .highlight, displayID: h.displayID, bounds: bounds))
                }
            case .card:
                if let c = cardStore.card(for: id),
                   let display = windowManager.descriptor(for: c.displayID) {
                    summaries.append(OverlayItemSummary(
                        id: id,
                        kind: .card,
                        displayID: c.displayID,
                        bounds: c.displayRect(in: display),
                        partCount: UInt64(c.actions.count)
                    ))
                }
            case .sketch, .figure:
                if let summary = proceduralItems[id] {
                    summaries.append(OverlayItemSummary(id: id, kind: kind, displayID: summary.displayID, bounds: summary.bounds,
                        partCount: UInt64(sketches[id]?.partCount ?? Int(summary.partCount))))
                }
            }
        }

        return OverlayStateSnapshot(
            visible: isVisible,
            paused: isPaused,
            displayIDs: windowManager.activeDisplayIDs,
            items: summaries
        )
    }

    /// Executes `overlay.point`. If `actionID` + `completion` are provided and `paceStream` defers reveal,
    /// the action stays pending until `speech.position` releases it or `Escape`/clear cancels it.
    public func point(
        _ payload: OverlayPointPayload,
        owner: String,
        actionID: String? = nil,
        completion: (@MainActor (OverlayActionOutcome) -> Void)? = nil
    ) throws {
        try enforceOwnership(owner: owner)
        try ensureCapacityForItem(id: payload.id)

        guard let display = windowManager.descriptor(for: payload.displayID) else {
            throw OverlayError.notFound("unknown display_id \(payload.displayID)")
        }
        let panel = try windowManager.ensurePanel(for: payload.displayID, show: true)

        cleanupPreviousKindIfChanged(id: payload.id, newKind: .point)
        let staged = (payload.paceStream != nil)
        pointerStage.showPointer(
            id: payload.id,
            display: display,
            point: payload.point,
            label: payload.label,
            durationMS: payload.durationMS,
            on: panel.canvasView,
            initiallyVisible: !staged
        )
        recordLiveItem(id: payload.id, kind: .point)
        syncEscapeMonitorAndVisibility()

        if let paceStream = payload.paceStream {
            if let actionID, let completion {
                registerPendingAction(actionID: actionID, overlayID: payload.id, owner: owner, completion: completion)
            }
            let releasedImmediately = speechPacer.register(
                overlayID: payload.id,
                paceStream: paceStream,
                sayIndex: payload.sayIndex
            )
            if releasedImmediately {
                completePendingActions(forOverlayID: payload.id, outcome: .succeeded)
            }
        } else if let actionID, let completion {
            // Non-paced pointer may stay pending while displayed if caller tracks lifecycle.
            registerPendingAction(actionID: actionID, overlayID: payload.id, owner: owner, completion: completion)
        }
    }

    /// Executes `overlay.highlight`.
    public func highlight(
        _ payload: OverlayHighlightPayload,
        owner: String,
        actionID: String? = nil,
        completion: (@MainActor (OverlayActionOutcome) -> Void)? = nil
    ) throws {
        try enforceOwnership(owner: owner)
        try ensureCapacityForItem(id: payload.id)

        guard let display = windowManager.descriptor(for: payload.displayID) else {
            throw OverlayError.notFound("unknown display_id \(payload.displayID)")
        }
        let panel = try windowManager.ensurePanel(for: payload.displayID, show: true)

        cleanupPreviousKindIfChanged(id: payload.id, newKind: .highlight)
        let staged = (payload.paceStream != nil)
        pointerStage.showHighlight(
            id: payload.id,
            display: display,
            rect: payload.rect,
            style: payload.style,
            tone: payload.tone,
            label: payload.label,
            anchorWindow: payload.anchorWindow,
            on: panel.canvasView,
            initiallyVisible: !staged
        )
        recordLiveItem(id: payload.id, kind: .highlight)

        if let anchorWindow = payload.anchorWindow {
            scrollFollower.attach(overlayID: payload.id, anchorWindow: anchorWindow)
        } else {
            scrollFollower.detach(overlayID: payload.id)
        }

        syncEscapeMonitorAndVisibility()

        if let paceStream = payload.paceStream {
            if let actionID, let completion {
                registerPendingAction(actionID: actionID, overlayID: payload.id, owner: owner, completion: completion)
            }
            let releasedImmediately = speechPacer.register(
                overlayID: payload.id,
                paceStream: paceStream,
                sayIndex: payload.sayIndex
            )
            if releasedImmediately {
                completePendingActions(forOverlayID: payload.id, outcome: .succeeded)
            }
        } else {
            completion?(.succeeded)
        }
    }

    /// Executes `overlay.card` (enforcing max 8 live cards and max 4 buttons per card).
    public func card(
        _ payload: OverlayCardPayload,
        owner: String,
        actionID: String? = nil,
        completion: (@MainActor (OverlayActionOutcome) -> Void)? = nil
    ) throws {
        try enforceOwnership(owner: owner)
        try ensureCapacityForItem(id: payload.id)

        guard let display = windowManager.descriptor(for: payload.displayID) else {
            throw OverlayError.notFound("unknown display_id \(payload.displayID)")
        }
        if cardStore.card(for: payload.id) == nil && cardStore.count >= OverlayLimits.maxLiveCards {
            throw OverlayError.resourceExhausted(
                "live overlay card cap reached (\(OverlayLimits.maxLiveCards))"
            )
        }
        guard payload.actions.count <= OverlayLimits.maxButtonsPerCard else {
            throw OverlayError.resourceExhausted(
                "card actions count \(payload.actions.count) exceeds max \(OverlayLimits.maxButtonsPerCard)"
            )
        }

        let panel = try windowManager.ensurePanel(for: payload.displayID, show: true)
        cleanupPreviousKindIfChanged(id: payload.id, newKind: .card)

        try cardStore.upsertCard(
            id: payload.id,
            display: display,
            anchor: payload.anchor,
            title: payload.title,
            markdown: payload.markdown,
            pinnable: payload.pinnable,
            actions: payload.actions,
            canvas: panel.canvasView,
            windowManager: windowManager
        )
        recordLiveItem(id: payload.id, kind: .card)
        reconcileInteractiveCounts()
        syncEscapeMonitorAndVisibility()

        if let actionID, let completion {
            registerPendingAction(actionID: actionID, overlayID: payload.id, owner: owner, completion: completion)
            completePendingAction(actionID: actionID, outcome: .succeeded)
        } else {
            completion?(.succeeded)
        }
    }

    /// Executes `overlay.pause` without wiping live marks.
    public func pause(_ target: OverlayTargetPayload, owner: String) throws {
        try enforceOwnership(owner: owner)
        speechPacer.pause(id: target.id)
        pointerStage.pause(id: target.id)
        pauseSketches(id: target.id)
    }

    /// Executes `overlay.resume`.
    public func resume(_ target: OverlayTargetPayload, owner: String) throws {
        try enforceOwnership(owner: owner)
        pointerStage.resume(id: target.id)
        resumeSketches(id: target.id)
        speechPacer.resume(id: target.id)
    }

    /// Executes `overlay.clear` (single item if `id` is supplied, or all live overlays when omitted).
    public func clear(_ target: OverlayTargetPayload, owner: String) throws {
        try enforceOwnership(owner: owner)
        if let id = target.id {
            removeSingleItem(id: id, emitDismissedReason: nil)
        } else {
            clearEverything(emitDismissed: false, reason: .kill)
        }
    }

    // MARK: - Wire Dispatch (`overlay.*`)

    /// Validates and dispatches a raw wire operation (`overlay.state`, `overlay.point`,
    /// `overlay.highlight`, `overlay.card`, `overlay.pause`, `overlay.resume`, `overlay.clear`).
    @discardableResult
    public func handleWireOperation(
        _ operation: String,
        payload: OverlayWireValue,
        owner: String,
        actionID: String? = nil,
        completion: (@MainActor (OverlayActionOutcome) -> Void)? = nil
    ) throws -> OverlayStateSnapshot? {
        switch operation {
        case "overlay.state":
            try OverlayValidation.decodeEmpty(payload)
            return try state(owner: owner)
        case "overlay.point":
            let decoded = try OverlayValidation.decodePoint(payload)
            try point(decoded, owner: owner, actionID: actionID, completion: completion)
            return nil
        case "overlay.highlight":
            let decoded = try OverlayValidation.decodeHighlight(payload)
            try highlight(decoded, owner: owner, actionID: actionID, completion: completion)
            return nil
        case "overlay.card":
            let decoded = try OverlayValidation.decodeCard(payload)
            try card(decoded, owner: owner, actionID: actionID, completion: completion)
            return nil
        case "overlay.edit":
            _ = try editSketch(payload, owner: owner)
            return nil
        case "overlay.pause":
            let decoded = try OverlayValidation.decodeTarget(payload)
            try pause(decoded, owner: owner)
            return nil
        case "overlay.resume":
            let decoded = try OverlayValidation.decodeTarget(payload)
            try resume(decoded, owner: owner)
            return nil
        case "overlay.clear":
            let decoded = try OverlayValidation.decodeTarget(payload)
            try clear(decoded, owner: owner)
            return nil
        case "overlay.sketch", "overlay.figure":
            throw OverlayError.unsupported("\(operation) builds off the main actor; route it through performOverlayOperation(_:payload:owner:)")
        default:
            throw OverlayError.unsupported("unsupported overlay operation '\(operation)'")
        }
    }

    /// Every wire operation `performOverlayOperation` accepts (the single entry a runtime router calls).
    public static let routedOperations: Set<String> = [
        "overlay.state", "overlay.point", "overlay.highlight", "overlay.card", "overlay.sketch",
        "overlay.figure", "overlay.edit", "overlay.pause", "overlay.resume", "overlay.clear"
    ]

    // MARK: - Speech Pacing Ingress

    public func receiveSpeechPosition(_ event: OverlaySpeechPositionEvent) {
        speechPacer.receiveSpeechPosition(event)
    }

    public func receiveSpeechBargeIn(_ event: OverlaySpeechBargeInEvent) {
        speechPacer.receiveSpeechBargeIn(event)
    }

    // MARK: - Pending Action Registration

    public func registerPendingAction(
        actionID: String,
        overlayID: String?,
        owner: String,
        completion: @escaping @MainActor (OverlayActionOutcome) -> Void
    ) {
        if pendingActions[actionID] == nil {
            pendingOrder.append(actionID)
        }
        pendingActions[actionID] = PendingOverlayAction(
            actionID: actionID,
            overlayID: overlayID,
            owner: owner,
            completion: completion
        )
        syncEscapeMonitorAndVisibility()
    }

    public func completePendingAction(actionID: String, outcome: OverlayActionOutcome) {
        guard let pending = pendingActions.removeValue(forKey: actionID) else { return }
        pendingOrder.removeAll { $0 == actionID }
        pending.completion(outcome)
        syncEscapeMonitorAndVisibility()
    }

    // MARK: - Hardware Escape Kill Switch & Menu-Bar Dismiss Overlay

    /// Immediately clears all overlays on the host without waiting for a coglet step,
    /// cancels all pending overlay actions with `.cancelled`, and emits
    /// `overlay.dismissed {reason: "user_escape"}`.
    @discardableResult
    public func triggerEscapeKillSwitch() -> Bool {
        guard isVisible || !pendingActions.isEmpty || !buildTickets.isEmpty else { return false }
        clearEverything(emitDismissed: true, reason: .userEscape)
        return true
    }

    /// Invoked by the menu-bar **Dismiss Overlay** action; uses the exact same instant
    /// kill-switch path as hardware `Escape`.
    public func dismissFromMenu() {
        clearEverything(emitDismissed: true, reason: .userEscape)
    }

    /// Cleanly tears down monitors, scroll observers, and all overlay panels on app quit.
    public func shutdown() {
        escapeMonitor.stop()
        if isVisible || !pendingActions.isEmpty || !buildTickets.isEmpty {
            clearEverything(emitDismissed: true, reason: .kill)
        }
        scrollFollower.detachAll()
        windowManager.shutdown()
        activeOwner = nil
    }

    // MARK: - Internal Wiring & Helpers

    private func wireSubsystems() {
        cardStore.onAction = { [weak self] actionEvent in
            self?.onEvent?(.action(actionEvent))
        }
        cardStore.onUserClose = { [weak self] cardID in
            self?.removeSingleItem(id: cardID, emitDismissedReason: .userClose)
        }
        scrollFollower.onOffsetChanged = { [weak self] overlayID, offset in
            self?.pointerStage.applyScrollOffset(offset, to: overlayID)
        }
        scrollFollower.onVisibilityChanged = { [weak self] overlayID, visible in
            self?.pointerStage.setHighlightVisibility(visible, for: overlayID)
        }
        scrollFollower.onWindowClosed = { [weak self] overlayID in
            self?.removeSingleItem(id: overlayID, emitDismissedReason: .windowClosed)
        }
        speechPacer.onReleaseBeat = { [weak self] overlayID in
            guard let self else { return }
            self.pointerStage.revealItem(id: overlayID)
            // Sketches pace per part (`onReleasePart`); a whole-overlay beat only reveals the rest.
            if self.sketches[overlayID] != nil { self.revealSketchParts(id: overlayID, parts: nil) }
            if let stage = self.metalStages.stage(for: overlayID) {
                stage.isHidden = false
                (stage.superview as? OverlayFigureCardView)?.isHidden = false
            }
            self.completePendingActions(forOverlayID: overlayID, outcome: .succeeded)
        }
        speechPacer.onReleasePart = { [weak self] overlayID, partID in
            self?.revealSketchParts(id: overlayID, parts: [partID])
        }
        speechPacer.onPauseChanged = { [weak self] paused, targetID in
            guard let self else { return }
            if paused {
                self.pointerStage.pause(id: targetID)
                self.pauseSketches(id: targetID)
            } else {
                self.pointerStage.resume(id: targetID)
                self.resumeSketches(id: targetID)
            }
        }
    }

    /// Live items PLUS in-flight builds of other new ids must fit the cap, so two builds that start
    /// at 63 live items cannot both install (replacing an already-live id needs no new slot).
    func ensureCapacityForItem(id: String) throws {
        guard liveItemKinds[id] == nil else { return }
        let reserved = buildTickets.keys.filter { $0 != id && liveItemKinds[$0] == nil }.count
        if liveItemKinds.count + reserved >= OverlayLimits.maxLiveItems {
            throw OverlayError.resourceExhausted(
                "live overlay item cap reached (\(OverlayLimits.maxLiveItems), \(reserved) build(s) in flight)"
            )
        }
    }

    /// At most `OverlayMetalStageStore.maximumStages` stages may be live or being built.
    func ensureStageCapacity(id: String) throws {
        let live = metalStages.count - (metalStages.stage(for: id) != nil ? 1 : 0)
        let reserved = buildKinds.filter { $0.key != id && $0.value == .figure }.count
        if live + reserved >= OverlayMetalStageStore.maximumStages {
            throw OverlayError.resourceExhausted(
                "3D stage cap reached (\(OverlayMetalStageStore.maximumStages), \(reserved) build(s) in flight)"
            )
        }
    }

    func beginBuild(id: String, kind: OverlayItemKind) -> UUID {
        let ticket = UUID()
        buildTickets[id] = ticket
        buildKinds[id] = kind
        return ticket
    }

    func endBuild(id: String, ticket: UUID) {
        guard buildTickets[id] == ticket else { return }
        buildTickets[id] = nil
        buildKinds[id] = nil
    }

    /// Interactive regions on a display = live cards + live interactive 3D stages. Cards and stages
    /// each used to overwrite the other's count; every mutation now re-derives the total.
    func reconcileInteractiveCounts() {
        for displayID in windowManager.activeDisplayIDs {
            let stages = interactiveStageDisplays.values.filter { $0 == displayID }.count
            windowManager.setInteractiveCardCount(cardStore.liveCardCount(on: displayID) + stages, for: displayID)
        }
    }

    func recordLiveItem(id: String, kind: OverlayItemKind) {
        if liveItemKinds[id] == nil {
            liveItemOrder.append(id)
        }
        liveItemKinds[id] = kind
    }

    func cleanupPreviousKindIfChanged(id: String, newKind: OverlayItemKind) {
        // Synchronous replacements win over suspended helper builds, including when
        // this ID has no previously installed item. Procedural installs own their ticket.
        if newKind != .sketch && newKind != .figure {
            buildTickets[id] = nil
            buildKinds[id] = nil
        }
        guard let previous = liveItemKinds[id], previous != newKind else { return }
        switch previous {
        case .point, .highlight:
            pointerStage.remove(id: id)
            scrollFollower.detach(overlayID: id)
        case .card:
            cardStore.removeCard(id: id)
        case .sketch:
            teardownSketch(id)
            proceduralItems[id] = nil
        case .figure:
            teardownStage(id)
            proceduralItems[id] = nil
        }
        speechPacer.clear(id: id)
        soundCueSketches.remove(id)
        reconcileInteractiveCounts()
    }

    func removeSingleItem(id: String, emitDismissedReason: OverlayDismissReason?) {
        let existed = liveItemKinds.removeValue(forKey: id) != nil
        liveItemOrder.removeAll { $0 == id }
        clearProceduralItem(id)
        pointerStage.remove(id: id)
        cardStore.removeCard(id: id)
        scrollFollower.detach(overlayID: id)
        speechPacer.clear(id: id)
        completePendingActions(forOverlayID: id, outcome: .cancelled)

        if !isVisible {
            windowManager.hideAllPanels()
        }
        reconcileInteractiveCounts()
        syncEscapeMonitorAndVisibility()

        if existed, let reason = emitDismissedReason {
            onEvent?(.dismissed(OverlayDismissedEvent(id: id, reason: reason)))
        }
    }

    private func clearEverything(emitDismissed: Bool, reason: OverlayDismissReason) {
        liveItemKinds.removeAll()
        liveItemOrder.removeAll()
        workerSupervisor?.cancel()
        buildTickets.removeAll()
        buildKinds.removeAll()
        // Drain actual resource owners too: Escape is fail-safe even during a partially
        // installed item before its state summary has been committed.
        let proceduralIDs = Set(proceduralItems.keys).union(sketches.keys).union(metalStages.ids)
        for id in proceduralIDs { clearProceduralItem(id) }
        soundCueSketches.removeAll()
        interactiveStageDisplays.removeAll()
        pointerStage.clearAll()
        cardStore.clearAll()
        scrollFollower.detachAll()
        speechPacer.clear(id: nil)
        windowManager.hideAllPanels()
        reconcileInteractiveCounts()

        // Cancel every pending overlay action deterministically in registration order.
        let order = pendingOrder
        let snapshot = pendingActions
        pendingOrder.removeAll()
        pendingActions.removeAll()
        for actionID in order {
            snapshot[actionID]?.completion(.cancelled)
        }

        syncEscapeMonitorAndVisibility()

        if emitDismissed {
            onEvent?(.dismissed(OverlayDismissedEvent(id: nil, reason: reason)))
        }
    }

    private func completePendingActions(forOverlayID overlayID: String, outcome: OverlayActionOutcome) {
        let matchingIDs = pendingOrder.filter { pendingActions[$0]?.overlayID == overlayID }
        for actionID in matchingIDs {
            completePendingAction(actionID: actionID, outcome: outcome)
        }
    }

    func syncEscapeMonitorAndVisibility() {
        let active = isVisible || !pendingActions.isEmpty || !buildTickets.isEmpty
        if active {
            escapeMonitor.start { [weak self] in
                self?.triggerEscapeKillSwitch() ?? false
            }
        } else {
            escapeMonitor.stop()
        }
        onVisibilityChanged?(isVisible)
    }
}