import Foundation
import XCTest
@testable import SoftmaxOverlay

// S3b lifecycle tests: per-part speech pacing, reverse erase, capacity reservations, interactive
// count reconciliation and the async router entry. Everything outside the `#if canImport(AppKit)`
// block at the bottom is Foundation-only and also runs on Linux (the SwiftPM harness compiles
// the Foundation-only `OverlaySketch*.swift` files + `OverlaySpeechPacer.swift` against shims);
// the AppKit block needs macOS.

private let streamA = String(repeating: "a", count: 32)

@MainActor
private final class EraseTrackingSurface: OverlaySketchSurface {
    var events: [String] = []
    var eraseCalls: [[String]] = []
    var eraseDuration: TimeInterval = 0.7

    func sync(marks: [OverlaySketchMark], revealedPartIDs: Set<String>) {
        events.append("sync:\(marks.map(\.id).joined(separator: ","))")
    }
    func reveal(markIDs: [String], animated: Bool) -> TimeInterval {
        events.append("reveal:\(markIDs.joined(separator: ","))")
        return 0.25
    }
    func erase(markIDs: [String], animated: Bool) -> TimeInterval {
        eraseCalls.append(markIDs)
        events.append("erase:\(markIDs.joined(separator: ","))")
        return eraseDuration
    }
    func removeAll() { events.append("removeAll") }
}

/// Surface that does not implement `erase`: the protocol default must keep it working.
@MainActor
private final class PlainSurface: OverlaySketchSurface {
    func sync(marks: [OverlaySketchMark], revealedPartIDs: Set<String>) {}
    func reveal(markIDs: [String], animated: Bool) -> TimeInterval { 0 }
    func removeAll() {}
}

private let threePartSource = """
{"v":1,"marks":[
{"k":"line","pts":[[100,100],[900,900]],"w":40},
{"k":"line","pts":[[100,200],[900,1900]],"w":40},
{"part":"p2","k":"text","at":[100,100],"text":"two","size":300},
{"k":"rect","box":[5000,5000,2000,1000],"w":30,"fill":"none"}
]}
"""

@MainActor
final class OverlayS3bPacingTests: XCTestCase {
    private func position(chunk: UInt64, positionMS: UInt64, state: OverlaySpeechPlaybackState = .playing,
                          stream: String = streamA) -> OverlaySpeechPositionEvent {
        OverlaySpeechPositionEvent(stream: stream, chunk: chunk, item: "i", playedMS: positionMS,
                                   positionMS: positionMS, state: state)
    }

    private func makePacer() -> (OverlaySpeechPacer, Box) {
        let box = Box()
        let pacer = OverlaySpeechPacer()
        pacer.onReleasePart = { box.parts.append("\($0):\($1)") }
        pacer.onReleaseBeat = { box.beats.append($0) }
        return (pacer, box)
    }

    @MainActor
    final class Box {
        var parts: [String] = []
        var beats: [String] = []
    }

    // MARK: Per-part pacing

    func testEachPartReleasesAtItsOwnSpeechChunkNotAllAtOneIndex() {
        let (pacer, box) = makePacer()
        let now = pacer.registerParts(overlayID: "s", paceStream: streamA, sayIndex: 2, partIDs: ["p1", "p2", "p3"])
        XCTAssertTrue(now.isEmpty)
        XCTAssertEqual(pacer.pendingPartIDs(for: "s"), ["p1", "p2", "p3"])

        pacer.receiveSpeechPosition(position(chunk: 1, positionMS: 100))
        XCTAssertEqual(box.parts, [], "before say_index nothing may be revealed")
        pacer.receiveSpeechPosition(position(chunk: 2, positionMS: 200))
        XCTAssertEqual(box.parts, ["s:p1"])
        pacer.receiveSpeechPosition(position(chunk: 3, positionMS: 300))
        XCTAssertEqual(box.parts, ["s:p1", "s:p2"])
        XCTAssertEqual(pacer.pendingPartIDs(for: "s"), ["p3"])
        pacer.receiveSpeechPosition(position(chunk: 9, positionMS: 900))
        XCTAssertEqual(box.parts, ["s:p1", "s:p2", "s:p3"], "a jump past several beats releases them in order")
        XCTAssertTrue(box.beats.isEmpty, "part beats never fire the whole-overlay callback")
        XCTAssertEqual(pacer.releasedOverlayIDs, [])
    }

