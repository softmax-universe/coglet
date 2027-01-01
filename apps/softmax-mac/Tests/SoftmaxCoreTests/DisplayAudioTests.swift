import Foundation
import XCTest
@testable import SoftmaxCore

@MainActor final class DisplayAudioTests: XCTestCase {
    private final class Window: DisplaySurfaceWindow {
        var closed = false
        var seeks: [Double] = []
        var span: Int?
        func close() { closed = true }
        func seekAudio(seconds: Double, span: Int?) -> Bool { seeks.append(seconds); self.span = span; return true }
    }
    private final class Host: DisplaySurfaceHost {
        var windows: [Window] = []
        func makeWindow(id: SurfaceID, content: DisplayContent, title: String,
                        onClosed: @escaping @MainActor (SurfaceID) -> Void) -> any DisplaySurfaceWindow {
            let window = Window(); windows.append(window)
            return window
        }
    }
    private let url = URL(string: "https://example.com/note.m4a")!

    private func call(_ tools: DisplayTools, _ name: String, _ args: [String: Any]) async throws -> [String: Any] {
        try await XCTUnwrap(tools.toolSet.tools.first { $0.name == name }).perform(args)
    }
    private func json(_ text: String) throws -> [String: Any] {
        try XCTUnwrap(JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any])
    }

    func testTranscriptValidationAndActiveSpan() throws {
        let audio = DisplayAudio(url: url, transcript: [.init(start: 0, end: 1, text: "a"),
                                                        .init(start: 2, end: 3, text: "b")])
        try audio.validate()
        XCTAssertEqual(audio.activeSpan(at: 0), 0)
        XCTAssertNil(audio.activeSpan(at: 1.5))
        XCTAssertEqual(audio.activeSpan(at: 2), 1)
        XCTAssertNil(audio.activeSpan(at: 3))
        for spans: [DisplayAudio.Span] in [[.init(start: 1, end: 1, text: "a")], [.init(start: -1, end: 1, text: "a")],
                                           [.init(start: 0, end: 2, text: "a"), .init(start: 1, end: 3, text: "b")],
                                           [.init(start: 0, end: 3601, text: "a")], [.init(start: 0, end: 1, text: "")]] {
            XCTAssertThrowsError(try DisplayAudio(url: url, transcript: spans).validate())
        }
    }

    func testTranscriptLimitsFitThePlannersArguments() throws {
        func audio(_ count: Int, _ bytes: Int) -> DisplayAudio {
            DisplayAudio(url: url, transcript: (0..<count).map {
                .init(start: Double($0), end: Double($0) + 1, text: String(repeating: "x", count: bytes))
            })
        }
        try audio(DisplayAudio.maxSpans, DisplayAudio.maxTextBytes / DisplayAudio.maxSpans).validate()
        XCTAssertThrowsError(try audio(DisplayAudio.maxSpans + 1, 1).validate())
        XCTAssertThrowsError(try audio(3, 4096).validate())
    }

    func testAudioFilesGetTheWaveformWindowUnlessAKindSaysOtherwise() {
        XCTAssertEqual(DisplaySurfaceManager.content(for: url, kind: nil).kindName, "audio")
        XCTAssertEqual(DisplaySurfaceManager.content(for: url, kind: "movie").kindName, "movie")
    }

    func testToolsOpenSeekAndCloseOnlyTheirOwnWindows() async throws {
        let host = Host()
        let manager = DisplaySurfaceManager(host: host, policy: DisplayURLPolicy(allowedFolders: []))
        let tools = DisplayTools(surfaces: manager)
        // Whole 0 and 1 are numbers, not booleans.
        let shown = try await call(tools, "display.show_audio", try json(
            #"{"url":"https://example.com/note.m4a","transcript":[{"start":0,"end":1,"text":"Hello"}]}"#))
        let id = try XCTUnwrap(shown["id"] as? String)
        XCTAssertEqual(shown["kind"] as? String, "audio")

        let sought = try await call(tools, "display.seek_audio", ["id": id, "seconds": 1, "span": 0])
        XCTAssertEqual(sought["id"] as? String, id)
        XCTAssertEqual(host.windows[0].seeks, [1])
        XCTAssertEqual(host.windows[0].span, 0)
        let missing = try await call(tools, "display.seek_audio", ["id": id, "seconds": 1, "span": 1])
        XCTAssertEqual(missing["error"] as? String, "Denied")
        for bad in [#"{"seconds":true}"#, #"{"seconds":-1}"#, #"{"seconds":"1"}"#, #"{"seconds":1,"span":0.5}"#] {
            var args = try json(bad); args["id"] = id
            do { _ = try await call(tools, "display.seek_audio", args); XCTFail(bad) } catch {}
        }
        let foreign = try manager.open(.audio(DisplayAudio(url: url)))
        let denied = try await call(tools, "display.seek_audio", ["id": foreign.uuidString, "seconds": 1])
        XCTAssertEqual(denied["error"] as? String, "Denied")
        let local = try await call(tools, "display.show_audio", ["url": "file:///etc/note.wav"])
        XCTAssertEqual(local["error"] as? String, "Denied")
        XCTAssertEqual(host.windows.count, 2)

        _ = try await call(tools, "display.close", ["id": id])
        XCTAssertTrue(host.windows[0].closed)
        let stale = try await call(tools, "display.seek_audio", ["id": id, "seconds": 1])
        XCTAssertEqual(stale["error"] as? String, "Denied")
    }

    func testDisableEvictionAndUserChosenFileAdmission() throws {
        let host = Host()
        let folder = URL(fileURLWithPath: "/tmp/display-audio-tests", isDirectory: true)
        let manager = DisplaySurfaceManager(host: host, policy: DisplayURLPolicy(allowedFolders: []))
        let local = DisplayAudio(url: folder.appendingPathComponent("note.wav"))
        XCTAssertThrowsError(try manager.open(.audio(local)))
        manager.allowUserChosen(folder)
        _ = try manager.open(.audio(local))
        for _ in 0..<DisplaySurfaceManager.maxSurfaces { _ = try manager.open(.audio(DisplayAudio(url: url))) }
        XCTAssertTrue(host.windows[0].closed)
        manager.setEnabled(false)
        XCTAssertTrue(host.windows.allSatisfy(\.closed))
        XCTAssertThrowsError(try manager.seekAudio(UUID(), seconds: 1, span: nil))
        XCTAssertThrowsError(try manager.open(.audio(local)))
    }

    /// The router refuses a whole Computer registration that holds one name it does not know.
    func testRouterKnowsEveryDisplayTool() throws {
        var root = URL(fileURLWithPath: #filePath)
        for _ in 0..<5 { root.deleteLastPathComponent() }
        let planner = try String(contentsOf: root.appendingPathComponent("crates/coglet-llm/src/computer/capabilities.rs"),
                                 encoding: .utf8)
        for name in DisplayTools.toolNames { XCTAssertTrue(planner.contains("\"\(name)\","), name) }
    }
}
