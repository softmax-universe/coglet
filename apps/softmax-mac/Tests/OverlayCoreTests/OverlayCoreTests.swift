import AppKit
import CoreGraphics
import Foundation
import XCTest
@testable import SoftmaxOverlay

// MARK: - Deterministic Test Doubles

@MainActor
private final class FakeDisplayProvider: OverlayDisplayProvider {
    var displays: [OverlayDisplayDescriptor]

    init(displays: [OverlayDisplayDescriptor]) {
        self.displays = displays
    }

    func activeDisplays() -> [OverlayDisplayDescriptor] {
        displays
    }
}

@MainActor
private final class FakeOverlayPanel: OverlaySurfaceWindow {
    let displayID: UInt64
    let overlayWindowNumber: Int
    private(set) var overlayFrame: CGRect
    let overlayLevel: NSWindow.Level = .screenSaver
    let overlayCollectionBehavior: NSWindow.CollectionBehavior = [
        .canJoinAllSpaces, .fullScreenAuxiliary, .stationary, .ignoresCycle
    ]
    let isOverlayOpaque: Bool = false
    var overlayIgnoresMouseEvents: Bool = true
    private(set) var isOverlayVisible: Bool = false
    private(set) var closeCount: Int = 0
    let canvasView: OverlayCanvasView

    init(display: OverlayDisplayDescriptor, windowNumber: Int) {
        self.displayID = display.displayID
        self.overlayWindowNumber = windowNumber
        self.overlayFrame = display.frame
        self.canvasView = OverlayCanvasView(frame: CGRect(origin: .zero, size: display.frame.size))
    }

    func updateFrame(_ frame: CGRect) {
        overlayFrame = frame
        canvasView.frame = CGRect(origin: .zero, size: frame.size)
    }

    func showOverlay() {
        isOverlayVisible = true
    }

    func hideOverlay() {
        isOverlayVisible = false
    }

    func closeOverlay() {
        isOverlayVisible = false
        closeCount += 1
    }
}

@MainActor
private final class RecordingExclusionHook: OverlayWindowExclusionHook {
    struct Event: Equatable {
        let windowNumber: Int
        let registered: Bool
    }

    private(set) var events: [Event] = []
    private(set) var activeWindowNumbers: Set<Int> = []

    func registerOverlayWindowNumber(_ windowNumber: Int) {
        events.append(Event(windowNumber: windowNumber, registered: true))
        activeWindowNumbers.insert(windowNumber)
    }

    func unregisterOverlayWindowNumber(_ windowNumber: Int) {
        events.append(Event(windowNumber: windowNumber, registered: false))
        activeWindowNumbers.remove(windowNumber)
    }
}

@MainActor
private final class FakeEscapeKeyMonitor: OverlayEscapeKeyMonitor {
    private(set) var isRunning = false
    private var handler: (@MainActor () -> Bool)?

    func start(onEscape: @escaping @MainActor () -> Bool) {
        isRunning = true
        handler = onEscape
    }

    func stop() {
        isRunning = false
        handler = nil
    }

    @discardableResult
    func simulateHardwareEscape() -> Bool {
        guard isRunning, let handler else { return false }
        return handler()
    }
}

@MainActor
private final class FakeWindowObservationSource: OverlayWindowObservationSource {
    private final class Token {}

    var trusted: Bool
    var snapshots: [String: OverlayWindowSnapshot] = [:]
    private var callbacks: [ObjectIdentifier: (anchorWindow: String, callback: @MainActor (OverlayWindowSnapshot?) -> Void)] = [:]
    private(set) var activeObservationCount = 0

    init(trusted: Bool = true) {
        self.trusted = trusted
    }

    func isAccessibilityTrusted() -> Bool {
        trusted
    }

    func snapshot(for anchorWindow: String) -> OverlayWindowSnapshot? {
        snapshots[anchorWindow]
    }

    func startObserving(
        anchorWindow: String,
        onChange: @escaping @MainActor (OverlayWindowSnapshot?) -> Void
    ) -> AnyObject? {
        let token = Token()
        callbacks[ObjectIdentifier(token)] = (anchorWindow, onChange)
        activeObservationCount = callbacks.count
        return token
    }

    func stopObserving(token: AnyObject) {
        callbacks.removeValue(forKey: ObjectIdentifier(token))
        activeObservationCount = callbacks.count
    }

    func pushUpdate(anchorWindow: String, snapshot: OverlayWindowSnapshot?) {
        if let snapshot {
            snapshots[anchorWindow] = snapshot
        } else {
            snapshots.removeValue(forKey: anchorWindow)
        }
        let matching = callbacks.values.filter { $0.anchorWindow == anchorWindow }
        for entry in matching {
            entry.callback(snapshot)
        }
    }
}

// MARK: - Overlay Core Tests (Slice S3a)

@MainActor
final class OverlayCoreTests: XCTestCase {
    private let primaryDisplay = OverlayDisplayDescriptor(
        displayID: 101,
        frame: CGRect(x: 0, y: 0, width: 1600, height: 1000),
        scaleMilli: 2_000
    )
    private let secondaryDisplay = OverlayDisplayDescriptor(
        displayID: 202,
        frame: CGRect(x: 1600, y: 0, width: 1920, height: 1080),
        scaleMilli: 2_000
    )

    private struct Fixture {
        let displayProvider: FakeDisplayProvider
        let exclusionHook: RecordingExclusionHook
        let windowManager: OverlayWindowManager
        let escapeMonitor: FakeEscapeKeyMonitor
        let observationSource: FakeWindowObservationSource
        let adapter: OverlayAdapter
        var panelsByDisplay: [UInt64: FakeOverlayPanel] = [:]
    }