    func testPartsAlreadyReachedReleaseSynchronouslyInOrderOnRegister() {
        let (pacer, box) = makePacer()
        pacer.receiveSpeechPosition(position(chunk: 1, positionMS: 100))
        let now = pacer.registerParts(overlayID: "s", paceStream: streamA, sayIndex: 0, partIDs: ["p1", "p2", "p3"])
        XCTAssertEqual(now, ["p1", "p2"])
        XCTAssertEqual(box.parts, ["s:p1", "s:p2"])
        XCTAssertEqual(pacer.pendingPartIDs(for: "s"), ["p3"])
    }

    func testFinishedReleasesRemainingPartsAndStoppedDoesNot() {
        let (pacer, box) = makePacer()
        pacer.registerParts(overlayID: "s", paceStream: streamA, sayIndex: 5, partIDs: ["p1", "p2"])
        pacer.receiveSpeechPosition(position(chunk: 0, positionMS: 400, state: .stopped))
        XCTAssertEqual(box.parts, [])
        pacer.receiveSpeechPosition(position(chunk: 0, positionMS: 500, state: .finished))
        XCTAssertEqual(box.parts, ["s:p1", "s:p2"])
    }

    func testBargeInHoldsPartsAndResumeFlushesOnlyReachedBeats() {
        let (pacer, box) = makePacer()
        pacer.registerParts(overlayID: "s", paceStream: streamA, sayIndex: 0, partIDs: ["p1", "p2", "p3"])
        pacer.receiveSpeechPosition(position(chunk: 0, positionMS: 10))
        XCTAssertEqual(box.parts, ["s:p1"])
        pacer.receiveSpeechBargeIn(OverlaySpeechBargeInEvent(utterance: "u", stream: streamA, item: "i",
                                                             playedMS: 10, positionMS: 10, reflex: .stopped))
        pacer.receiveSpeechPosition(position(chunk: 2, positionMS: 300))
        XCTAssertEqual(box.parts, ["s:p1"], "paused: marks already drawn stay, nothing new draws")
        pacer.resume()
        XCTAssertEqual(box.parts, ["s:p1", "s:p2", "s:p3"])
    }

    func testPerItemPauseBlocksOnlyThatOverlaysParts() {
        let (pacer, box) = makePacer()
        pacer.registerParts(overlayID: "a", paceStream: streamA, sayIndex: 0, partIDs: ["p1"])
        pacer.registerParts(overlayID: "b", paceStream: streamA, sayIndex: 0, partIDs: ["p1"])
        pacer.pause(id: "a")
        pacer.receiveSpeechPosition(position(chunk: 0, positionMS: 10))
        XCTAssertEqual(box.parts, ["b:p1"])
        pacer.resume(id: "a")
        XCTAssertEqual(box.parts, ["b:p1", "a:p1"])
    }

