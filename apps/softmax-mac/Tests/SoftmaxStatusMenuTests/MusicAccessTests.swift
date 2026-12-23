import AppKit
import SoftmaxAppSurface
import SoftmaxCore
import SwiftUI
import XCTest
@testable import Softmax

@MainActor
private final class ScriptAnswer {
    var result: MacOSScriptResult
    init(_ result: MacOSScriptResult) { self.result = result }
}

@MainActor
final class MusicAccessTests: XCTestCase {
    private static let refusal = MacOSScriptResult(status: 1, output: "Not authorized to send Apple events. (-1743)", truncated: false)
    private static let playing = MacOSScriptResult(status: 0, output: "playing\u{1F}40\u{1F}Song\u{1F}Artist\u{1F}Album\n", truncated: false)

    func testARefusalIsRememberedUntilThePlayerAnswers() async {
        let answer = ScriptAnswer(Self.refusal)
        let music = AppleScriptMusicController(running: { _ in true }, execute: { _, _ in answer.result })
        XCTAssertTrue(music.refused.isEmpty)

        let refused = await music.run(.pause, on: .spotify, within: .seconds(1))
        XCTAssertEqual(refused, .notAllowed)
        XCTAssertEqual(music.refused, [.spotify])

        answer.result = MacOSScriptResult(status: 1, output: "Not open (-600)", truncated: false)
        _ = await music.run(.pause, on: .spotify, within: .seconds(1))
        XCTAssertEqual(music.refused, [.spotify], "Another failure says nothing about permission")

        answer.result = Self.playing
        _ = await music.run(.nowPlaying, on: .music, within: .seconds(1))
        XCTAssertEqual(music.refused, [.spotify], "One player's answer says nothing about the other")
        _ = await music.run(.nowPlaying, on: .spotify, within: .seconds(1))
        XCTAssertTrue(music.refused.isEmpty)
    }

    func testAClosedPlayerIsNeverAsked() async {
        var asked = false
        let music = AppleScriptMusicController(running: { _ in false }, execute: { _, _ in
            asked = true
            return Self.refusal
        })
        let outcome = await music.run(.play, on: .spotify, within: .seconds(1))
        XCTAssertEqual(outcome, .failed)
        XCTAssertFalse(asked)
        XCTAssertTrue(music.refused.isEmpty)
    }

    func testTheRowNamesThePlayersMacOSRefused() {
        XCTAssertEqual(MusicAccessRow.title([.spotify]), "macOS refused to let Softmax control Spotify")
        XCTAssertEqual(MusicAccessRow.title([.music, .spotify]),
                       "macOS refused to let Softmax control Spotify or Apple Music")
    }

    func testTheRowAppearsAndGoesAwayWithTheRefusal() async {
        let answer = ScriptAnswer(Self.refusal)
        let music = AppleScriptMusicController(running: { _ in true }, execute: { _, _ in answer.result })
        let registry = ControlRegistry(revision: 0, interactionAllowed: { _ in true }) { _ in "plugins" }
        let hosted = NSHostingView(rootView: VStack {
            Text("Music")
            MusicAccessRow(music: music, registry: registry, failure: { XCTFail("Registration failed: \($0)") }, openAutomation: {})
        }.frame(width: 700))
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 700, height: 300),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = hosted
        window.orderBack(nil)
        defer { window.contentView = nil; window.close() }
        func waitFor(_ condition: () -> Bool) async -> Bool {
            for _ in 0..<100 where !condition() { try? await Task.sleep(for: .milliseconds(20)) }
            return condition()
        }
        let empty = hosted.fittingSize.height
        XCTAssertGreaterThan(empty, 0)

        _ = await music.run(.play, on: .spotify, within: .seconds(1))
        let shown = await waitFor { hosted.fittingSize.height > empty }
        XCTAssertTrue(shown, "A refusal shows the row")
        let registered = await waitFor { !registry.registrationInventory().isEmpty }
        XCTAssertTrue(registered, "The row's button registers")
        XCTAssertEqual(registry.registrationInventory().map(\.id), ["settings.plugins.music-control.automation"])

        answer.result = Self.playing
        _ = await music.run(.nowPlaying, on: .spotify, within: .seconds(1))
        let hidden = await waitFor { hosted.fittingSize.height == empty }
        XCTAssertTrue(hidden, "An answer hides the row")
    }
}
