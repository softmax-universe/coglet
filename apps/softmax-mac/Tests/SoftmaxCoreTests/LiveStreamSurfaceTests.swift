import Foundation
import XCTest
@testable import SoftmaxCore

@MainActor final class LiveStreamSurfaceTests: XCTestCase {
    private final class Window: DisplaySurfaceWindow {
        var closed = false
        func close() { closed = true }
    }
    private final class Host: DisplaySurfaceHost {
        var windows: [Window] = []
        func makeWindow(id: SurfaceID, content: DisplayContent, title: String,
                        onClosed: @escaping @MainActor (SurfaceID) -> Void) -> any DisplaySurfaceWindow {
            let window = Window(); windows.append(window); return window
        }
    }
    private func source(_ url: String = "https://example.com/frame.jpg", controls: [LiveStreamSurface.Control] = []) -> LiveStreamSurface {
        LiveStreamSurface(id: "room", title: "Conference room", frameURL: URL(string: url)!, controls: controls)
    }
    func testAdmissionDoesNotBroadenURLPolicy() throws {
        let policy = DisplayURLPolicy(allowedFolders: [])
        try source().validate(policy: policy)
        try source("http://127.0.0.1/frame.jpg").validate(policy: policy)
        for url in ["http://example.com/frame.jpg", "rtsp://example.com/live", "file:///tmp/frame.jpg",
                    "https://user:password@example.com/frame.jpg", "javascript:alert(1)"] {
            XCTAssertThrowsError(try source(url).validate(policy: policy), url)
        }
        XCTAssertThrowsError(try source(controls: [.init(id: "left", label: "Left"), .init(id: "left", label: "Again")]).validate(policy: policy))
        XCTAssertThrowsError(try source(controls: [.init(id: "left", label: String(repeating: "x", count: 81))]).validate(policy: policy))
    }
    func testRegistrationReplacementRevocationAndPluginDisableCloseWindows() throws {
        let host = Host(), stream = source()
        let manager = DisplaySurfaceManager(host: host)
        XCTAssertThrowsError(try manager.open(.liveStream(stream)))
        try manager.registerLiveStream(LiveStreamRegistration(surface: stream))
        let id = try manager.open(.liveStream(stream))
        XCTAssertEqual(manager.list().first?.content.kindName, "live_stream")
        try manager.registerLiveStream(LiveStreamRegistration(surface: stream))
        XCTAssertTrue(host.windows[0].closed)
        XCTAssertFalse(manager.close(id))
        _ = try manager.open(.liveStream(stream))
        manager.unregisterLiveStream(stream.id)
        XCTAssertTrue(host.windows[1].closed)
        XCTAssertThrowsError(try manager.open(.liveStream(stream)))
        try manager.registerLiveStream(LiveStreamRegistration(surface: stream))
        _ = try manager.open(.liveStream(stream))
        manager.setEnabled(false)
        XCTAssertTrue(host.windows[2].closed)
        XCTAssertThrowsError(try manager.open(.liveStream(stream)))
    }
    func testToolCannotSupplyItsOwnURLControlsOrMicConsent() async throws {
        let host = Host(), manager = DisplaySurfaceManager(host: Host())
        _ = host
        let tools = DisplayTools(surfaces: manager)
        let tool = try XCTUnwrap(tools.toolSet.tools.first { $0.name == "display.open_live_stream" })
        let denied = try await tool.perform(["source_id": "room"])
        XCTAssertEqual(denied["error"] as? String, "Denied")
        try manager.registerLiveStream(LiveStreamRegistration(surface: source()))
        for extra in ["url", "microphone", "controls"] {
            do { _ = try await tool.perform(["source_id": "room", extra: "yes"]); XCTFail(extra) } catch {}
        }
        let opened = try await tool.perform(["source_id": "room"])
        let id = try XCTUnwrap(opened["id"] as? String)
        XCTAssertTrue(tools.opened.contains(try XCTUnwrap(UUID(uuidString: id))))
    }
    func testPCMBounds() {
        XCTAssertTrue(LiveStreamAudio(samples: [0, -1, 1], sampleRate: 48000).isValid)
        for packet in [LiveStreamAudio(samples: [], sampleRate: 48000),
                       LiveStreamAudio(samples: [.nan], sampleRate: 48000),
                       LiveStreamAudio(samples: [0], sampleRate: .infinity),
                       LiveStreamAudio(samples: [2], sampleRate: 48000),
                       LiveStreamAudio(samples: Array(repeating: 0, count: 9601), sampleRate: 48000)] {
            XCTAssertFalse(packet.isValid)
        }
    }
}