    func testDropAppendAndClearOnlyTouchTheirOwnPartBeats() {
        let (pacer, box) = makePacer()
        pacer.registerParts(overlayID: "s", paceStream: streamA, sayIndex: 1, partIDs: ["p1", "p2"])
        pacer.registerParts(overlayID: "t", paceStream: streamA, sayIndex: 1, partIDs: ["p1"])
        pacer.dropParts(overlayID: "s", partIDs: ["p1"])
        XCTAssertEqual(pacer.pendingPartIDs(for: "s"), ["p2"])
        XCTAssertEqual(pacer.pendingPartIDs(for: "t"), ["p1"])
        let released = pacer.appendParts(overlayID: "s", partIDs: ["p3"])
        XCTAssertTrue(released.isEmpty)
        XCTAssertEqual(pacer.pendingPartIDs(for: "s"), ["p2", "p3"])
        XCTAssertTrue(pacer.appendParts(overlayID: "ghost", partIDs: ["p1"]).isEmpty, "no part pace, nothing to append to")
        pacer.clear(id: "s")
        XCTAssertEqual(pacer.pendingPartIDs(for: "s"), [])
        pacer.receiveSpeechPosition(position(chunk: 5, positionMS: 500))
        XCTAssertEqual(box.parts, ["t:p1"], "cleared overlay never releases")
    }

    func testReRegisteringAnOverlayReplacesItsOldBeatsAndWholeBeatsStillWork() {
        let (pacer, box) = makePacer()
        pacer.registerParts(overlayID: "s", paceStream: streamA, sayIndex: 0, partIDs: ["p1", "p2"])
        pacer.registerParts(overlayID: "s", paceStream: streamA, sayIndex: 3, partIDs: ["q1"])
        XCTAssertEqual(pacer.pendingPartIDs(for: "s"), ["q1"])
        pacer.register(overlayID: "w", paceStream: streamA, sayIndex: 1)
        pacer.receiveSpeechPosition(position(chunk: 1, positionMS: 100))
        XCTAssertEqual(box.beats, ["w"])
        XCTAssertEqual(box.parts, [])
        XCTAssertEqual(pacer.releasedOverlayIDs, ["w"])
    }

    // MARK: Runtime: partial reveal and reverse erase

    func testRevealPartsLeavesOtherHiddenPartsHiddenAndHonoursPause() throws {
        let runtime = OverlaySketchRuntime(surface: EraseTrackingSurface())
        try runtime.load(marksV1: threePartSource)
        XCTAssertEqual(runtime.partIDs, ["p1", "p2", "p3"])
        XCTAssertEqual(runtime.reveal(parts: ["p2"]).map(\.partID), ["p2"])
        XCTAssertEqual(runtime.revealedPartIDs, ["p2"])
        XCTAssertEqual(runtime.unrevealedPartIDs, ["p1", "p3"])
        XCTAssertTrue(runtime.reveal(parts: ["p2"]).isEmpty, "already visible parts are not revealed twice")
        runtime.pause()
        XCTAssertTrue(runtime.reveal(parts: ["p1"]).isEmpty)
        XCTAssertEqual(runtime.revealedPartIDs, ["p2"])
    }

    func testEraseOfAVisiblePartPlaysReverseBeforeTheSyncThatRemovesIt() throws {
        let surface = EraseTrackingSurface()
        let runtime = OverlaySketchRuntime(surface: surface)
        try runtime.load(marksV1: threePartSource)
        runtime.revealAll()
        surface.events.removeAll()
        let result = try runtime.apply(OverlaySketchEdit(op: .erase, targetPart: "p2"))
        XCTAssertEqual(surface.eraseCalls, [["m1", "m2"]])
        XCTAssertEqual(result.eraseDuration, 0.7)
        XCTAssertEqual(result.removedPartIDs, ["p2"])
        XCTAssertEqual(surface.events.first, "erase:m1,m2", "reverse draw starts before the sync that detaches the layers")
        XCTAssertEqual(surface.events.last, "sync:m0,m3")
    }

    func testEraseOfAnUnrevealedOrInvalidPartPlaysNothing() throws {
        let surface = EraseTrackingSurface()
        let runtime = OverlaySketchRuntime(surface: surface)
        try runtime.load(marksV1: threePartSource)
        let hidden = try runtime.apply(OverlaySketchEdit(op: .erase, targetPart: "p1"))
        XCTAssertEqual(hidden.eraseDuration, 0)
        XCTAssertTrue(surface.eraseCalls.isEmpty, "nothing visible, nothing to animate")
        runtime.revealAll()
        let before = runtime.document
        XCTAssertThrowsError(try runtime.apply(OverlaySketchEdit(op: .erase, targetPart: "p9")))
        XCTAssertThrowsError(try runtime.apply(OverlaySketchEdit(op: .erase)))
        XCTAssertTrue(surface.eraseCalls.isEmpty, "a rejected erase must not animate anything")
        XCTAssertEqual(runtime.document, before)
    }

