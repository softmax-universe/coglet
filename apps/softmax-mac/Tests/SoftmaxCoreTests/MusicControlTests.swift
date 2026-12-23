import XCTest
@testable import SoftmaxCore

@MainActor final class FakeMusicPlayers: MusicControlling {
    var open: [MusicPlayer: MusicStatus.State] = [:]
    var outcome: MusicOutcome?
    private(set) var ran: [String] = []
    private(set) var limits: [Duration] = []
    func isRunning(_ player: MusicPlayer) -> Bool { open[player] != nil }
    func run(_ command: MusicCommand, on player: MusicPlayer, within limit: Duration) async -> MusicOutcome {
        ran.append(command.scriptArguments.joined(separator: " ") + " on " + player.rawValue)
        limits.append(limit)
        return outcome ?? .status(MusicStatus(state: open[player] ?? .stopped, volume: 40,
                                              title: "Song on \(player.name)", artist: "Band", album: ""))
    }
}

@MainActor final class MusicControlTests: XCTestCase {
    private func denied(_ args: [String: Any], file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertThrowsError(try MusicControlCore.request(args), "\(args)", file: file, line: line)
    }

    func testRequestAcceptsOnlyKnownActionsAndCheckedVolumes() throws {
        XCTAssertEqual(try MusicControlCore.request(["action": "next"]).command, .next)
        XCTAssertEqual(try MusicControlCore.request(["action": "set_volume", "volume": 0]).command, .setVolume(0))
        let named = try MusicControlCore.request(["action": "pause", "player": "music"])
        XCTAssertEqual(named.command, .pause)
        XCTAssertEqual(named.player, .music)
        // As the bridge delivers them.
        let json = try XCTUnwrap(try JSONSerialization.jsonObject(
            with: Data(#"{"good":{"action":"set_volume","volume":100},"bool":{"action":"set_volume","volume":true}}"#.utf8)) as? [String: [String: Any]])
        XCTAssertEqual(try MusicControlCore.request(try XCTUnwrap(json["good"])).command, .setVolume(100))
        denied(try XCTUnwrap(json["bool"]))
        for bad: [String: Any] in [
            [:], ["action": "eject"], ["action": 1], ["action": "set_volume"], ["action": "play", "volume": 10],
            ["action": "set_volume", "volume": 101], ["action": "set_volume", "volume": -1],
            ["action": "set_volume", "volume": 10.5], ["action": "set_volume", "volume": "10"],
            ["action": "play", "player": "com.apple.finder"], ["action": "play", "script": "beep"]
        ] { denied(bad) }
    }

    func testAPlayerThatIsNotOpenIsNeverAsked() async throws {
        let players = FakeMusicPlayers(), core = MusicControlCore(controller: players)
        let none = try await core.control(["action": "play"])
        XCTAssertEqual(none["error"] as? String, "NotOpen")
        players.open = [.music: .playing]
        let other = try await core.control(["action": "play", "player": "spotify"])
        XCTAssertEqual(other["error"] as? String, "NotOpen")
        XCTAssertTrue(players.ran.isEmpty)
    }

    func testTheOnlyOpenPlayerIsUsedWithoutAskingFirst() async throws {
        let players = FakeMusicPlayers(), core = MusicControlCore(controller: players)
        players.open = [.music: .paused]
        let result = try await core.control(["action": "set_volume", "volume": 40])
        XCTAssertEqual(players.ran, ["set_volume 40 on music"])
        XCTAssertEqual(players.limits, [MusicControlCore.wholeWait])
        XCTAssertEqual(result["player"] as? String, "Apple Music")
        XCTAssertEqual(result["state"] as? String, "paused")
        XCTAssertEqual(result["volume"] as? Int, 40)
        XCTAssertNil(result["album"], "an empty field is left out")
    }

    func testWithBothOpenThePlayingOneIsUsedWithinTheRoutersLimit() async throws {
        let players = FakeMusicPlayers(), core = MusicControlCore(controller: players)
        players.open = [.spotify: .paused, .music: .playing]
        _ = try await core.control(["action": "pause"])
        XCTAssertEqual(players.ran, ["now_playing on spotify", "now_playing on music", "pause on music"])
        XCTAssertLessThan(players.limits.reduce(.zero, +), .seconds(30))
        let named = try await core.control(["action": "play", "player": "spotify"])
        XCTAssertEqual(players.ran.last, "play on spotify")
        XCTAssertEqual(named["player"] as? String, "Spotify")
    }

    func testFailuresSayWhatThePersonCanDo() async throws {
        let players = FakeMusicPlayers(), core = MusicControlCore(controller: players)
        players.open = [.spotify: .playing]
        for (outcome, error) in [(MusicOutcome.notAllowed, "NotAllowed"), (.noAnswer, "NoAnswer"), (.failed, "Unavailable")] {
            players.outcome = outcome
            let result = try await core.control(["action": "pause"])
            XCTAssertEqual(result["error"] as? String, error)
            XCTAssertNil(result["state"])
        }
    }

    func testScriptOutputIsParsedAndCleaned() {
        let gap = "\u{1F}"
        XCTAssertEqual(MusicScript.outcome(exitStatus: 0, output: ["playing", "55", "A\nB", "C", "D\n"].joined(separator: gap)),
                       .status(MusicStatus(state: .playing, volume: 55, title: "A B", artist: "C", album: "D")))
        XCTAssertEqual(MusicScript.outcome(exitStatus: 0, output: ["stopped", "", "", "", "\n"].joined(separator: gap)),
                       .status(MusicStatus(state: .stopped, volume: nil, title: "", artist: "", album: "")))
        let long = MusicScript.outcome(exitStatus: 0, output: ["paused", "1", String(repeating: "x", count: 900), "", ""].joined(separator: gap))
        guard case .status(let status) = long else { return XCTFail("\(long)") }
        XCTAssertEqual(status.title.count, 200)
        XCTAssertEqual(MusicScript.outcome(exitStatus: 0, output: "surprise"), .failed)
        XCTAssertEqual(MusicScript.outcome(exitStatus: 1, output: "execution error: Not authorized to send Apple events to Spotify. (-1743)"), .notAllowed)
        XCTAssertEqual(MusicScript.outcome(exitStatus: 1, output: "execution error: Spotify got an error: AppleEvent timed out. (-1712)"), .failed)
    }

    #if os(macOS)
    /// Compiling reads the player's dictionary and sends it nothing.
    func testScriptCompilesAgainstTheInstalledPlayers() throws {
        for player in MusicPlayer.allCases {
            let app = player == .music ? "/System/Applications/Music.app" : "/Applications/Spotify.app"
            guard FileManager.default.fileExists(atPath: app) else { continue }
            let output = FileManager.default.temporaryDirectory.appendingPathComponent("music-\(UUID().uuidString).scpt")
            defer { try? FileManager.default.removeItem(at: output) }
            let process = Process(), errors = Pipe()
            process.executableURL = URL(fileURLWithPath: "/usr/bin/osacompile")
            process.arguments = ["-o", output.path, "-e", MusicScript.source(for: player)]
            process.standardError = errors
            try process.run()
            let text = String(decoding: errors.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
            process.waitUntilExit()
            XCTAssertEqual(process.terminationStatus, 0, "\(player.name): \(text)")
        }
    }
    #endif
}