    private func makeFixture(
        displays: [OverlayDisplayDescriptor]? = nil,
        reduceMotion: @escaping @MainActor () -> Bool = { false },
        accessibilityTrusted: Bool = true
    ) -> Fixture {
        let activeDisplays = displays ?? [primaryDisplay, secondaryDisplay]
        let displayProvider = FakeDisplayProvider(displays: activeDisplays)
        let exclusionHook = RecordingExclusionHook()
        let box = PanelCaptureBox()
        let windowManager = OverlayWindowManager(
            displayProvider: displayProvider,
            observeScreenChanges: false,
            exclusionHook: exclusionHook,
            panelFactory: { descriptor in
                let number = 9000 + Int(descriptor.displayID)
                let panel = FakeOverlayPanel(display: descriptor, windowNumber: number)
                box.panels[descriptor.displayID] = panel
                return panel
            }
        )
        let pointerStage = OverlayPointerStage(reduceMotionProvider: reduceMotion)
        let escapeMonitor = FakeEscapeKeyMonitor()
        let observationSource = FakeWindowObservationSource(trusted: accessibilityTrusted)
        let scrollFollower = OverlayScrollFollower(source: observationSource)
        let adapter = OverlayAdapter(
            windowManager: windowManager,
            pointerStage: pointerStage,
            scrollFollower: scrollFollower,
            escapeMonitor: escapeMonitor
        )
        return Fixture(
            displayProvider: displayProvider,
            exclusionHook: exclusionHook,
            windowManager: windowManager,
            escapeMonitor: escapeMonitor,
            observationSource: observationSource,
            adapter: adapter,
            panelsByDisplay: box.panels
        )
    }

    @MainActor
    private final class PanelCaptureBox {
        var panels: [UInt64: FakeOverlayPanel] = [:]
    }

    @MainActor
    private final class FlagBox {
        var value: Bool
        init(_ value: Bool) { self.value = value }
    }

    // MARK: 1. Exclusive Resource Ownership (`display.overlay`)

    func testExclusiveOverlayResourceEnforcement() throws {
        let fixture = makeFixture()
        let adapter = fixture.adapter

        try adapter.acquireExclusiveResource(owner: "face-coglet")
        XCTAssertEqual(adapter.currentOwner, "face-coglet")

        // Re-acquiring by the same owner is idempotent.
        try adapter.acquireExclusiveResource(owner: "face-coglet")

        // Competing coglet must be rejected with `conflict`.
        XCTAssertThrowsError(try adapter.acquireExclusiveResource(owner: "other-coglet")) { error in
            guard let overlayError = error as? OverlayError else {
                return XCTFail("Expected OverlayError, got \(error)")
            }
            XCTAssertEqual(overlayError.wireCode, "conflict")
        }

        // Mutating operations and reads from another coglet fail with `conflict`.
        let point = try OverlayPointPayload(
            id: "pt-1",
            displayID: primaryDisplay.displayID,
            xMilli: 2500,
            yMilli: 5000,
            durationMS: 1000
        )
        XCTAssertThrowsError(try adapter.point(point, owner: "other-coglet")) { error in
            XCTAssertEqual((error as? OverlayError)?.wireCode, "conflict")
        }
        XCTAssertThrowsError(try adapter.state(owner: "other-coglet")) { error in
            XCTAssertEqual((error as? OverlayError)?.wireCode, "conflict")
        }

        // Active owner succeeds.
        try adapter.point(point, owner: "face-coglet")
        XCTAssertEqual(adapter.liveItemCount, 1)

        // Non-owner cannot release the lease or clear active overlays.
        XCTAssertThrowsError(try adapter.releaseExclusiveResource(owner: "other-coglet")) { error in
            XCTAssertEqual((error as? OverlayError)?.wireCode, "permission_denied")
        }
        XCTAssertEqual(adapter.liveItemCount, 1)
        XCTAssertEqual(adapter.currentOwner, "face-coglet")

        // Owner release clears overlays and allows the next coglet to acquire.
        try adapter.releaseExclusiveResource(owner: "face-coglet")
        XCTAssertNil(adapter.currentOwner)
        XCTAssertEqual(adapter.liveItemCount, 0)

        try adapter.acquireExclusiveResource(owner: "other-coglet")
        XCTAssertEqual(adapter.currentOwner, "other-coglet")
    }

    func testCanonicalCogletOwnerPreservesExactLeaseAndItemLimits() throws {
        let adapter = makeFixture().adapter
        let owner = "coglet:" + String(repeating: "a", count: 64)
        let other = "coglet:" + String(repeating: "b", count: 64)
        try adapter.acquireExclusiveResource(owner: owner)
        try adapter.acquireExclusiveResource(owner: owner)
        XCTAssertEqual(adapter.currentOwner, owner)
        let point = try OverlayPointPayload(id: "acceptance-pointer", displayID: primaryDisplay.displayID,
            xMilli: 2500, yMilli: 5000, durationMS: 1000)
        try adapter.point(point, owner: owner)
        XCTAssertEqual(adapter.liveItemCount, 1)
        XCTAssertThrowsError(try adapter.acquireExclusiveResource(owner: other)) {
            XCTAssertEqual(($0 as? OverlayError)?.wireCode, "conflict")
        }
        XCTAssertThrowsError(try adapter.point(point, owner: other)) {
            XCTAssertEqual(($0 as? OverlayError)?.wireCode, "conflict")
        }
        XCTAssertThrowsError(try adapter.releaseExclusiveResource(owner: other)) {
            XCTAssertEqual(($0 as? OverlayError)?.wireCode, "permission_denied")
        }
        XCTAssertEqual(adapter.currentOwner, owner)
        XCTAssertEqual(adapter.liveItemCount, 1)
        // A principal is not an overlay item ID: the wire's 64-character bound stays.
        XCTAssertThrowsError(try OverlayPointPayload(id: owner, displayID: primaryDisplay.displayID,
            xMilli: 2500, yMilli: 5000, durationMS: 1000))
        try adapter.releaseExclusiveResource(owner: owner)
        XCTAssertNil(adapter.currentOwner)
        XCTAssertEqual(adapter.liveItemCount, 0)
        // Implicit acquisition through mutating operations must use the same rule.
        try adapter.point(point, owner: other)
        XCTAssertEqual(adapter.currentOwner, other)
    }