    func testNonEraseEditsAndSurfacesWithoutEraseSupportStayInstant() throws {
        let surface = EraseTrackingSurface()
        let runtime = OverlaySketchRuntime(surface: surface)
        try runtime.load(marksV1: threePartSource)
        runtime.revealAll()
        let recolor = try runtime.apply(OverlaySketchEdit(op: .recolor, targetPart: "p1", params: [.string("tone", "coral")]))
        XCTAssertEqual(recolor.eraseDuration, 0)
        XCTAssertTrue(surface.eraseCalls.isEmpty)

        let plain = OverlaySketchRuntime(surface: PlainSurface())
        try plain.load(marksV1: threePartSource)
        plain.revealAll()
        let erased = try plain.apply(OverlaySketchEdit(op: .erase, targetPart: "p1"))
        XCTAssertEqual(erased.eraseDuration, 0)
        XCTAssertEqual(plain.partIDs, ["p2", "p3"])
        let undone = try plain.undo()
        XCTAssertEqual(undone.partIDs, ["p1", "p2", "p3"])
    }
}

// MARK: - Adapter lifecycle (macOS only; needs AppKit panels)

#if canImport(AppKit) && canImport(QuartzCore)
import AppKit
import QuartzCore

@MainActor
private final class DisplayProvider: OverlayDisplayProvider {
    func activeDisplays() -> [OverlayDisplayDescriptor] {
        [OverlayDisplayDescriptor(displayID: 1, frame: CGRect(x: 0, y: 0, width: 1000, height: 700), scaleMilli: 1000)]
    }
}

@MainActor
private final class QuietEscapeMonitor: OverlayEscapeKeyMonitor {
    func start(onEscape: @escaping @MainActor () -> Bool) {}
    func stop() {}
}

@MainActor
final class OverlayS3bAdapterTests: XCTestCase {
    private func makeAdapter() -> OverlayAdapter {
        let adapter = OverlayAdapter(
            windowManager: OverlayWindowManager(displayProvider: DisplayProvider(), observeScreenChanges: false),
            escapeMonitor: QuietEscapeMonitor())
        adapter.drawingCueReduceMotion = { false }
        return adapter
    }

    private func sketchWire(id: String = "s", source: String = threePartSource, stream: String? = streamA,
                            sayIndex: Int = 0, cues: Bool = true) throws -> OverlayWireValue {
        var native: [String: Any] = ["id": id, "display_id": 1,
            "bounds_milli": ["x": 0, "y": 0, "w": 5000, "h": 5000],
            "format": "marks_v1", "source": source, "sound_cues": cues]
        if let stream { native["pace_stream"] = stream; native["say_index"] = sayIndex }
        return try OverlayWireValue.parseJSON(JSONSerialization.data(withJSONObject: native))
    }

    private func position(chunk: UInt64) -> OverlaySpeechPositionEvent {
        OverlaySpeechPositionEvent(stream: streamA, chunk: chunk, item: "i", playedMS: chunk * 100,
                                   positionMS: chunk * 100, state: .playing)
    }

