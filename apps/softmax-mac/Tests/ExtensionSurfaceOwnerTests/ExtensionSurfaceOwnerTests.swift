import AppKit
import Foundation
import XCTest
import CogletTypes
import SoftmaxRuntime

@MainActor
private final class OwnerDisplayFixture: OverlayDisplayProvider {
    func activeDisplays() -> [OverlayDisplayDescriptor] {
        [OverlayDisplayDescriptor(displayID: 1, frame: CGRect(x: 0, y: 0, width: 1280, height: 720))]
    }
}

@MainActor
private final class OwnerPanelFixture: OverlaySurfaceWindow {
    let displayID: UInt64
    let overlayWindowNumber = 9001
    var overlayFrame: CGRect
    let overlayLevel: NSWindow.Level = .screenSaver
    let overlayCollectionBehavior: NSWindow.CollectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
    let isOverlayOpaque = false
    var overlayIgnoresMouseEvents = true
    var isOverlayVisible = false
    let canvasView: OverlayCanvasView

    init(display: OverlayDisplayDescriptor) {
        displayID = display.displayID
        overlayFrame = display.frame
        canvasView = OverlayCanvasView(frame: CGRect(origin: .zero, size: display.frame.size))
    }
    func updateFrame(_ frame: CGRect) { overlayFrame = frame }
    func showOverlay() { isOverlayVisible = true }
    func hideOverlay() { isOverlayVisible = false }
    func closeOverlay() { isOverlayVisible = false }
}

/// Compiles the actual app owners and native adapters into this test target.
/// No duplicate owner implementation and no Screen Recording permission prompt.
@MainActor
final class ExtensionSurfaceOwnerTests: XCTestCase {
    func testScreenReleasePurgesRAMAndSpilledHandlesAndDisablesDocumentGrant() async throws {
        for memoryBytes in [0, 1024] {
            let spill = FileManager.default.temporaryDirectory.appendingPathComponent("owner-release-" + UUID().uuidString)
            defer { try? FileManager.default.removeItem(at: spill) }
            let store = PrivateFrameStore(maxMemoryBytes: memoryBytes, spillDirectory: spill)
            let document = ActiveDocumentReader(isGrantEnabled: true)
            let adapter = ScreenCaptureAdapter(frameStore: store, documentReader: document)
            await adapter.setCaptureEnabled(true)
            let owner = ScreenSurfaceOwner(adapter: adapter)
            try await owner.acquireResource(owner: "face")
            let bytes = Data([1, 2, 3, 4])
            let bounds = try RectPx(displayID: 1, x: 0, y: 0, width: 1, height: 1, scaleMilli: 1000)
            let handle = try await store.store(imageData: bytes, mime: .png, widthPx: 1, heightPx: 1,
                                               bounds: bounds, ownerID: "face")
            let before = try await store.dereference(frameID: handle.frameID, ownerID: "face", expectedGrantEpoch: handle.grantEpoch)
            XCTAssertEqual(before.data, bytes)
            let files = await store.spilledFileURLs()
            XCTAssertEqual(files.count, memoryBytes == 0 ? 1 : 0)
            XCTAssertTrue(files.allSatisfy { FileManager.default.fileExists(atPath: $0.path) })

            // This is the RuntimeHost teardown seam, not a direct adapter shutdown.
            await owner.releaseResource(owner: "face")
            let count = await store.liveFrameCount()
            let epoch = await store.currentGrantEpoch()
            let captureEnabled = await adapter.isCaptureEnabled()
            let documentEnabled = await document.isGrantEnabled()
            XCTAssertEqual(count, 0)
            XCTAssertGreaterThan(epoch, handle.grantEpoch)
            XCTAssertFalse(captureEnabled)
            XCTAssertFalse(documentEnabled)
            XCTAssertTrue(files.allSatisfy { !FileManager.default.fileExists(atPath: $0.path) })
            do {
                _ = try await store.dereference(frameID: handle.frameID, ownerID: "face", expectedGrantEpoch: handle.grantEpoch)
                XCTFail("retired runtime handle disclosed private bytes")
            } catch let error as ScreenPerceptionError {
                XCTAssertEqual(error, .notFound)
            }
            // Duplicate teardown remains safe; no frame or permission resurrection.
            await owner.releaseResource(owner: "face")
            let afterDuplicate = await store.liveFrameCount()
            XCTAssertEqual(afterDuplicate, 0)
        }
    }

    func testOverlayOnlyReleaseDoesNotRevokeScreenAndSuccessorNeedsExplicitOptIn() async throws {
        let document = ActiveDocumentReader(isGrantEnabled: true)
        let adapter = ScreenCaptureAdapter(documentReader: document)
        await adapter.setCaptureEnabled(true)
        let owner = ScreenSurfaceOwner(adapter: adapter)
        // RuntimeHost may detach an installed screen handler for overlay-only
        // work, but never acquired a screen session in that case.
        await owner.releaseResource(owner: "face")
        let captureStillEnabled = await adapter.isCaptureEnabled()
        let documentStillEnabled = await document.isGrantEnabled()
        XCTAssertTrue(captureStillEnabled)
        XCTAssertTrue(documentStillEnabled)
        try await owner.acquireResource(owner: "face")
        await owner.releaseResource(owner: "unrelated-owner")
        let stillOwned = await adapter.isCaptureEnabled()
        XCTAssertTrue(stillOwned)
        await owner.releaseResource(owner: "face")
        try await owner.acquireResource(owner: "successor")
        let captureAfterAcquire = await adapter.isCaptureEnabled()
        let documentAfterAcquire = await document.isGrantEnabled()
        XCTAssertFalse(captureAfterAcquire)
        XCTAssertFalse(documentAfterAcquire)
        // Exercise the existing explicit settings-policy path; acquisition alone
        // must never renew an old screen opt-in or old handle grant epoch.
        await adapter.setCaptureEnabled(true)
        await document.setGrantEnabled(true)
        await owner.releaseResource(owner: "face")
        let successorEnabled = await adapter.isCaptureEnabled()
        let successorDocumentEnabled = await document.isGrantEnabled()
        XCTAssertTrue(successorEnabled)
        XCTAssertTrue(successorDocumentEnabled)
        await owner.releaseResource(owner: "successor")
    }