    func testLongNonPrincipalOverlayOwnersRemainInvalid() throws {
        for owner in ["", String(repeating: "a", count: 65),
                      "coglet:" + String(repeating: "a", count: 63),
                      "coglet:" + String(repeating: "a", count: 65),
                      "coglet:" + String(repeating: "A", count: 64),
                      "coglet:" + String(repeating: "g", count: 64)] {
            let adapter = makeFixture().adapter
            XCTAssertThrowsError(try adapter.acquireExclusiveResource(owner: owner), owner) {
                XCTAssertEqual(($0 as? OverlayError)?.wireCode, "invalid_argument")
            }
            XCTAssertNil(adapter.currentOwner)
        }
    }

    // MARK: 2. Float-Free Milli-Coordinate (`0..10000`) & Wire Validation

    func testFloatFreeMilliCoordinateValidationRejectsOutOfRangeAndFloats() throws {
        // Boundary acceptance: 0 and 10000 are valid milli-coordinates; 1 and 10000 are valid extents.
        let minPoint = try OverlayMilliPoint(xMilli: 0, yMilli: 0)
        let maxPoint = try OverlayMilliPoint(xMilli: 10_000, yMilli: 10_000)
        XCTAssertEqual(minPoint.xMilli, 0)
        XCTAssertEqual(maxPoint.yMilli, 10_000)

        let maxRect = try OverlayMilliRect(x: 0, y: 0, w: 10_000, h: 10_000)
        XCTAssertEqual(maxRect.w, 10_000)

        // Out-of-range rejections.
        for bad in [-1, -100, 10_001, 50_000] {
            XCTAssertThrowsError(try OverlayMilliPoint(xMilli: bad, yMilli: 5000)) { error in
                XCTAssertEqual((error as? OverlayError)?.wireCode, "invalid_argument")
            }
            XCTAssertThrowsError(try OverlayMilliPoint(xMilli: 5000, yMilli: bad)) { error in
                XCTAssertEqual((error as? OverlayError)?.wireCode, "invalid_argument")
            }
        }
        for badExtent in [-1, 0, 10_001] {
            XCTAssertThrowsError(try OverlayMilliRect(x: 100, y: 100, w: badExtent, h: 100)) { error in
                XCTAssertEqual((error as? OverlayError)?.wireCode, "invalid_argument")
            }
            XCTAssertThrowsError(try OverlayMilliRect(x: 100, y: 100, w: 100, h: badExtent)) { error in
                XCTAssertEqual((error as? OverlayError)?.wireCode, "invalid_argument")
            }
        }

        // Strict JSON wire rejection of floats (both fractional and `.0` / scientific notation).
        let floatPayloads = [
            #"{"id":"p1","display_id":101,"x_milli":5000.5,"y_milli":1000,"duration_ms":1000}"#,
            #"{"id":"p1","display_id":101,"x_milli":5000.0,"y_milli":1000,"duration_ms":1000}"#,
            #"{"id":"p1","display_id":101,"x_milli":0.5,"y_milli":1000,"duration_ms":1000}"#,
            #"{"id":"p1","display_id":101,"x_milli":1e2,"y_milli":1000,"duration_ms":1000}"#,
            #"{"id":"p1","display_id":101,"x_milli":10001,"y_milli":1000,"duration_ms":1000}"#,
            #"{"id":"p1","display_id":101,"x_milli":-1,"y_milli":1000,"duration_ms":1000}"#
        ]
        for json in floatPayloads {
            let wire = try OverlayWireValue.parseJSON(json)
            XCTAssertThrowsError(try OverlayValidation.decodePoint(wire), "Expected failure for \(json)") { error in
                XCTAssertEqual((error as? OverlayError)?.wireCode, "invalid_argument")
            }
        }

        // Reject free-form colors (outside closed ToneToken palette) and unknown fields.
        let badToneJSON = ##"{"id":"h1","display_id":101,"rect_milli":{"x":10,"y":10,"w":50,"h":50},"style":"box","tone":"#ff0000"}"##
        XCTAssertThrowsError(try OverlayValidation.decodeHighlight(try OverlayWireValue.parseJSON(badToneJSON))) { error in
            XCTAssertEqual((error as? OverlayError)?.wireCode, "invalid_argument")
        }

        let unknownFieldJSON = #"{"id":"p1","display_id":101,"x_milli":10,"y_milli":20,"duration_ms":500,"extra":true}"#
        XCTAssertThrowsError(try OverlayValidation.decodePoint(try OverlayWireValue.parseJSON(unknownFieldJSON))) { error in
            XCTAssertEqual((error as? OverlayError)?.wireCode, "invalid_argument")
        }
    }

    func testGoldenFixtureCorpusMatchesWireValidation() throws {
        // Walk upward from this test source file to locate `spec/fixtures/overlay/cases.json`.
        var dir = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
        var fixturesURL: URL?
        for _ in 0..<8 {
            let candidate = dir.appendingPathComponent("spec/fixtures/overlay/cases.json")
            if FileManager.default.fileExists(atPath: candidate.path) {
                fixturesURL = candidate
                break
            }
            dir = dir.deletingLastPathComponent()
        }
        guard let url = fixturesURL else {
            return XCTFail("Could not locate spec/fixtures/overlay/cases.json")
        }

        let root = try OverlayWireValue.parseJSON(try Data(contentsOf: url))
        guard case .array(let cases) = root else {
            return XCTFail("Expected fixture array")
        }

        var checked = 0
        for item in cases {
            guard case .map(let entry) = item,
                  case .string(let name)? = entry["name"],
                  case .string(let typeName)? = entry["type"],
                  case .bool(let expectedValid)? = entry["valid"],
                  let value = entry["value"] else {
                continue
            }

            let validator: ((OverlayWireValue) throws -> Void)?
            switch typeName {
            case "overlay-empty":
                validator = { _ = try OverlayValidation.decodeEmpty($0) }
            case "overlay-rect-milli":
                validator = { _ = try OverlayValidation.decodeRectMilli($0) }
            case "overlay-point":
                validator = { _ = try OverlayValidation.decodePoint($0) }
            case "overlay-highlight":
                validator = { _ = try OverlayValidation.decodeHighlight($0) }
            case "overlay-card":
                validator = { _ = try OverlayValidation.decodeCard($0) }
            case "overlay-target":
                validator = { _ = try OverlayValidation.decodeTarget($0) }
            default:
                validator = nil
            }
            guard let validator else { continue }
            checked += 1
            if expectedValid {
                XCTAssertNoThrow(try validator(value), "Fixture \(name) should be valid")
            } else {
                XCTAssertThrowsError(try validator(value), "Fixture \(name) should be rejected")
            }
        }
        XCTAssertGreaterThanOrEqual(checked, 50, "Expected to verify the S3a golden fixture subset")
    }

