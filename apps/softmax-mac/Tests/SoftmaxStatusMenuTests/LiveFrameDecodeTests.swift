import AppKit
import SoftmaxCore
import SwiftUI
import XCTest
@testable import Softmax

@MainActor final class LiveFrameDecodeTests: XCTestCase {
    private var source: LiveStreamSurface {
        LiveStreamSurface(id: "room", title: "Room", frameURL: URL(string: "https://example.com/frame.png")!)
    }

    private func fixture(width: Int = 2, height: Int = 2,
                         type: NSBitmapImageRep.FileType = .png) throws -> Data {
        let bitmap = try XCTUnwrap(NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: width, pixelsHigh: height,
            bitsPerSample: 8, samplesPerPixel: 3, hasAlpha: false, isPlanar: false,
            colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0))
        memset(try XCTUnwrap(bitmap.bitmapData), 0, bitmap.bytesPerRow * height)
        return try XCTUnwrap(bitmap.representation(using: type, properties: [:]))
    }

    private func eventually(_ condition: () -> Bool, file: StaticString = #filePath, line: UInt = #line) async throws {
        for _ in 0..<200 {
            if condition() { return }
            try await Task.sleep(for: .milliseconds(10))
        }
        XCTFail("Expected frame state not reached", file: file, line: line)
    }

    /// A deliberately non-cooperative synchronous decoder, like an ImageIO call already in progress.
    private final class HeldDecoder: @unchecked Sendable {
        let release = DispatchSemaphore(value: 0)
        private let lock = NSLock()
        private var calls = 0
        private var completed = false
        let frame: PreparedLiveFrame
        init(frame: PreparedLiveFrame) { self.frame = frame }
        var count: Int { lock.lock(); defer { lock.unlock() }; return calls }
        var finished: Bool { lock.lock(); defer { lock.unlock() }; return completed }
        func decode(_ data: Data) -> PreparedLiveFrame {
            lock.lock(); calls += 1; lock.unlock()
            release.wait()
            lock.lock(); completed = true; lock.unlock()
            return frame
        }
    }

    func testHeldDecodeKeepsMainActorResponsiveAndDoesNotQueueFrames() async throws {
        let data = try fixture()
        let decoder = HeldDecoder(frame: try PreparedLiveFrame.decode(data))
        var loads = 0
        let session = LiveStreamSession(source: source, policy: .standard(), companion: nil,
            load: { _, _ in loads += 1; return data }, decode: { decoder.decode($0) })
        defer { decoder.release.signal(); session.end() }
        session.start(); session.start()
        try await eventually { decoder.count == 1 }
        // These main-actor operations must run while the background decoder remains blocked.
        session.setMuted(false)
        XCTAssertFalse(session.muted)
        for _ in 0..<3 {
            try await Task.sleep(for: .milliseconds(110))
            XCTAssertEqual(loads, 1)
            XCTAssertEqual(decoder.count, 1)
            XCTAssertNil(session.image)
        }
        decoder.release.signal()
        try await eventually { session.image != nil }
        session.end()
    }

    func testEndDuringNonCooperativeDecodeRejectsLateSuccess() async throws {
        let data = try fixture()
        let decoder = HeldDecoder(frame: try PreparedLiveFrame.decode(data))
        var loads = 0
        let session = LiveStreamSession(source: source, policy: .standard(), companion: nil,
            load: { _, _ in loads += 1; return data }, decode: { decoder.decode($0) })
        defer { decoder.release.signal(); session.end() }
        session.start()
        try await eventually { decoder.count == 1 }
        session.end(); session.start()
        decoder.release.signal()
        try await eventually { decoder.finished }
        try await Task.sleep(for: .milliseconds(220))
        XCTAssertTrue(session.ended)
        XCTAssertNil(session.image)
        XCTAssertNil(session.videoFailure)
        XCTAssertEqual(loads, 1)
        XCTAssertEqual(decoder.count, 1)
    }

    func testNativePNGJPEGAndDimensionBoundaries() throws {
        for type in [NSBitmapImageRep.FileType.png, .jpeg] {
            for (width, height) in [(1, 1), (4096, 1), (1, 4096), (4096, 4096)] {
                let frame = try PreparedLiveFrame.decode(fixture(width: width, height: height, type: type))
                XCTAssertEqual(frame.raster.width, width)
                XCTAssertEqual(frame.raster.height, height)
                XCTAssertEqual(frame.raster.bitsPerPixel, 32)
                XCTAssertNotNil(frame.raster.dataProvider?.data)
            }
        }
        for (width, height) in [(4097, 1), (1, 4097)] {
            XCTAssertThrowsError(try PreparedLiveFrame.decode(fixture(width: width, height: height)))
        }
    }

    func testNativeRejectsInvalidUnsupportedTruncatedAndOversizeData() throws {
        for data in [Data(), Data("not an image".utf8), Data(repeating: 0, count: LiveFrameLoader.maxBytes + 1),
                     try fixture(type: .tiff), Data(try fixture().prefix(24))] {
            XCTAssertThrowsError(try PreparedLiveFrame.decode(data))
        }
    }

    func testPreparedFrameRendersAtMinimumSizeAndEveryTextSize() async throws {
        let data = try fixture()
        for scale in [1.0, 1.3, 1.6] {
            for appearance in [NSAppearance.Name.aqua, .darkAqua] {
                let session = LiveStreamSession(source: source, policy: .standard(), companion: nil,
                    load: { _, _ in data })
                defer { session.end() }
                session.start()
                try await eventually { session.image != nil }
                var frames: [String: CGRect] = [:]
                let host = NSHostingView(rootView: LiveStreamSurfaceView(session: session, end: {}, pictureInPicture: {},
                    fullscreen: {}, onFrame: { frames[$0] = $1 }).environment(\.softmaxTextScale, scale))
                host.sizingOptions = []
                let bounds = NSRect(x: 0, y: 0, width: 320, height: 240)
                let window = NSWindow(contentRect: bounds, styleMask: [.borderless], backing: .buffered, defer: false)
                window.isReleasedWhenClosed = false
                window.appearance = NSAppearance(named: appearance)
                window.contentView = host; host.frame = bounds
                defer { window.contentView = nil; window.close() }
                window.orderBack(nil)
                try await eventually { host.layoutSubtreeIfNeeded(); return frames["privacy"] != nil && frames["end"] != nil }
                for id in ["privacy", "end"] {
                    let rect = try XCTUnwrap(frames[id])
                    XCTAssertGreaterThan(rect.height, 0)
                    XCTAssertTrue(bounds.insetBy(dx: -0.5, dy: -0.5).contains(rect))
                }
                XCTAssertFalse(try XCTUnwrap(frames["privacy"]).intersects(XCTUnwrap(frames["end"])))
                let bitmap = try XCTUnwrap(host.bitmapImageRepForCachingDisplay(in: bounds))
                host.cacheDisplay(in: bounds, to: bitmap)
                XCTAssertGreaterThan(bitmap.pixelsWide, 0)
            }
        }
        // Existing LiveStreamFailureContrastTests retains the 1x raster contrast gate.
        // No view, privacy strip, control position, or color is changed by this decoder fix.
    }
}
