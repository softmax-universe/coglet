import XCTest
@testable import SoftmaxCore

@MainActor final class FakeMusicPlayers: MusicControlling {
    var open: [MusicPlayer: MusicStatus.State] = [:]
    var outcomes: [MusicPlayer: MusicOutcome] = [:]
    private(set) var ran: [String] = []
    private(set) var limits: [Duration] = []
    func isRunning(_ player: MusicPlayer) -> Bool { open[player] != nil }
    func run(_ command: MusicCommand, on player: MusicPlayer, within limit: Duration) async -> MusicOutcome {
        ran.append(command.scriptArguments.joined(separator: " ") + " on " + player.rawValue)
        limits.append(limit)
        return outcomes[player] ?? .status(MusicStatus(state: open[player] ?? .stopped, volume: 40,
                                              title: "Song on \(player.name)", artist: "Band", album: ""))
    }
}

@MainActor final class FakeSpotify: SpotifyFinding {
    var result: Result<SpotifyItem?, SpotifyFailure> = .success(nil)
    private(set) var asked: [String] = []
    func find(_ words: String, kind: SpotifyKind, within limit: Duration) async throws -> SpotifyItem? {
        asked.append("\(kind.rawValue) \(words)")
        return try result.get()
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
        let players = FakeMusicPlayers(), core = MusicControlCore(controller: players, spotify: FakeSpotify())
        let none = try await core.control(["action": "play"])
        XCTAssertEqual(none["error"] as? String, "NotOpen")
        players.open = [.music: .playing]
        let other = try await core.control(["action": "play", "player": "spotify"])
        XCTAssertEqual(other["error"] as? String, "NotOpen")
        XCTAssertTrue(players.ran.isEmpty)
    }

    func testTheOnlyOpenPlayerIsUsedWithoutAskingFirst() async throws {
        let players = FakeMusicPlayers(), core = MusicControlCore(controller: players, spotify: FakeSpotify())
        players.open = [.music: .paused]
        let result = try await core.control(["action": "set_volume", "volume": 40])
        XCTAssertEqual(players.ran, ["set_volume 40 on music"])
        XCTAssertEqual(players.limits, [MusicControlCore.wholeWait])
        XCTAssertEqual(result["player"] as? String, "music")
        XCTAssertEqual(result["state"] as? String, "paused")
        XCTAssertEqual(result["volume"] as? Int, 40)
        XCTAssertNil(result["untrusted_album"], "an empty field is left out")
    }

    func testWithBothOpenThePlayingOneIsUsedWithinTheRoutersLimit() async throws {
        let players = FakeMusicPlayers(), core = MusicControlCore(controller: players, spotify: FakeSpotify())
        players.open = [.spotify: .paused, .music: .playing]
        _ = try await core.control(["action": "pause"])
        XCTAssertEqual(players.ran, ["now_playing on spotify", "now_playing on music", "pause on music"])
        XCTAssertLessThan(players.limits.reduce(.zero, +), .seconds(30))
        let named = try await core.control(["action": "play", "player": "spotify"])
        XCTAssertEqual(players.ran.last, "play on spotify")
        XCTAssertEqual(named["player"] as? String, "spotify")
    }

    func testWithBothOpenARefusedPlayerDoesNotHideTheOther() async throws {
        let players = FakeMusicPlayers(), core = MusicControlCore(controller: players, spotify: FakeSpotify())
        players.open = [.spotify: .paused, .music: .paused]
        players.outcomes = [.spotify: .notAllowed]
        let played = try await core.control(["action": "play"])
        XCTAssertEqual(played["player"] as? String, "music")
        XCTAssertEqual(players.ran.last, "play on music")
        XCTAssertTrue(try XCTUnwrap(played["note"] as? String).hasPrefix("Spotify is also open"))
        // The one that answers is playing, so there is nothing to warn about.
        players.open = [.spotify: .paused, .music: .playing]
        let playing = try await core.nowPlaying([:])
        XCTAssertNil(playing["note"])
        // Neither answers: report why, and do not send the command blind.
        players.outcomes = [.spotify: .notAllowed, .music: .noAnswer]
        let neither = try await core.control(["action": "play"])
        XCTAssertEqual(neither["error"] as? String, "NotAllowed")
        XCTAssertEqual(players.ran.last, "now_playing on music")
    }

    func testAPendingPromptIsNotFollowedByASecondOne() async throws {
        let players = FakeMusicPlayers(), core = MusicControlCore(controller: players, spotify: FakeSpotify())
        players.open = [.spotify: .playing, .music: .paused]
        players.outcomes = [.spotify: .noAnswer]
        let result = try await core.control(["action": "next"])
        XCTAssertEqual(result["error"] as? String, "NoAnswer")
        XCTAssertTrue(try XCTUnwrap(result["note"] as? String).contains("nothing was done"))
        XCTAssertEqual(players.ran, ["now_playing on spotify"])
    }

    func testWithBothOpenNowPlayingAsksEachPlayerOnce() async throws {
        let players = FakeMusicPlayers(), core = MusicControlCore(controller: players, spotify: FakeSpotify())
        players.open = [.spotify: .stopped, .music: .paused]
        let result = try await core.nowPlaying([:])
        XCTAssertEqual(result["player"] as? String, "music")
        XCTAssertEqual(players.ran, ["now_playing on spotify", "now_playing on music"])
    }