    // MARK: 3. Max-Item (64) / Max-Card (8) / Max-Button (4) Caps

    func testMaxItemCardAndButtonCapsReturnResourceExhausted() throws {
        let fixture = makeFixture()
        let adapter = fixture.adapter
        var emittedEvents: [OverlayEvent] = []
        adapter.onEvent = { emittedEvents.append($0) }

        // 5 buttons on one card -> resource_exhausted (both typed and wire).
        let fiveButtons = try (1...5).map { idx in
            try OverlayCardActionButton(actionID: "act-\(idx)", label: "Action \(idx)")
        }
        XCTAssertThrowsError(try OverlayCardPayload(
            id: "card-too-many-buttons",
            displayID: primaryDisplay.displayID,
            xMilli: 1000,
            yMilli: 1000,
            title: "Too Many Buttons",
            markdown: "Body",
            pinnable: true,
            actions: fiveButtons
        )) { error in
            XCTAssertEqual((error as? OverlayError)?.wireCode, "resource_exhausted")
        }

        let fiveButtonsJSON = """
        {
          "id": "card-wire-overflow",
          "display_id": 101,
          "x_milli": 1000,
          "y_milli": 1000,
          "title": "Overflow",
          "markdown": "Hello",
          "pinnable": true,
          "actions": [
            {"action_id": "a1", "label": "1"},
            {"action_id": "a2", "label": "2"},
            {"action_id": "a3", "label": "3"},
            {"action_id": "a4", "label": "4"},
            {"action_id": "a5", "label": "5"}
          ]
        }
        """
        XCTAssertThrowsError(try adapter.handleWireOperation(
            "overlay.card",
            payload: try OverlayWireValue.parseJSON(fiveButtonsJSON),
            owner: "face"
        )) { error in
            XCTAssertEqual((error as? OverlayError)?.wireCode, "resource_exhausted")
        }

        // 4 buttons on up to 8 live cards succeed.
        let fourButtons = Array(fiveButtons.prefix(4))
        for i in 1...8 {
            let card = try OverlayCardPayload(
                id: "card-\(i)",
                displayID: primaryDisplay.displayID,
                xMilli: i * 800,
                yMilli: 1500,
                title: "Card \(i)",
                markdown: "**Note \(i)**",
                pinnable: true,
                actions: fourButtons
            )
            try adapter.card(card, owner: "face")
        }
        XCTAssertEqual(adapter.cardStore.count, 8)

        // Updating an existing card stays within the cap.
        let updatedCard1 = try OverlayCardPayload(
            id: "card-1",
            displayID: primaryDisplay.displayID,
            xMilli: 500,
            yMilli: 500,
            title: "Card 1 Updated",
            markdown: "Updated body",
            pinnable: true,
            actions: fourButtons
        )
        try adapter.card(updatedCard1, owner: "face")
        XCTAssertEqual(adapter.cardStore.count, 8)

        // 9th distinct card fails with `resource_exhausted`.
        let ninthCard = try OverlayCardPayload(
            id: "card-9",
            displayID: primaryDisplay.displayID,
            xMilli: 2000,
            yMilli: 2000,
            title: "Card 9",
            markdown: "Overflow",
            pinnable: false,
            actions: []
        )
        XCTAssertThrowsError(try adapter.card(ninthCard, owner: "face")) { error in
            XCTAssertEqual((error as? OverlayError)?.wireCode, "resource_exhausted")
        }

        // Button click emits `overlay.action {id, action_id}`.
        try adapter.cardStore.triggerAction(cardID: "card-1", actionID: "act-2")
        XCTAssertEqual(emittedEvents, [.action(OverlayActionEvent(id: "card-1", actionID: "act-2"))])

        // Fill remaining 56 slots (8 cards + 56 highlights = 64 total live items).
        for i in 1...56 {
            let highlight = try OverlayHighlightPayload(
                id: "hl-\(i)",
                displayID: primaryDisplay.displayID,
                rect: try OverlayMilliRect(x: 100, y: 100, w: 400, h: 200),
                style: .box,
                tone: .mint
            )
            try adapter.highlight(highlight, owner: "face")
        }
        XCTAssertEqual(adapter.liveItemCount, 64)

        // 65th live item fails with `resource_exhausted`.
        let sixtyFifth = try OverlayPointPayload(
            id: "pt-overflow",
            displayID: primaryDisplay.displayID,
            xMilli: 5000,
            yMilli: 5000,
            durationMS: 1000
        )
        XCTAssertThrowsError(try adapter.point(sixtyFifth, owner: "face")) { error in
            XCTAssertEqual((error as? OverlayError)?.wireCode, "resource_exhausted")
        }
    }

    // MARK: 4. Escape Kill Switch & Menu-Bar Dismiss Overlay