    func testPacedSketchRevealsOnePartPerBeatAndTheCuePlaysOnlyAfterEachReveal() async throws {
        let adapter = makeAdapter()
        defer { adapter.shutdown() }
        var revealedWhenCueFired: [Int] = []
        adapter.onDrawingCue = { [unowned adapter] in
            revealedWhenCueFired.append(adapter.sketches["s"]?.revealedPartIDs.count ?? -1)
        }
        _ = try await adapter.performOverlayOperation("overlay.sketch", payload: sketchWire(sayIndex: 1), owner: "face")
        let runtime = try XCTUnwrap(adapter.sketches["s"])
        XCTAssertEqual(runtime.revealedPartIDs, [], "paced sketch starts bare")
        XCTAssertEqual(revealedWhenCueFired, [], "no sound before anything is drawn")

        adapter.receiveSpeechPosition(position(chunk: 0))
        XCTAssertEqual(runtime.revealedPartIDs, [])
        adapter.receiveSpeechPosition(position(chunk: 1))
        XCTAssertEqual(runtime.revealedPartIDs, ["p1"])
        adapter.receiveSpeechPosition(position(chunk: 2))
        XCTAssertEqual(runtime.revealedPartIDs, ["p1", "p2"])
        XCTAssertEqual(revealedWhenCueFired, [1, 2], "each cue fires with its part already revealed")
        adapter.receiveSpeechPosition(position(chunk: 3))
        XCTAssertTrue(runtime.isFullyRevealed)
        XCTAssertEqual(revealedWhenCueFired, [1, 2, 3])
    }

    func testUnpacedSketchRevealsEverythingThenCuesOnceAndNoCueWhenNotRequested() async throws {
        let adapter = makeAdapter()
        defer { adapter.shutdown() }
        var cues = 0
        adapter.onDrawingCue = { cues += 1 }
        _ = try await adapter.performOverlayOperation("overlay.sketch", payload: sketchWire(stream: nil), owner: "face")
        XCTAssertTrue(try XCTUnwrap(adapter.sketches["s"]).isFullyRevealed)
        XCTAssertEqual(cues, 1)
        _ = try await adapter.performOverlayOperation("overlay.sketch", payload: sketchWire(id: "q", stream: nil, cues: false), owner: "face")
        XCTAssertEqual(cues, 1)
    }