    func testAlreadyCancelledOverlayTaskNeverEntersNativeAdapter() async throws {
        let adapter = OverlayAdapter()
        var nativeAccesses = 0
        let owner = OverlaySurfaceOwner {
            nativeAccesses += 1
            return adapter
        }
        // A main-actor task cannot execute until this synchronous setup yields;
        // cancellation is therefore established before performAction starts.
        for operation in ["overlay.point", "overlay.pause", "overlay.resume", "overlay.clear"] {
            let task = Task { @MainActor in
                try await owner.performAction(operation: operation, args: .map([]),
                                              owner: "face", actionID: String(repeating: "a", count: 32))
            }
            task.cancel()
            do {
                _ = try await task.value
                XCTFail("cancelled action entered native execution: \(operation)")
            } catch ExtensionSurfaceFailure.cancelled {
                // No native call, including validation, is allowed before entry.
            }
            XCTAssertEqual(nativeAccesses, 0)
        }
        XCTAssertEqual(adapter.liveItemCount, 0)
    }

    func testCancellationAfterNativeRegistrationCompletesPendingActionAndReleaseClearsOverlay() async throws {
        let windows = OverlayWindowManager(displayProvider: OwnerDisplayFixture(), observeScreenChanges: false,
                                           panelFactory: { OwnerPanelFixture(display: $0) })
        let adapter = OverlayAdapter(windowManager: windows)
        let owner = OverlaySurfaceOwner { adapter }
        try await owner.acquireResource(owner: "face")
        let registered = expectation(description: "actual native pending action registered")
        let cleaned = expectation(description: "actual native pending action cancelled")
        var sawRegistration = false
        var sawCleanup = false
        adapter.onVisibilityChanged = { _ in
            if !sawRegistration, adapter.pendingActionCount == 1 {
                sawRegistration = true
                registered.fulfill()
            } else if sawRegistration, !sawCleanup, adapter.pendingActionCount == 0 {
                sawCleanup = true
                cleaned.fulfill()
            }
        }
        let task = Task { @MainActor in
            try await owner.performAction(operation: "overlay.point", args: .map([
                CBORMapEntry("id", .text("pending-point")),
                CBORMapEntry("display_id", .unsigned(1)),
                CBORMapEntry("x_milli", .unsigned(5000)),
                CBORMapEntry("y_milli", .unsigned(5000)),
                CBORMapEntry("duration_ms", .unsigned(30_000)),
            ]), owner: "face", actionID: String(repeating: "b", count: 32))
        }
        defer { task.cancel() }
        let registrationResult = await XCTWaiter.fulfillment(of: [registered], timeout: 3)
        XCTAssertEqual(registrationResult, .completed)
        XCTAssertEqual(adapter.pendingActionCount, 1)
        task.cancel()
        do {
            _ = try await task.value
            XCTFail("expected native action cancellation")
        } catch ExtensionSurfaceFailure.cancelled {}
        // Native cleanup is asynchronous; wait for its actual adapter callback,
        // not Task.yield(), the tool receipt, or a polling sleep.
        let cleanupResult = await XCTWaiter.fulfillment(of: [cleaned], timeout: 3)
        XCTAssertEqual(cleanupResult, .completed)
        XCTAssertEqual(adapter.pendingActionCount, 0)
        await owner.releaseResource(owner: "face")
        XCTAssertEqual(adapter.liveItemCount, 0)
        XCTAssertNil(adapter.currentOwner)
        adapter.onVisibilityChanged = nil
    }

    func testPreEntryCancellationRemainsTerminalAfterLateSuccess() async throws {
        let state = PendingOutcomeBox()
        XCTAssertFalse(state.resume(with: .failure(ExtensionSurfaceFailure.cancelled)))
        XCTAssertFalse(state.resume(with: .success(.map([]))))
        do {
            let _: CBORValue = try await withCheckedThrowingContinuation { continuation in
                XCTAssertFalse(state.setContinuationIfPending(continuation))
            }
            XCTFail("late callback erased cancellation")
        } catch ExtensionSurfaceFailure.cancelled {}
        XCTAssertFalse(state.resume(with: .success(.map([]))))
    }

    func testCancellationAfterEntrySettlesExactlyOnceAndRequestsNativeCleanup() async throws {
        let state = PendingOutcomeBox()
        do {
            let _: CBORValue = try await withCheckedThrowingContinuation { continuation in
                XCTAssertTrue(state.setContinuationIfPending(continuation))
                XCTAssertTrue(state.resume(with: .failure(ExtensionSurfaceFailure.cancelled)))
                XCTAssertFalse(state.resume(with: .success(.map([]))))
                XCTAssertFalse(state.resume(with: .failure(ExtensionSurfaceFailure.cancelled)))
            }
            XCTFail("expected cancellation")
        } catch ExtensionSurfaceFailure.cancelled {}
    }
}