    func testEscapeInstantClearCancelsPendingActionsAndEmitsUserEscape() throws {
        let fixture = makeFixture()
        let adapter = fixture.adapter
        var emittedEvents: [OverlayEvent] = []
        var visibilityTransitions: [Bool] = []
        adapter.onEvent = { emittedEvents.append($0) }
        adapter.onVisibilityChanged = { visibilityTransitions.append($0) }

        var pendingOutcomes: [String: OverlayActionOutcome] = [:]

        // Stage a speech-paced pointer (stays pending) + highlight + card.
        let pacedPoint = try OverlayPointPayload(
            id: "pt-paced",
            displayID: primaryDisplay.displayID,
            xMilli: 4000,
            yMilli: 4000,
            label: "Look here",
            durationMS: 3000,
            paceStream: "0123456789abcdef0123456789abcdef",
            sayIndex: 2
        )
        try adapter.point(pacedPoint, owner: "face", actionID: "act-point") { outcome in
            pendingOutcomes["act-point"] = outcome
        }

        let pacedHighlight = try OverlayHighlightPayload(
            id: "hl-paced",
            displayID: primaryDisplay.displayID,
            rect: try OverlayMilliRect(x: 1000, y: 1000, w: 2000, h: 1000),
            style: .circle,
            tone: .coral,
            paceStream: "0123456789abcdef0123456789abcdef",
            sayIndex: 3
        )
        try adapter.highlight(pacedHighlight, owner: "face", actionID: "act-highlight") { outcome in
            pendingOutcomes["act-highlight"] = outcome
        }

        let card = try OverlayCardPayload(
            id: "card-live",
            displayID: primaryDisplay.displayID,
            xMilli: 6000,
            yMilli: 2000,
            title: "Hint",
            markdown: "Check line 42",
            pinnable: true
        )
        try adapter.card(card, owner: "face")

        XCTAssertTrue(adapter.isVisible)
        XCTAssertEqual(adapter.liveItemCount, 3)
        XCTAssertEqual(adapter.pendingActionCount, 2)
        XCTAssertTrue(fixture.escapeMonitor.isRunning)

        // Hardware Escape fires immediately without waiting for any coglet step.
        let handled = fixture.escapeMonitor.simulateHardwareEscape()
        XCTAssertTrue(handled)
        XCTAssertFalse(adapter.isVisible)
        XCTAssertEqual(adapter.liveItemCount, 0)
        XCTAssertEqual(adapter.pendingActionCount, 0)
        XCTAssertFalse(fixture.windowManager.hasVisiblePanels)
        XCTAssertFalse(fixture.escapeMonitor.isRunning)
        XCTAssertEqual(pendingOutcomes["act-point"], .cancelled)
        XCTAssertEqual(pendingOutcomes["act-highlight"], .cancelled)
        XCTAssertEqual(emittedEvents, [.dismissed(OverlayDismissedEvent(id: nil, reason: .userEscape))])
        XCTAssertEqual(visibilityTransitions.last, false)

        let postState = try adapter.state(owner: "face")
        XCTAssertFalse(postState.visible)
        XCTAssertTrue(postState.items.isEmpty)

        // Menu-bar Dismiss Overlay follows the exact same kill-switch path.
        emittedEvents.removeAll()
        var menuCancelled: OverlayActionOutcome?
        try adapter.point(pacedPoint, owner: "face", actionID: "act-menu") { menuCancelled = $0 }
        XCTAssertTrue(adapter.isVisible)

        adapter.dismissFromMenu()
        XCTAssertFalse(adapter.isVisible)
        XCTAssertEqual(menuCancelled, .cancelled)
        XCTAssertEqual(emittedEvents, [.dismissed(OverlayDismissedEvent(id: nil, reason: .userEscape))])
    }

    // MARK: 5. Speech Pacing & Barge-In Pause Without Wiping Marks

    func testSpeechBargeInPausesWithoutWipingMarksAndResumeContinues() throws {
        let fixture = makeFixture()
        let adapter = fixture.adapter
        let streamID = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"

        // Immediate visible highlight (already drawn).
        let liveHighlight = try OverlayHighlightPayload(
            id: "hl-live",
            displayID: primaryDisplay.displayID,
            rect: try OverlayMilliRect(x: 500, y: 500, w: 1500, h: 800),
            style: .underline,
            tone: .amber
        )
        try adapter.highlight(liveHighlight, owner: "face")

        // Speech-paced highlight on beat 1 and pointer on beat 2.
        var beat1Outcome: OverlayActionOutcome?
        var beat2Outcome: OverlayActionOutcome?
        let beat1 = try OverlayHighlightPayload(
            id: "hl-beat-1",
            displayID: primaryDisplay.displayID,
            rect: try OverlayMilliRect(x: 2000, y: 2000, w: 1200, h: 900),
            style: .box,
            tone: .sky,
            paceStream: streamID,
            sayIndex: 1
        )
        try adapter.highlight(beat1, owner: "face", actionID: "act-beat-1") { beat1Outcome = $0 }

        let beat2 = try OverlayPointPayload(
            id: "pt-beat-2",
            displayID: primaryDisplay.displayID,
            xMilli: 7000,
            yMilli: 6000,
            durationMS: 2000,
            paceStream: streamID,
            sayIndex: 2
        )
        try adapter.point(beat2, owner: "face", actionID: "act-beat-2") { beat2Outcome = $0 }

        // Before speech reaches chunk 1, beat 1 and beat 2 are staged (hidden).
        XCTAssertEqual(adapter.pointerStage.activeHighlights["hl-live"]?.isVisible, true)
        XCTAssertEqual(adapter.pointerStage.activeHighlights["hl-beat-1"]?.isVisible, false)
        XCTAssertEqual(adapter.pointerStage.activePointers["pt-beat-2"]?.isVisible, false)
        XCTAssertNil(beat1Outcome)
        XCTAssertNil(beat2Outcome)

        // Speech reaches chunk 1 -> beat 1 reveals; beat 2 remains staged.
        adapter.receiveSpeechPosition(OverlaySpeechPositionEvent(
            stream: streamID,
            chunk: 1,
            item: "item-1",
            playedMS: 420,
            positionMS: 420,
            state: .playing
        ))
        XCTAssertEqual(adapter.pointerStage.activeHighlights["hl-beat-1"]?.isVisible, true)
        XCTAssertEqual(beat1Outcome, .succeeded)
        XCTAssertEqual(adapter.pointerStage.activePointers["pt-beat-2"]?.isVisible, false)
        XCTAssertNil(beat2Outcome)

        // User interrupts (`speech.barge_in`) -> pauses WITHOUT wiping already-drawn marks!
        adapter.receiveSpeechBargeIn(OverlaySpeechBargeInEvent(
            utterance: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
            stream: streamID,
            item: "item-1",
            playedMS: 510,
            positionMS: 510,
            reflex: .stopped
        ))
        XCTAssertTrue(adapter.isPaused)
        XCTAssertEqual(adapter.liveItemCount, 3, "Barge-in must NOT wipe live marks")
        XCTAssertEqual(adapter.pointerStage.activeHighlights["hl-live"]?.isPaused, true)
        XCTAssertEqual(adapter.pointerStage.activeHighlights["hl-beat-1"]?.isPaused, true)

        let pausedState = try adapter.state(owner: "face")
        XCTAssertTrue(pausedState.visible)
        XCTAssertTrue(pausedState.paused)
        XCTAssertEqual(pausedState.items.count, 3)

        // Position event arriving while paused must NOT release beat 2 yet.
        adapter.receiveSpeechPosition(OverlaySpeechPositionEvent(
            stream: streamID,
            chunk: 2,
            item: "item-2",
            playedMS: 900,
            positionMS: 900,
            state: .playing
        ))
        XCTAssertEqual(adapter.pointerStage.activePointers["pt-beat-2"]?.isVisible, false)
        XCTAssertNil(beat2Outcome)

        // `overlay.resume` unfreezes live marks and flushes eligible beat 2.
        try adapter.resume(try OverlayTargetPayload(id: nil), owner: "face")
        XCTAssertFalse(adapter.isPaused)
        XCTAssertEqual(adapter.pointerStage.activeHighlights["hl-live"]?.isPaused, false)
        XCTAssertEqual(adapter.pointerStage.activePointers["pt-beat-2"]?.isVisible, true)
        XCTAssertEqual(beat2Outcome, .succeeded)

        // Explicit `overlay.pause` / `overlay.clear` by ID leaves remaining items intact.
        try adapter.pause(try OverlayTargetPayload(id: "hl-live"), owner: "face")
        XCTAssertEqual(adapter.pointerStage.activeHighlights["hl-live"]?.isPaused, true)
        XCTAssertEqual(adapter.pointerStage.activeHighlights["hl-beat-1"]?.isPaused, false)

        try adapter.clear(try OverlayTargetPayload(id: "hl-live"), owner: "face")
        XCTAssertEqual(adapter.liveItemCount, 2)
        XCTAssertNil(adapter.pointerStage.activeHighlights["hl-live"])
    }

