import AppKit
import SoftmaxCore
import SwiftUI
import XCTest
@testable import Softmax

private final class HeldImageRender: @unchecked Sendable {
    let entered = XCTestExpectation(description: "Off-main render entered")
    let returned = XCTestExpectation(description: "Held render returned")
    let gate = DispatchSemaphore(value: 0)
    let fails: Bool
    init(fails: Bool = true) { self.fails = fails }
    private let lock = NSLock()
    private var widths: [Int?] = []
    var calls: [Int?] { lock.lock(); defer { lock.unlock() }; return widths }
    func render(_ image: CGImage, _ recipe: DisplayImageEdit) throws -> NSImage {
        XCTAssertFalse(Thread.isMainThread)
        lock.lock(); widths.append(recipe.outputWidth); lock.unlock()
        if recipe.outputWidth == 200 {
            entered.fulfill()
            XCTAssertEqual(gate.wait(timeout: .now() + 5), .success)
            defer { returned.fulfill() }
            if fails { throw URLError(.cannotDecodeContentData) }
        }
        return try ImageEditorRenderer.render(image, recipe: recipe)
    }
}

@MainActor final class ImageEditorResponsivenessTests: XCTestCase {
    private func fixture() throws -> CGImage {
        let context = try XCTUnwrap(CGContext(data: nil, width: 20, height: 20, bitsPerComponent: 8,
            bytesPerRow: 0, space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
        return try XCTUnwrap(context.makeImage())
    }
    private func settle(_ session: ImageEditorSession) async throws {
        let deadline = ContinuousClock.now.advanced(by: .seconds(5))
        while session.busy && ContinuousClock.now < deadline { try await Task.sleep(for: .milliseconds(5)) }
        XCTAssertFalse(session.busy)
    }
    func testRenderCallbacksAreSendable() {
        func requireSendable<T: Sendable>(_ value: T) {}
        let renderer: ImageEditorSession.Render = ImageEditorRenderer.render
        let fake: ImageEditorSession.Render = HeldImageRender().render
        requireSendable(renderer)
        requireSendable(fake)
    }
    func testHeldRenderAllowsMainActorEditsAndUndoCoalescesToNewest() async throws {
        let held = HeldImageRender(fails: false)
        let session = ImageEditorSession(original: try fixture(), render: held.render)
        try await settle(session)
        let previous = try XCTUnwrap(session.preview)
        let oldRevision = session.revision
        session.replace(.init(outputWidth: 200))
        await fulfillment(of: [held.entered], timeout: 5)
        defer { held.gate.signal() }
        // These calls execute on MainActor while bitmap work is deterministically held.
        XCTAssertTrue(session.busy); XCTAssertTrue(session.preview === previous)
        XCTAssertFalse(session.canExport); XCTAssertNil(session.exportPNG(for: oldRevision))
        for width in 201...300 { session.replace(.init(outputWidth: width)) }
        session.replace(.init(outputWidth: 400)); session.undo()
        XCTAssertEqual(session.recipe.outputWidth, 300)
        XCTAssertEqual(held.calls.count, 2, "No task/queued render per edit")
        held.gate.signal()
        try await settle(session)
        XCTAssertEqual(held.calls, [nil, 200, 300])
        XCTAssertTrue(session.canExport); XCTAssertFalse(session.failed)
        let data = try XCTUnwrap(session.exportPNG(for: session.revision))
        XCTAssertEqual(try XCTUnwrap(NSBitmapImageRep(data: data)).pixelsWide, 300)
        XCTAssertNil(session.exportPNG(for: oldRevision))
        session.release()
    }
    func testFailedRenderRetainsPreviewAndNextEditRecovers() async throws {
        let held = HeldImageRender()
        let session = ImageEditorSession(original: try fixture(), render: held.render)
        try await settle(session)
        let previous = session.preview
        session.replace(.init(outputWidth: 200))
        await fulfillment(of: [held.entered], timeout: 5)
        held.gate.signal()
        try await settle(session)
        XCTAssertTrue(session.failed); XCTAssertFalse(session.canExport)
        XCTAssertTrue(session.preview === previous)
        session.undo()
        try await settle(session)
        XCTAssertFalse(session.failed); XCTAssertTrue(session.canExport)
        session.release()
    }
    func testReleaseDropsHeldAndPendingResults() async throws {
        let held = HeldImageRender(fails: false)
        let session = ImageEditorSession(original: try fixture(), render: held.render)
        try await settle(session)
        session.replace(.init(outputWidth: 200))
        await fulfillment(of: [held.entered], timeout: 5)
        session.replace(.init(outputWidth: 300)); session.release()
        held.gate.signal()
        await fulfillment(of: [held.returned], timeout: 5)
        // Wait for the main-actor completion, not an arbitrary sleep after the worker returns.
        let deadline = ContinuousClock.now.advanced(by: .seconds(5))
        while session.working && ContinuousClock.now < deadline { try await Task.sleep(for: .milliseconds(5)) }
        XCTAssertFalse(session.working)
        XCTAssertNil(session.preview); XCTAssertNil(session.original)
        XCTAssertFalse(session.busy); XCTAssertFalse(session.failed); XCTAssertFalse(session.canExport)
        XCTAssertEqual(held.calls, [nil, 200])
    }

    func testExportGeometryRetiresBusyFramesAfterRepeatedFastUndo() async throws {
        let session = ImageEditorSession(original: try fixture())
        defer { session.release() }
        try await settle(session)
        var frames: [String: CGRect] = [:]
        let host = NSHostingView(rootView: ImageEditorExportControls(session: session,
            copy: {}, save: {}, provider: { NSItemProvider() }, onFrames: { frames = $0 })
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading))
        host.sizingOptions = []
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 320, height: 240),
            styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = host
        window.orderBack(nil)
        defer { window.contentView = nil; window.close() }
        func awaitReadyFrames() async throws {
            let deadline = ContinuousClock.now.advanced(by: .seconds(2))
            repeat {
                host.layoutSubtreeIfNeeded()
                // Let pending layout tasks publish before inspecting the snapshot.
                try await Task.sleep(for: .milliseconds(5))
                if Set(frames.keys) == Set(["copy", "save", "drag"]) { return }
            } while ContinuousClock.now < deadline
            XCTFail("Export geometry did not settle: \(frames.keys.sorted())")
        }
        try await awaitReadyFrames()
        for width in 21...26 {
            session.replace(.init(outputWidth: width))
            XCTAssertTrue(session.busy)
            host.layoutSubtreeIfNeeded()
            // Undo before yielding: the small render can finish in the same
            // display turn as the transient busy layout. No root-view reset.
            session.undo()
            host.layoutSubtreeIfNeeded()
            try await settle(session)
            XCTAssertTrue(session.canExport)
            try await awaitReadyFrames()
            XCTAssertNil(frames["busy"])
            XCTAssertNil(frames["drag-unavailable"])
            for id in ["copy", "save", "drag"] {
                let frame = try XCTUnwrap(frames[id])
                XCTAssertGreaterThan(frame.width, 0)
                XCTAssertGreaterThan(frame.height, 0)
                XCTAssertTrue(host.bounds.insetBy(dx: -0.5, dy: -0.5).contains(frame))
            }
        }
    }

