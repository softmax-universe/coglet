import AppKit
import SoftmaxCore
import SwiftUI
import XCTest
@testable import Softmax

/// Retry, admission and retirement of the image surface, on local fixtures only.
@MainActor
final class ImageSurfaceRecoveryTests: XCTestCase {
    private let policy = DisplayURLPolicy(allowedFolders: [FileManager.default.temporaryDirectory])

    /// Holds every load until the test settles it. It deliberately ignores cancellation,
    /// so only the recovery's own fence can stop a late result.
    @MainActor private final class Gate {
        var held: [CheckedContinuation<Data, Error>] = []
        private(set) var calls = 0
        var load: ImageSurfaceRecovery.Load {
            { [self] _, _ in
                calls += 1
                return try await withCheckedThrowingContinuation { held.append($0) }
            }
        }
        func wait(forCalls count: Int) async throws {
            for _ in 0..<10_000 where held.count < count { await Task.yield() }
            XCTAssertEqual(held.count, count)
            if held.count < count { throw CancellationError() }
        }
    }

    @MainActor private final class Flags {
        var started = false
        var cancelled = false
    }

    private let remote = URL(string: "https://fixture.invalid/image.png")!

    private func fixtureURL() -> URL {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("recovery-\(UUID().uuidString).png")
        addTeardownBlock { try? FileManager.default.removeItem(at: url) }
        return url
    }

    private func png() throws -> Data {
        let bitmap = try bitmap1x(size: NSSize(width: 4, height: 4))
        return try XCTUnwrap(bitmap.representation(using: .png, properties: [:]))
    }

    private func label(_ phase: ImageSurfaceRecovery.Phase) -> String {
        switch phase {
        case .idle: "idle"
        case .loading: "loading"
        case .loaded: "loaded"
        case .failed: "failed"
        }
    }

    func testMissingThenUndecodableThenRepairedLocalFileLoadsOnRetry() async throws {
        let file = fixtureURL()
        let recovery = ImageSurfaceRecovery()
        recovery.open(file, policy: policy)
        XCTAssertEqual(label(recovery.phase), "loading")
        await recovery.task?.value
        XCTAssertEqual(label(recovery.phase), "failed")

        try Data("not an image".utf8).write(to: file)
        recovery.retry()
        XCTAssertEqual(label(recovery.phase), "loading")
        await recovery.task?.value
        XCTAssertEqual(label(recovery.phase), "failed")

        try png().write(to: file)
        recovery.retry()
        await recovery.task?.value
        XCTAssertEqual(label(recovery.phase), "loaded")
        recovery.retry() // A loaded image is not reloaded.
        XCTAssertEqual(label(recovery.phase), "loaded")
        XCTAssertNil(recovery.task)
    }