    // MARK: 6. Reduce Motion Static High-Contrast Fallback

    func testReduceMotionStaticFallbackCollapsesAnimationsToHighContrastPlacement() throws {
        let reduceMotion = FlagBox(false)
        let fixture = makeFixture(reduceMotion: { reduceMotion.value })
        let adapter = fixture.adapter

        // Standard motion: animated pointer & highlight.
        let standardPoint = try OverlayPointPayload(
            id: "pt-animated",
            displayID: primaryDisplay.displayID,
            xMilli: 5000,
            yMilli: 2500,
            label: "Animated",
            durationMS: 1200
        )
        try adapter.point(standardPoint, owner: "face")
        let animatedState = try XCTUnwrap(adapter.pointerStage.activePointers["pt-animated"])
        XCTAssertTrue(animatedState.animationPlan.animated)
        XCTAssertGreaterThan(animatedState.animationPlan.durationSeconds, 0)
        XCTAssertFalse(animatedState.animationPlan.highContrastOutline)
        XCTAssertGreaterThan(adapter.pointerStage.activeAnimationCount(for: "pt-animated"), 0)

        // Enable macOS Reduce Motion -> zero animations, instant final placement, high-contrast outline.
        reduceMotion.value = true
        let staticPoint = try OverlayPointPayload(
            id: "pt-static",
            displayID: primaryDisplay.displayID,
            xMilli: 7500,
            yMilli: 5000,
            label: "Static",
            durationMS: 1200
        )
        try adapter.point(staticPoint, owner: "face")
        let staticPointState = try XCTUnwrap(adapter.pointerStage.activePointers["pt-static"])
        XCTAssertFalse(staticPointState.animationPlan.animated)
        XCTAssertEqual(staticPointState.animationPlan.durationSeconds, 0.0)
        XCTAssertTrue(staticPointState.animationPlan.highContrastOutline)
        XCTAssertEqual(staticPointState.resolvedPosition, CGPoint(x: 1200, y: 500))
        XCTAssertEqual(adapter.pointerStage.activeAnimationCount(for: "pt-static"), 0)

        // Verify all 4 highlight styles (`circle`, `underline`, `box`, `arrow`) honor Reduce Motion.
        for (idx, style) in OverlayHighlightStyle.allCases.enumerated() {
            let id = "hl-rm-\(style.rawValue)"
            let hl = try OverlayHighlightPayload(
                id: id,
                displayID: primaryDisplay.displayID,
                rect: try OverlayMilliRect(x: idx * 1000, y: 1000, w: 1500, h: 1000),
                style: style,
                tone: OverlayToneToken.allCases[idx % OverlayToneToken.allCases.count],
                label: style.rawValue
            )
            try adapter.highlight(hl, owner: "face")
            let state = try XCTUnwrap(adapter.pointerStage.activeHighlights[id])
            XCTAssertFalse(state.animationPlan.animated)
            XCTAssertEqual(state.animationPlan.durationSeconds, 0.0)
            XCTAssertTrue(state.animationPlan.highContrastOutline)
            XCTAssertGreaterThanOrEqual(state.animationPlan.strokeWidth, 4.0)
            XCTAssertEqual(adapter.pointerStage.activeAnimationCount(for: id), 0)
        }
    }

    // MARK: 7. Window Exclusion Hook Registration / Unregistration & Panel Mechanics