    func testBusyAndExportControlsFitMinimumWindowAndHaveOneXContrast() async throws {
        for dark in [false, true] {
            for scale in [1.0, 1.3, 1.6] {
                let held = HeldImageRender()
                let session = ImageEditorSession(original: try fixture(), render: held.render)
                try await settle(session)
                session.replace(.init(outputWidth: 200))
                await fulfillment(of: [held.entered], timeout: 5)
                defer { held.gate.signal(); session.release() }
                var frames: [String: CGRect] = [:]
                let host = NSHostingView(rootView: ImageEditorExportControls(session: session,
                    copy: {}, save: {}, provider: { NSItemProvider() }, onFrames: { frames = $0 })
                    // Match the controls-local origin to the host bitmap origin.
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                    .environment(\.softmaxTextScale, scale).environment(\.colorScheme, dark ? .dark : .light))
                host.sizingOptions = []
                let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 320, height: 240),
                    styleMask: [.titled], backing: .buffered, defer: false)
                window.isReleasedWhenClosed = false
                window.appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
                window.contentView = host; window.setContentSize(NSSize(width: 320, height: 240))
                window.orderBack(nil)
                defer { window.contentView = nil; window.close() }
                // Rendering completion and SwiftUI geometry publication are separate.
                // Wait for the current controls, not a fixed delay or cached old frames.
                func awaitFrames(_ ids: [String]) async throws {
                    let deadline = ContinuousClock.now.advanced(by: .seconds(2))
                    repeat {
                        host.layoutSubtreeIfNeeded()
                        if ids.allSatisfy({ frames[$0].map { $0.width > 0 && $0.height > 0 } == true }) { return }
                        try await Task.sleep(for: .milliseconds(5))
                    } while ContinuousClock.now < deadline
                    XCTFail("Missing current export geometry: \(ids), published: \(frames.keys.sorted()), scale \(scale), dark \(dark)")
                }
                try await awaitFrames(["busy", "copy", "save", "drag-unavailable"])
                XCTAssertLessThanOrEqual(host.fittingSize.width, 320.5)
                XCTAssertLessThanOrEqual(host.fittingSize.height, 240.5)
                XCTAssertFalse(session.canExport)
                for id in ["busy", "copy", "save", "drag-unavailable"] {
                    let frame = try XCTUnwrap(frames[id], id)
                    XCTAssertTrue(host.bounds.insetBy(dx: -0.5, dy: -0.5).contains(frame), "Clipped \(id): \(frame)")
                    XCTAssertGreaterThan(frame.height, 12 * scale)
                }
                let bitmap = try XCTUnwrap(NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: 320, pixelsHigh: 240,
                    bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
                    colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0))
                bitmap.size = host.bounds.size; host.cacheDisplay(in: host.bounds, to: bitmap)
                func luminance(_ x: Int, _ y: Int) throws -> Double {
                    let color = try XCTUnwrap(bitmap.colorAt(x: x, y: y)?.usingColorSpace(.sRGB))
                    func linear(_ c: CGFloat) -> Double {
                        c <= 0.04045 ? Double(c) / 12.92 : pow((Double(c) + 0.055) / 1.055, 2.4)
                    }
                    return 0.2126 * linear(color.redComponent) + 0.7152 * linear(color.greenComponent) + 0.0722 * linear(color.blueComponent)
                }
                let background = try luminance(1, 1)
                XCTAssertEqual(background < 0.5, dark)
                var best = 1.0
                let busyFrame = try XCTUnwrap(frames["busy"])
                for y in Int(busyFrame.minY)..<Int(busyFrame.maxY) {
                    for x in Int(busyFrame.minX)..<Int(busyFrame.maxX) {
                        let ink = try luminance(x, y)
                        best = max(best, (max(ink, background) + 0.05) / (min(ink, background) + 0.05))
                    }
                }
                XCTAssertGreaterThanOrEqual(best, 4.5, "1x busy/export text, scale \(scale), dark \(dark)")
                held.gate.signal()
                try await settle(session)
                XCTAssertTrue(session.failed)
                frames.removeAll()
                session.undo()
                try await settle(session)
                XCTAssertTrue(session.canExport)
                try await awaitFrames(["copy", "save", "drag"])
                XCTAssertNil(frames["drag-unavailable"])
                XCTAssertNil(frames["busy"])
                XCTAssertLessThanOrEqual(host.fittingSize.width, 320.5)
                XCTAssertLessThanOrEqual(host.fittingSize.height, 240.5)
                for id in ["copy", "save", "drag"] {
                    let frame = try XCTUnwrap(frames[id], id)
                    XCTAssertTrue(host.bounds.insetBy(dx: -0.5, dy: -0.5).contains(frame), "Clipped \(id)")
                }
            }
        }
    }
}
