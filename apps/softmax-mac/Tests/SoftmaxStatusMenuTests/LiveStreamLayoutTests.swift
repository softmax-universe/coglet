import AppKit
import SoftmaxCore
import SwiftUI
import XCTest
@testable import Softmax

@MainActor final class LiveStreamLayoutTests: XCTestCase {
    private final class Companion: LiveStreamCompanion {
        var ends = 0
        var commands: [String] = []
        var failing = false
        func sendAudio(_ packet: LiveStreamAudio) { XCTFail("No capture without local consent") }
        func receiveAudio() -> LiveStreamAudio? {
            failing ? LiveStreamAudio(samples: [0, 0, 0], sampleRate: 48000) : nil
        }
        func control(_ id: String) throws {
            if failing { throw LiveStreamError.unavailable }; commands.append(id)
        }
        func end() { ends += 1 }
    }
    private var source: LiveStreamSurface {
        LiveStreamSurface(id: "room", title: "Conference room", frameURL: URL(string: "https://example.com/frame.jpg")!,
            controls: [.init(id: "left", label: "Pan left"), .init(id: "right", label: "Pan right")], twoWayAudio: true)
    }
    func testEndIsIdempotentAndLatePermissionCannotReopenMic() async {
        var grant: CheckedContinuation<Bool, Never>?
        let companion = Companion()
        let session = LiveStreamSession(source: source, policy: .standard(), companion: companion,
            permission: { await withCheckedContinuation { grant = $0 } })
        XCTAssertFalse(session.micActive)
        XCTAssertTrue(session.muted)
        session.control("unknown"); session.control("left")
        XCTAssertEqual(companion.commands, ["left"])
        session.setTalking(true)
        for _ in 0..<50 where grant == nil { await Task.yield() }
        XCTAssertNotNil(grant)
        session.end(); session.end()
        grant?.resume(returning: true)
        for _ in 0..<10 { await Task.yield() }
        XCTAssertFalse(session.micActive)
        XCTAssertFalse(session.requestingMic)
        XCTAssertTrue(session.ended)
        XCTAssertEqual(companion.ends, 1)
        session.control("right")
        XCTAssertEqual(companion.commands, ["left"])
    }
    func testWindowCloseReleasesSession() throws {
        let window = AppKitDisplaySurfaceWindow(id: UUID(), content: .liveStream(source), title: "Live",
            policy: .standard(), after: nil, onClosed: { _ in })
        let session = try XCTUnwrap(window.liveSession)
        window.close()
        XCTAssertTrue(session.ended)
        XCTAssertNil(window.liveSession)
        XCTAssertNil(session.image)
    }
    func testRedirectsCannotLeaveRegisteredOriginOrRelaxPolicy() {
        let origin = source.frameURL
        XCTAssertTrue(LiveFrameRedirectGuard.allows(URL(string: "https://example.com/next.jpg"), from: origin, policy: .standard()))
        for raw in ["https://other.example/frame.jpg", "http://example.com/frame.jpg", "https://example.com:444/frame.jpg",
                    "https://user:password@example.com/frame.jpg"] {
            XCTAssertFalse(LiveFrameRedirectGuard.allows(URL(string: raw), from: origin, policy: .standard()))
        }
    }
    func testPrivacyAndEndStayVisibleAtMinimumWindowSize() async throws {
        for scale in [1.0, 1.3, 1.6] {
            for appearance in [NSAppearance.Name.aqua, .darkAqua] {
                let companion = Companion()
                companion.failing = true
                let session = LiveStreamSession(source: source, policy: .standard(), companion: companion,
                    permission: { false }, load: { _, _ in throw URLError(.notConnectedToInternet) },
                    startAudio: { _ in throw LiveStreamError.unavailable })
                session.setTalking(true)
                for _ in 0..<50 where session.requestingMic { await Task.yield() }
                session.setMuted(false); session.receivePacket(); session.control("left")
                defer { session.end() }
                var frames: [String: CGRect] = [:]
                let host = NSHostingView(rootView: LiveStreamSurfaceView(session: session, end: {}, pictureInPicture: {},
                    fullscreen: {}, onFrame: { frames[$0] = $1 }).environment(\.softmaxTextScale, scale))
                host.sizingOptions = []
                let size = NSSize(width: 320, height: 240)
                let window = NSWindow(contentRect: NSRect(origin: .zero, size: size),
                    styleMask: [.borderless], backing: .buffered, defer: false)
                window.isReleasedWhenClosed = false
                window.appearance = NSAppearance(named: appearance)
                window.contentView = host
                defer { window.contentView = nil; window.close() }
                host.frame = NSRect(origin: .zero, size: size)
                window.orderBack(nil)
                for _ in 0..<50 where frames.count < 3 || session.failures.count < 4 {
                    host.layoutSubtreeIfNeeded()
                    try await Task.sleep(for: .milliseconds(20))
                }
                XCTAssertEqual(session.failures.count, 4)
                for id in ["privacy", "end", "failures"] {
                    let frame = try XCTUnwrap(frames[id])
                    XCTAssertGreaterThan(frame.height, 0)
                    XCTAssertGreaterThanOrEqual(frame.minX, -0.5)
                    XCTAssertGreaterThanOrEqual(frame.minY, -0.5)
                    XCTAssertLessThanOrEqual(frame.maxX, size.width + 0.5)
                    XCTAssertLessThanOrEqual(frame.maxY, size.height + 0.5)
                }
                XCTAssertFalse(try XCTUnwrap(frames["privacy"]).intersects(XCTUnwrap(frames["end"])))
                let errors = try XCTUnwrap(frames["failures"])
                XCTAssertGreaterThan(errors.height, 20, "Error viewport remains usable and scrollable")
                XCTAssertFalse(errors.intersects(try XCTUnwrap(frames["privacy"])))
                XCTAssertFalse(errors.intersects(try XCTUnwrap(frames["end"])))
            }
        }
        // Privacy strip is explicitly white on black in both appearances (WCAG contrast 21:1).
    }
}