    func testWindowExclusionHookRegistrationAndUnregistrationAcrossPanelLifecycle() throws {
        let fixture = makeFixture()
        let manager = fixture.windowManager
        let hook = fixture.exclusionHook

        var closureEvents: [(Int, Bool)] = []
        manager.onWindowNumberChanged = { windowNumber, registered in
            closureEvents.append((windowNumber, registered))
        }

        // Creating panels across two displays registers both window numbers once.
        let panel1 = try manager.ensurePanel(for: primaryDisplay.displayID, show: true)
        let panel2 = try manager.ensurePanel(for: secondaryDisplay.displayID, show: true)

        XCTAssertEqual(panel1.overlayLevel, .screenSaver)
        XCTAssertTrue(panel1.overlayCollectionBehavior.contains(.canJoinAllSpaces))
        XCTAssertFalse(panel1.isOverlayOpaque)
        XCTAssertTrue(panel1.overlayIgnoresMouseEvents, "Panels must be click-through by default")

        let win1 = panel1.overlayWindowNumber
        let win2 = panel2.overlayWindowNumber
        XCTAssertEqual(manager.registeredWindowNumbers, Set([win1, win2]))
        XCTAssertEqual(hook.activeWindowNumbers, Set([win1, win2]))
        XCTAssertEqual(closureEvents.count, 2)
        XCTAssertEqual(closureEvents[0].0, win1)
        XCTAssertEqual(closureEvents[0].1, true)
        XCTAssertEqual(closureEvents[1].0, win2)
        XCTAssertEqual(closureEvents[1].1, true)

        // Calling ensurePanel again must NOT double-register.
        _ = try manager.ensurePanel(for: primaryDisplay.displayID, show: true)
        XCTAssertEqual(closureEvents.count, 2)

        // Mounting an interactive card toggles click-through off; removing it restores click-through.
        manager.setInteractiveCardCount(1, for: primaryDisplay.displayID)
        XCTAssertFalse(panel1.overlayIgnoresMouseEvents)
        manager.setInteractiveCardCount(0, for: primaryDisplay.displayID)
        XCTAssertTrue(panel1.overlayIgnoresMouseEvents)

        // Disconnecting secondary display closes & unregisters only win2.
        fixture.displayProvider.displays = [primaryDisplay]
        manager.reconcileDisplays()
        XCTAssertEqual(manager.registeredWindowNumbers, Set([win1]))
        XCTAssertEqual(hook.activeWindowNumbers, Set([win1]))
        XCTAssertEqual(closureEvents.last?.0, win2)
        XCTAssertEqual(closureEvents.last?.1, false)

        // Closing all panels unregisters remaining win1 cleanly with zero leaks.
        manager.closeAllPanels()
        XCTAssertTrue(manager.registeredWindowNumbers.isEmpty)
        XCTAssertTrue(hook.activeWindowNumbers.isEmpty)
        XCTAssertEqual(closureEvents.filter { !$0.1 }.map(\.0), [win2, win1])

        // Verify real AppKit `OverlaySurfacePanel` configuration matches spec.
        let realPanel = OverlaySurfacePanel(display: primaryDisplay)
        defer { realPanel.closeOverlay() }
        XCTAssertEqual(realPanel.level, .screenSaver)
        XCTAssertTrue(realPanel.collectionBehavior.contains(.canJoinAllSpaces))
        XCTAssertFalse(realPanel.isOpaque)
        XCTAssertEqual(realPanel.backgroundColor, .clear)
        XCTAssertFalse(realPanel.canBecomeMain)
        XCTAssertTrue(realPanel.ignoresMouseEvents)
    }

    // MARK: 8. Scroll Follower Translation & Target Window Close Dismissal

    func testScrollFollowerTranslatesAnchoredHighlightAndDismissesOnWindowClose() throws {
        let fixture = makeFixture(accessibilityTrusted: true)
        let adapter = fixture.adapter
        var emittedEvents: [OverlayEvent] = []
        adapter.onEvent = { emittedEvents.append($0) }

        let anchorKey = "com.apple.Safari"
        fixture.observationSource.snapshots[anchorKey] = OverlayWindowSnapshot(
            anchorWindow: anchorKey,
            frame: CGRect(x: 100, y: 100, width: 1000, height: 700),
            scrollOffset: CGPoint(x: 0, y: 200),
            isOpen: true,
            isVisibleOnCurrentSpace: true
        )

        let highlight = try OverlayHighlightPayload(
            id: "hl-anchored",
            displayID: primaryDisplay.displayID,
            rect: try OverlayMilliRect(x: 2000, y: 3000, w: 1000, h: 500),
            style: .box,
            tone: .violet,
            anchorWindow: anchorKey
        )
        try adapter.highlight(highlight, owner: "face")

        let initialFrame = try XCTUnwrap(adapter.pointerStage.activeHighlights["hl-anchored"]?.effectiveFrame)
        XCTAssertEqual(fixture.observationSource.activeObservationCount, 1)

        // Scrolling down by +120px translates anchored highlight up by -120px; window shift +30px adds +30px.
        fixture.observationSource.pushUpdate(
            anchorWindow: anchorKey,
            snapshot: OverlayWindowSnapshot(
                anchorWindow: anchorKey,
                frame: CGRect(x: 130, y: 100, width: 1000, height: 700),
                scrollOffset: CGPoint(x: 0, y: 320),
                isOpen: true,
                isVisibleOnCurrentSpace: true
            )
        )
        let scrolledFrame = try XCTUnwrap(adapter.pointerStage.activeHighlights["hl-anchored"]?.effectiveFrame)
        XCTAssertEqual(scrolledFrame.origin.x, initialFrame.origin.x + 30, accuracy: 0.01)
        XCTAssertEqual(scrolledFrame.origin.y, initialFrame.origin.y - 120, accuracy: 0.01)

        // Moving target window off current Space hides mark without deleting it.
        fixture.observationSource.pushUpdate(
            anchorWindow: anchorKey,
            snapshot: OverlayWindowSnapshot(
                anchorWindow: anchorKey,
                frame: CGRect(x: 130, y: 100, width: 1000, height: 700),
                scrollOffset: CGPoint(x: 0, y: 320),
                isOpen: true,
                isVisibleOnCurrentSpace: false
            )
        )
        XCTAssertEqual(adapter.pointerStage.activeHighlights["hl-anchored"]?.isVisible, false)
        XCTAssertEqual(adapter.liveItemCount, 1)

        // Closing the target window removes the anchored highlight and emits `window_closed`.
        fixture.observationSource.pushUpdate(anchorWindow: anchorKey, snapshot: nil)
        XCTAssertEqual(adapter.liveItemCount, 0)
        XCTAssertEqual(fixture.observationSource.activeObservationCount, 0)
        XCTAssertEqual(
            emittedEvents,
            [.dismissed(OverlayDismissedEvent(id: "hl-anchored", reason: .windowClosed))]
        )
    }