    func testRetryRefusesAPathThatNowLeavesTheAllowedFolders() async throws {
        let folder = FileManager.default.temporaryDirectory
            .appendingPathComponent("recovery-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: folder) }
        let outside = fixtureURL()
        try png().write(to: outside)
        let file = folder.appendingPathComponent("image.png")
        let recovery = ImageSurfaceRecovery()
        recovery.open(file, policy: DisplayURLPolicy(allowedFolders: [folder]))
        await recovery.task?.value
        XCTAssertEqual(label(recovery.phase), "failed")

        try FileManager.default.createSymbolicLink(at: file, withDestinationURL: outside)
        recovery.retry()
        XCTAssertNil(recovery.task)
        XCTAssertEqual(label(recovery.phase), "failed")
    }

    func testRepeatedRetryAdmitsOneAttempt() async throws {
        let gate = Gate()
        let recovery = ImageSurfaceRecovery(load: gate.load)
        recovery.open(remote, policy: policy)
        recovery.retry() // Ignored while the first attempt is loading.
        try await gate.wait(forCalls: 1)
        let first = recovery.task
        gate.held.removeFirst().resume(throwing: URLError(.timedOut))
        await first?.value
        XCTAssertEqual(label(recovery.phase), "failed")

        recovery.retry()
        recovery.retry()
        recovery.retry()
        try await gate.wait(forCalls: 1)
        for _ in 0..<100 { await Task.yield() }
        XCTAssertEqual(gate.calls, 2)
        let second = recovery.task
        gate.held.removeFirst().resume(returning: try png())
        await second?.value
        XCTAssertEqual(label(recovery.phase), "loaded")
        XCTAssertEqual(gate.calls, 2)
    }

    func testCloseDuringLoadPublishesNeitherImageNorFailure() async throws {
        for succeeds in [true, false] {
            let gate = Gate()
            let recovery = ImageSurfaceRecovery(load: gate.load)
            recovery.open(remote, policy: policy)
            try await gate.wait(forCalls: 1)
            let task = try XCTUnwrap(recovery.task)
            recovery.close()
            XCTAssertTrue(task.isCancelled)
            if succeeds {
                gate.held.removeFirst().resume(returning: try png())
            } else {
                gate.held.removeFirst().resume(throwing: URLError(.timedOut))
            }
            await task.value
            XCTAssertEqual(label(recovery.phase), "idle", "succeeds: \(succeeds)")
            recovery.retry()
            XCTAssertNil(recovery.task)
            XCTAssertEqual(gate.calls, 1)
        }
    }

    func testRetiredAttemptCannotOverwriteItsReplacement() async throws {
        let gate = Gate()
        let recovery = ImageSurfaceRecovery(load: gate.load)
        recovery.open(remote, policy: policy)
        try await gate.wait(forCalls: 1)
        let retired = recovery.task
        recovery.open(remote, policy: policy)
        try await gate.wait(forCalls: 2)
        let current = recovery.task
        gate.held.removeFirst().resume(returning: try png())
        await retired?.value
        XCTAssertEqual(label(recovery.phase), "loading")
        gate.held.removeFirst().resume(throwing: URLError(.timedOut))
        await current?.value
        XCTAssertEqual(label(recovery.phase), "failed")
    }

    func testTearingDownTheViewCancelsItsLoad() throws {
        let flags = Flags()
        let load: ImageSurfaceRecovery.Load = { _, _ in
            flags.started = true
            do {
                try await Task.sleep(nanoseconds: 60_000_000_000)
            } catch {
                flags.cancelled = true
                throw error
            }
            return Data()
        }
        autoreleasepool {
            let window = present(NSHostingView(
                rootView: ImageSurfaceView(url: fixtureURL(), policy: policy, load: load)), scheme: .light)
            XCTAssertTrue(spin { flags.started })
            window.contentView = nil // What the surface window does when it closes.
            window.close()
        }
        XCTAssertTrue(spin { flags.cancelled })
    }

    func testFailureControlsFitTheMinimumWindowAndRetryNatively() throws {
        for scheme in [ColorScheme.light, .dark] {
            let file = fixtureURL()
            let host = NSHostingView(rootView: ImageSurfaceView(url: file, policy: policy))
            let window = present(host, scheme: scheme)
            defer { window.contentView = nil; window.close() }
            XCTAssertTrue(spin { self.find(ImageSurfaceFailureControls.Controls.self, in: host) != nil })
            let controls = try XCTUnwrap(find(ImageSurfaceFailureControls.Controls.self, in: host))
            host.layoutSubtreeIfNeeded()
            controls.layoutSubtreeIfNeeded()

            XCTAssertEqual(host.bounds.size, NSSize(width: 320, height: 240))
            XCTAssertTrue(host.bounds.insetBy(dx: -0.5, dy: -0.5).contains(controls.convert(controls.bounds, to: host)))
            let message = controls.message.convert(controls.message.bounds, to: controls)
            let button = controls.button.convert(controls.button.bounds, to: controls)
            for frame in [message, button] {
                XCTAssertTrue(controls.bounds.insetBy(dx: 15.5, dy: 15.5).contains(frame), "\(scheme): \(frame)")
            }
            XCTAssertFalse(message.intersects(button))
            XCTAssertGreaterThanOrEqual(message.width + 0.5, controls.message.intrinsicContentSize.width)
            XCTAssertGreaterThanOrEqual(button.width + 0.5, controls.button.intrinsicContentSize.width)
            XCTAssertEqual(controls.message.stringValue, "Unable to load image")
            XCTAssertEqual(controls.button.title, "Try again")

            let image = try bitmap1x(size: controls.bounds.size)
            controls.cacheDisplay(in: controls.bounds, to: image)
            let background = try luminance(image, NSPoint(x: 8, y: 8), height: controls.bounds.height)
            XCTAssertEqual(background < 0.5, scheme == .dark)
            XCTAssertGreaterThanOrEqual(
                try contrast(image, in: message, against: background, height: controls.bounds.height), 4.5, "\(scheme)")
            // Inside the bezel, left of the title.
            let bezel = try luminance(image, NSPoint(x: button.minX + 9, y: button.midY), height: controls.bounds.height)
            XCTAssertGreaterThanOrEqual(
                try contrast(image, in: button.insetBy(dx: 10, dy: 8), against: bezel, height: controls.bounds.height),
                4.5, "\(scheme)")

            try png().write(to: file)
            controls.button.performClick(nil)
            XCTAssertTrue(spin { self.find(ImageSurfaceFailureControls.Controls.self, in: host) == nil
                && self.find(NSScrollView.self, in: host) != nil })
        }
    }

    private func present(_ content: NSView, scheme: ColorScheme) -> NSWindow {
        let size = NSSize(width: 320, height: 240)
        let window = NSWindow(contentRect: NSRect(origin: .zero, size: size),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.appearance = NSAppearance(named: scheme == .dark ? .darkAqua : .aqua)
        window.contentView = content
        window.setContentSize(size)
        window.orderBack(nil)
        content.layoutSubtreeIfNeeded()
        return window
    }

    private func spin(until condition: () -> Bool) -> Bool {
        let deadline = Date(timeIntervalSinceNow: 5)
        while !condition(), Date() < deadline {
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.02))
        }
        return condition()
    }