    func testFailuresSayWhatThePersonCanDo() async throws {
        let players = FakeMusicPlayers(), core = MusicControlCore(controller: players, spotify: FakeSpotify())
        players.open = [.spotify: .playing]
        for (outcome, error) in [(MusicOutcome.notAllowed, "NotAllowed"), (.noAnswer, "NoAnswer"), (.notStarted, "NotStarted"), (.failed, "Unavailable")] {
            players.outcomes = [.spotify: outcome]
            let result = try await core.control(["action": "pause"])
            XCTAssertEqual(result["error"] as? String, error)
            XCTAssertNil(result["state"])
        }
    }

    func testPlayFindsByNameAndPlaysThatAddressInSpotify() async throws {
        let players = FakeMusicPlayers(), spotify = FakeSpotify()
        let core = MusicControlCore(controller: players, spotify: spotify)
        let address = try XCTUnwrap(SpotifyAddress("spotify:album:4aawyAB9vmqN3uQ7FjRGTy", kind: .album))
        spotify.result = .success(SpotifyItem(address: address, name: "Album", by: "Band"))
        let args = ["query": "album band", "kind": "album"]
        players.open = [.music: .playing]
        let closed = try await core.play(args)
        XCTAssertEqual(closed["error"] as? String, "NotOpen")
        XCTAssertTrue(spotify.asked.isEmpty, "nothing is looked up for a closed player")

        players.open = [.spotify: .playing, .music: .playing]
        let result = try await core.play(args)
        XCTAssertEqual(spotify.asked, ["album album band"])
        XCTAssertEqual(players.ran, ["play_item spotify:album:4aawyAB9vmqN3uQ7FjRGTy on spotify"])
        XCTAssertLessThanOrEqual(MusicControlCore.findWait + MusicControlCore.playWait, MusicControlCore.wholeWait)
        XCTAssertEqual(result["found"] as? [String: String], ["kind": "album", "untrusted_name": "Album", "untrusted_by": "Band"])
        XCTAssertEqual(result["state"] as? String, "playing")

        for bad: [String: Any] in [[:], ["query": "a"], ["kind": "track"], ["query": " ", "kind": "track"], ["query": "a", "kind": "show"],
                                   ["query": "a", "kind": "track", "uri": "x"], ["query": String(repeating: "a", count: 201), "kind": "track"]] {
            do { _ = try await core.play(bad); XCTFail("\(bad)") } catch {}
        }
    }

    func testPlayLeavesTheMusicAloneWhenNothingIsFound() async throws {
        let players = FakeMusicPlayers(), spotify = FakeSpotify()
        let core = MusicControlCore(controller: players, spotify: spotify)
        players.open = [.spotify: .playing]
        let cases: [(Result<SpotifyItem?, SpotifyFailure>, String)] = [
            (.success(nil), "NotFound"), (.failure(.signedOut), "SignedOut"), (.failure(.refused), "Refused"), (.failure(.unavailable), "Unavailable")]
        for (found, error) in cases {
            spotify.result = found
            let result = try await core.play(["query": "x", "kind": "track"])
            XCTAssertEqual(result["error"] as? String, error)
        }
        XCTAssertTrue(players.ran.isEmpty)
    }

    func testOnlySpotifysScriptCanPlayAnAddress() {
        XCTAssertTrue(MusicScript.source(for: .spotify).contains("play track wantedItem"))
        XCTAssertFalse(MusicScript.source(for: .music).contains("spotify"))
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
        XCTAssertEqual(MusicScript.outcome(exitStatus: 1, output: "execution error: Not started (1001)"), .notStarted)
        XCTAssertEqual(MusicScript.outcome(exitStatus: 1, output: "execution error: Spotify got an error: AppleEvent timed out. (-1712)"), .failed)
    }

    #if os(macOS)
    /// What osascript really prints, without involving a player.
    func testOsascriptPrintsWhatTheParserReads() throws {
        func run(_ source: String) throws -> MusicOutcome {
            let process = Process(), pipe = Pipe()
            process.executableURL = URL(fileURLWithPath: "/usr/bin/osascript")
            process.arguments = ["-e", source]
            process.environment = ["PATH": "/usr/bin:/bin", "HOME": NSHomeDirectory(), "LANG": "en_US.UTF-8"]
            process.standardOutput = pipe
            process.standardError = pipe
            try process.run()
            let text = String(decoding: pipe.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
            process.waitUntilExit()
            return MusicScript.outcome(exitStatus: UInt64(process.terminationStatus), output: text)
        }
        XCTAssertEqual(try run("""
            set gap to character id 31
            return "paused" & gap & "40" & gap & "Café 🎵" & gap & "Björk" & gap & ""
            """), .status(MusicStatus(state: .paused, volume: 40, title: "Café 🎵", artist: "Björk", album: "")))
        XCTAssertEqual(try run("error \"Not authorized\" number -1743"), .notAllowed)
        XCTAssertEqual(try run("error \"Not open\" number -600"), .failed)
    }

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