    func testScrollFollowerDegradesGracefullyWithoutAccessibilityGrant() throws {
        let fixture = makeFixture(accessibilityTrusted: false)
        let adapter = fixture.adapter

        let highlight = try OverlayHighlightPayload(
            id: "hl-no-ax",
            displayID: primaryDisplay.displayID,
            rect: try OverlayMilliRect(x: 1000, y: 1000, w: 1000, h: 500),
            style: .arrow,
            tone: .grey,
            anchorWindow: "com.apple.Notes"
        )
        try adapter.highlight(highlight, owner: "face")

        XCTAssertEqual(adapter.liveItemCount, 1)
        XCTAssertEqual(adapter.scrollFollower.activeAnchorCount, 0)
        XCTAssertEqual(adapter.pointerStage.activeHighlights["hl-no-ax"]?.isVisible, true)
    }

    // MARK: 9. Card Drag, Pinning, User Close & Canvas Click-Through

    func testCardDragPinningUserCloseAndClickThroughHitTesting() throws {
        let fixture = makeFixture()
        let adapter = fixture.adapter
        var emittedEvents: [OverlayEvent] = []
        adapter.onEvent = { emittedEvents.append($0) }

        let card = try OverlayCardPayload(
            id: "card-interactive",
            displayID: primaryDisplay.displayID,
            xMilli: 2000,
            yMilli: 2000,
            title: "Artifact",
            markdown: "Drag me or click a button",
            pinnable: true,
            actions: [try OverlayCardActionButton(actionID: "apply", label: "Apply")]
        )
        try adapter.card(card, owner: "face")

        let panel = try XCTUnwrap(fixture.windowManager.panel(for: primaryDisplay.displayID))
        XCTAssertFalse(panel.overlayIgnoresMouseEvents, "Interactive card enables panel mouse routing")

        let initialCard = try XCTUnwrap(adapter.cardStore.card(for: "card-interactive"))
        XCTAssertTrue(initialCard.isPinned)

        // Click outside the card passes straight through (hitTest returns nil).
        XCTAssertNil(panel.canvasView.hitTest(NSPoint(x: 10, y: 10)))
        // Click inside the card frame hits the hosted card view.
        let cardCenter = NSPoint(x: initialCard.effectiveFrame.midX, y: initialCard.effectiveFrame.midY)
        XCTAssertNotNil(panel.canvasView.hitTest(cardCenter))

        // Dragging updates effectiveFrame; pinning toggles state.
        adapter.cardStore.moveCard(id: "card-interactive", delta: CGSize(width: 45, height: -20))
        adapter.cardStore.setPinned(id: "card-interactive", pinned: false)
        let movedCard = try XCTUnwrap(adapter.cardStore.card(for: "card-interactive"))
        XCTAssertEqual(movedCard.effectiveFrame.origin.x, initialCard.effectiveFrame.origin.x + 45, accuracy: 0.01)
        XCTAssertEqual(movedCard.effectiveFrame.origin.y, initialCard.effectiveFrame.origin.y - 20, accuracy: 0.01)
        XCTAssertFalse(movedCard.isPinned)

        // Closing the card emits `overlay.dismissed {id, reason: "user_close"}` and restores click-through.
        adapter.cardStore.onUserClose?("card-interactive")
        XCTAssertEqual(adapter.cardStore.count, 0)
        XCTAssertTrue(panel.overlayIgnoresMouseEvents)
        XCTAssertEqual(emittedEvents, [.dismissed(OverlayDismissedEvent(id: "card-interactive", reason: .userClose))])
    }

    // MARK: 10. End-to-End Wire Operation Dispatch

    func testWireOperationDispatchRoundTrip() throws {
        let fixture = makeFixture()
        let adapter = fixture.adapter

        let pointWire = try OverlayWireValue.parseJSON(
            #"{"id":"w-pt","display_id":101,"x_milli":5000,"y_milli":5000,"duration_ms":1000}"#
        )
        try adapter.handleWireOperation("overlay.point", payload: pointWire, owner: "face")

        let highlightWire = try OverlayWireValue.parseJSON(
            #"{"id":"w-hl","display_id":101,"rect_milli":{"x":1000,"y":1000,"w":2000,"h":1500},"style":"circle","tone":"mint"}"#
        )
        try adapter.handleWireOperation("overlay.highlight", payload: highlightWire, owner: "face")

        let state = try XCTUnwrap(try adapter.handleWireOperation("overlay.state", payload: .map([:]), owner: "face"))
        XCTAssertTrue(state.visible)
        XCTAssertFalse(state.paused)
        XCTAssertEqual(state.items.map(\.id), ["w-pt", "w-hl"])

        try adapter.handleWireOperation("overlay.pause", payload: .map([:]), owner: "face")
        XCTAssertTrue(adapter.isPaused)

        try adapter.handleWireOperation("overlay.resume", payload: .map([:]), owner: "face")
        XCTAssertFalse(adapter.isPaused)

        try adapter.handleWireOperation("overlay.clear", payload: .map([:]), owner: "face")
        XCTAssertFalse(adapter.isVisible)

        XCTAssertThrowsError(try adapter.handleWireOperation("overlay.unknown", payload: .map([:]), owner: "face")) { error in
            XCTAssertEqual((error as? OverlayError)?.wireCode, "unsupported")
        }
    }
}