    private func find<T: NSView>(_ type: T.Type, in view: NSView) -> T? {
        (view as? T) ?? view.subviews.lazy.compactMap { self.find(type, in: $0) }.first
    }

    /// One pixel per point, whatever the display of the host.
    private func bitmap1x(size: NSSize) throws -> NSBitmapImageRep {
        let bitmap = try XCTUnwrap(NSBitmapImageRep(
            bitmapDataPlanes: nil, pixelsWide: Int(size.width), pixelsHigh: Int(size.height),
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
            colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0))
        bitmap.size = size
        return bitmap
    }

    /// `point` is in the unflipped coordinates of the drawn view; bitmap rows count from the top.
    private func luminance(_ bitmap: NSBitmapImageRep, _ point: NSPoint, height: CGFloat) throws -> Double {
        let color = try XCTUnwrap(bitmap.colorAt(x: Int(point.x), y: Int(height - point.y))?.usingColorSpace(.sRGB))
        func linear(_ value: CGFloat) -> Double {
            value <= 0.04045 ? Double(value) / 12.92 : pow((Double(value) + 0.055) / 1.055, 2.4)
        }
        return 0.2126 * linear(color.redComponent) + 0.7152 * linear(color.greenComponent)
            + 0.0722 * linear(color.blueComponent)
    }

    private func contrast(_ bitmap: NSBitmapImageRep, in rect: NSRect, against background: Double,
                          height: CGFloat) throws -> Double {
        var best = 1.0
        for y in stride(from: rect.minY.rounded(.up), to: rect.maxY, by: 1) {
            for x in stride(from: rect.minX.rounded(.up), to: rect.maxX, by: 1) {
                let pixel = try luminance(bitmap, NSPoint(x: x, y: y), height: height)
                best = max(best, (max(pixel, background) + 0.05) / (min(pixel, background) + 0.05))
            }
        }
        return best
    }
}
