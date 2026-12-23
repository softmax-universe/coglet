import SoftmaxCore
import XCTest
@testable import Softmax

@MainActor
final class MusicAccessTests: XCTestCase {
    private static let refusal = MacOSScriptResult(status: 1, output: "Not authorized to send Apple events. (-1743)", truncated: false)
    private static let playing = MacOSScriptResult(status: 0, output: "playing\u{1F}40\u{1F}Song\u{1F}Artist\u{1F}Album\n", truncated: false)

    func testARefusalIsRememberedUntilThePlayerAnswers() async {
        var result = Self.refusal
        let music = AppleScriptMusicController(running: { _ in true }, execute: { _, _ in result })
        XCTAssertTrue(music.refused.isEmpty)

        let refused = await music.run(.pause, on: .spotify, within: .seconds(1))
        XCTAssertEqual(refused, .notAllowed)
        XCTAssertEqual(music.refused, [.spotify])

        result = MacOSScriptResult(status: 1, output: "Not open (-600)", truncated: false)
        _ = await music.run(.pause, on: .spotify, within: .seconds(1))
        XCTAssertEqual(music.refused, [.spotify], "Another failure says nothing about permission")

        result = Self.playing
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
        XCTAssertEqual(MusicAccessRow.title([.spotify]), "macOS isn\u{2019}t letting Softmax control Spotify")
        XCTAssertEqual(MusicAccessRow.title([.music, .spotify]),
                       "macOS isn\u{2019}t letting Softmax control Spotify or Apple Music")
    }
}