    func testReplacingAPacedSketchDropsTheOldBeatsAndEditKeepsWaitingPartsHidden() async throws {
        let adapter = makeAdapter()
        defer { adapter.shutdown() }
        _ = try await adapter.performOverlayOperation("overlay.sketch", payload: sketchWire(), owner: "face")
        adapter.receiveSpeechPosition(position(chunk: 0))
        let runtime = try XCTUnwrap(adapter.sketches["s"])
        XCTAssertEqual(runtime.revealedPartIDs, ["p1"])
        let recolor = try OverlayWireValue.parseJSON(#"{"id":"s","op":"recolor","target_part":"p1","params":[{"name":"tone","value":"coral"}]}"#)
        _ = try adapter.editSketch(recolor, owner: "face")
        XCTAssertEqual(runtime.revealedPartIDs, ["p1"], "an edit must not leak parts still waiting for their speech beat")
        adapter.receiveSpeechPosition(position(chunk: 1))
        XCTAssertEqual(runtime.revealedPartIDs, ["p1", "p2"])

        let erase = try OverlayWireValue.parseJSON(#"{"id":"s","op":"erase","target_part":"p3","params":[]}"#)
        _ = try adapter.editSketch(erase, owner: "face")
        XCTAssertEqual(adapter.speechPacer.pendingPartIDs(for: "s"), [], "erased part no longer waits for a beat")

        _ = try await adapter.performOverlayOperation("overlay.sketch", payload: sketchWire(sayIndex: 40), owner: "face")
        XCTAssertEqual(adapter.sketches["s"]?.revealedPartIDs, [], "the replacement is paced by its own say_index, not the old beats")
        XCTAssertEqual(adapter.speechPacer.pendingPartIDs(for: "s"), ["p1", "p2", "p3"])
    }

    // MARK: Capacity reservations

    func testInFlightBuildsReserveSlotsAgainstThe64ItemCap() throws {
        let adapter = makeAdapter()
        defer { adapter.shutdown() }
        for index in 0..<62 { adapter.recordLiveItem(id: "live-\(index)", kind: .point) }
        try adapter.ensureCapacityForItem(id: "new-a")
        adapter.buildTickets["new-a"] = UUID(); adapter.buildKinds["new-a"] = .sketch
        try adapter.ensureCapacityForItem(id: "new-a")      // a build never blocks itself
        try adapter.ensureCapacityForItem(id: "new-b")      // 62 live + 1 reserved: one slot left
        adapter.buildTickets["new-b"] = UUID(); adapter.buildKinds["new-b"] = .sketch
        XCTAssertThrowsError(try adapter.ensureCapacityForItem(id: "new-c")) { error in
            XCTAssertEqual((error as? OverlayError)?.wireCode, "resource_exhausted")
        }
        try adapter.ensureCapacityForItem(id: "live-3")     // replacing a live id needs no new slot
        adapter.endBuild(id: "new-b", ticket: adapter.buildTickets["new-b"]!)
        try adapter.ensureCapacityForItem(id: "new-c")
    }

    func testInFlightFigureBuildsReserveMetalStages() throws {
        let adapter = makeAdapter()
        defer { adapter.shutdown() }
        adapter.buildTickets["a"] = UUID(); adapter.buildKinds["a"] = .figure
        try adapter.ensureStageCapacity(id: "b")
        adapter.buildTickets["b"] = UUID(); adapter.buildKinds["b"] = .figure
        XCTAssertThrowsError(try adapter.ensureStageCapacity(id: "c")) { error in
            XCTAssertEqual((error as? OverlayError)?.wireCode, "resource_exhausted")
        }
        try adapter.ensureStageCapacity(id: "a")
        adapter.buildTickets["s"] = UUID(); adapter.buildKinds["s"] = .sketch
        adapter.buildTickets["b"] = nil; adapter.buildKinds["b"] = nil
        try adapter.ensureStageCapacity(id: "c") // a sketch build holds no stage
    }

    func testEscapeDropsEveryReservation() async throws {
        let adapter = makeAdapter()
        defer { adapter.shutdown() }
        adapter.buildTickets["a"] = UUID(); adapter.buildKinds["a"] = .figure
        adapter.interactiveStageDisplays["fig"] = 1
        _ = adapter.triggerEscapeKillSwitch()
        XCTAssertTrue(adapter.buildTickets.isEmpty)
        XCTAssertTrue(adapter.buildKinds.isEmpty)
        XCTAssertTrue(adapter.interactiveStageDisplays.isEmpty)
    }

    // MARK: Interactive region count

    func testCardChangesNoLongerWipeTheInteractiveStageRegion() throws {
        let adapter = makeAdapter()
        defer { adapter.shutdown() }
        let panel = try adapter.windowManager.ensurePanel(for: 1, show: true)
        adapter.interactiveStageDisplays["fig"] = 1      // as installed by an interactive figure
        adapter.recordLiveItem(id: "fig", kind: .figure)
        let card = try OverlayWireValue.parseJSON(#"{"id":"c","display_id":1,"x_milli":100,"y_milli":100,"title":"t","markdown":"m","pinnable":false}"#)
        try adapter.handleWireOperation("overlay.card", payload: card, owner: "face")
        XCTAssertFalse(panel.overlayIgnoresMouseEvents)
        try adapter.handleWireOperation("overlay.clear", payload: .map(["id": .string("c")]), owner: "face")
        XCTAssertFalse(panel.overlayIgnoresMouseEvents, "removing the card must keep the live interactive stage clickable")
        adapter.interactiveStageDisplays["fig"] = nil
        adapter.reconcileInteractiveCounts()
        XCTAssertTrue(panel.overlayIgnoresMouseEvents)
    }

    // MARK: Router

    func testRouterForwardsPendingActionHooksAndRejectsSyncSketchEntry() async throws {
        let adapter = makeAdapter()
        defer { adapter.shutdown() }
        for operation in ["overlay.state", "overlay.point", "overlay.highlight", "overlay.card", "overlay.sketch",
                          "overlay.figure", "overlay.edit", "overlay.pause", "overlay.resume", "overlay.clear"] {
            XCTAssertTrue(OverlayAdapter.routedOperations.contains(operation), operation)
        }
        var outcomes: [OverlayActionOutcome] = []
        let highlight = try OverlayWireValue.parseJSON(#"{"id":"h","display_id":1,"rect_milli":{"x":0,"y":0,"w":1000,"h":1000},"style":"box","tone":"mint"}"#)
        _ = try await adapter.performOverlayOperation("overlay.highlight", payload: highlight, owner: "face",
                                                      actionID: "act-1", completion: { outcomes.append($0) })
        XCTAssertEqual(outcomes, [.succeeded])
        let state = try await adapter.performOverlayOperation("overlay.state", payload: .map([:]), owner: "face")
        guard case .state(let snapshot) = state else { return XCTFail("state must come back as .state") }
        XCTAssertEqual(snapshot.items.map(\.id), ["h"])
        XCTAssertThrowsError(try adapter.handleWireOperation("overlay.sketch", payload: sketchWire(stream: nil), owner: "face")) { error in
            XCTAssertEqual((error as? OverlayError)?.wireCode, "unsupported")
        }
    }
}

@MainActor
final class OverlayS3bEraseLayerTests: XCTestCase {
    private let source = #"{"v":1,"marks":[{"k":"line","pts":[[0,0],[1000,1000]],"w":40},{"k":"line","pts":[[0,0],[2000,2000]],"w":40}]}"#

    func testEraseUnDrawsVisibleLayersInReverseThenRemovesThem() throws {
        let runtime = OverlaySketchRuntime.layerBacked(canvasSize: CGSize(width: 800, height: 600), reduceMotion: { false })
        try runtime.load(marksV1: source)
        runtime.revealAll()
        let surface = try XCTUnwrap(runtime.layerSurface)
        let erasedLayer = try XCTUnwrap(surface.markLayer(for: "m1"))
        let result = try runtime.apply(OverlaySketchEdit(op: .erase, targetPart: "p2"))
        XCTAssertGreaterThan(result.eraseDuration, 0)
        XCTAssertEqual(surface.markLayerIDs, ["m0"], "the erased mark is gone from the live set at once")
        XCTAssertEqual(surface.departingLayerCount, 1)
        XCTAssertNotNil(erasedLayer.superlayer, "its layer stays mounted while the reverse draw plays")
        let stroke = try XCTUnwrap(erasedLayer.sublayers?.first as? CAShapeLayer)
        XCTAssertNotNil(stroke.animation(forKey: "sketch.erase"))
        XCTAssertEqual(stroke.strokeEnd, 0)
        runtime.clear()
        XCTAssertNil(erasedLayer.superlayer, "Escape/clear removes layers that are still animating out")
        XCTAssertEqual(surface.departingLayerCount, 0)
    }

    func testReduceMotionAndHiddenPartsEraseInstantly() throws {
        let still = OverlaySketchRuntime.layerBacked(canvasSize: CGSize(width: 800, height: 600), reduceMotion: { true })
        try still.load(marksV1: source)
        still.revealAll()
        let result = try still.apply(OverlaySketchEdit(op: .erase, targetPart: "p2"))
        XCTAssertEqual(result.eraseDuration, 0)
        XCTAssertEqual(still.layerSurface?.departingLayerCount, 0)
        XCTAssertEqual(still.rootLayer?.sublayers?.count, 1)

        let moving = OverlaySketchRuntime.layerBacked(canvasSize: CGSize(width: 800, height: 600), reduceMotion: { false })
        try moving.load(marksV1: source)
        let hidden = try moving.apply(OverlaySketchEdit(op: .erase, targetPart: "p2"))
        XCTAssertEqual(hidden.eraseDuration, 0)
        XCTAssertEqual(moving.rootLayer?.sublayers?.count, 1)
    }
}
#endif
