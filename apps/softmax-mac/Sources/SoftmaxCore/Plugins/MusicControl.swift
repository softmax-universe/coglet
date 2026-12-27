import Foundation

/// A music app that Softmax can control. The model picks from these names and never
/// supplies a bundle ID or a script.
public enum MusicPlayer: String, CaseIterable, Sendable {
    case spotify, music
    public var bundleID: String { self == .spotify ? "com.spotify.client" : "com.apple.Music" }
    public var name: String { self == .spotify ? "Spotify" : "Apple Music" }
}

public enum MusicCommand: Equatable, Sendable {
    case nowPlaying, play, pause, next, previous
    case setVolume(Int)
    /// Spotify only.
    case playItem(SpotifyAddress)

    /// Arguments for `MusicScript`. Only these fixed words, a checked number and a checked address reach it.
    public var scriptArguments: [String] {
        switch self {
        case .nowPlaying: return ["now_playing"]
        case .play: return ["play"]
        case .pause: return ["pause"]
        case .next: return ["next"]
        case .previous: return ["previous"]
        case .setVolume(let level): return ["set_volume", String(level)]
        case .playItem(let address): return ["play_item", address.text]
        }
    }
}

public struct MusicStatus: Equatable, Sendable {
    public enum State: String, Sendable { case playing, paused, stopped }
    public let state: State
    public let volume: Int?
    public let title: String
    public let artist: String
    public let album: String
}

public enum MusicOutcome: Equatable, Sendable {
    case status(MusicStatus)
    /// macOS has a recorded No for this player.
    case notAllowed
    /// No answer in time, most often because macOS is still asking the person.
    case noAnswer
    /// Spotify took the address but did not play it.
    case notStarted
    case failed
}

/// The one reviewed script. Everything variable arrives through argv and is compared as text.
public enum MusicScript {
    private static let separator: Character = "\u{1F}"

    /// Only Spotify's dictionary has these words. The old track can stay current for a moment, so
    /// this waits, up to 3.5 seconds, until another one plays or the same one starts over.
    private static let playItem = """
                else if wanted is "play_item" then
                    set wantedItem to item 2 of argv
                    set trackBefore to ""
                    try
                        set trackBefore to spotify url of current track
                    end try
                    set itemStarted to false
                    play track wantedItem
                    repeat 14 times
                        delay 0.25
                        try
                            if player state is playing then
                                set trackNow to spotify url of current track
                                if trackNow is wantedItem or trackNow is not trackBefore or player position < 4 then
                                    set itemStarted to true
                                    exit repeat
                                end if
                            end if
                        end try
                    end repeat
                    if not itemStarted then error "Not started" number 1001

        """

    public static func source(for player: MusicPlayer) -> String {
        """
        on run argv
            set wanted to item 1 of argv
            if application id "\(player.bundleID)" is not running then error "Not open" number -600
            tell application id "\(player.bundleID)"
                if wanted is "play" then
                    play
                else if wanted is "pause" then
                    pause
                else if wanted is "next" then
                    next track
                else if wanted is "previous" then
                    previous track
                else if wanted is "set_volume" then
                    set sound volume to ((item 2 of argv) as integer)
        \(player == .spotify ? playItem : "")        end if
            end tell
            if wanted is not "now_playing" then delay 0.5
            set stateWord to "stopped"
            set volumeText to ""
            set trackTitle to ""
            set trackArtist to ""
            set trackAlbum to ""
            if application id "\(player.bundleID)" is not running then error "Not open" number -600
            tell application id "\(player.bundleID)"
                if player state is paused then
                    set stateWord to "paused"
                else if player state is not stopped then
                    set stateWord to "playing"
                end if
                try
                    set volumeText to (sound volume) as text
                end try
                try
                    set trackTitle to name of current track
                    set trackArtist to artist of current track
                    set trackAlbum to album of current track
                end try
            end tell
            set gap to character id 31
            return stateWord & gap & volumeText & gap & trackTitle & gap & trackArtist & gap & trackAlbum
        end run
        """
    }

    /// Reads what the script printed. `errAEEventNotPermitted` is -1743.
    public static func outcome(exitStatus: UInt64, output: String) -> MusicOutcome {
        guard exitStatus == 0 else { return output.contains("(-1743)") ? .notAllowed : output.contains("(1001)") ? .notStarted : .failed }
        let fields = output.split(separator: separator, omittingEmptySubsequences: false).map { UntrustedText.line(String($0)) }
        guard fields.count == 5, let state = MusicStatus.State(rawValue: fields[0]) else { return .failed }
        return .status(MusicStatus(state: state, volume: Int(fields[1]),
                                   title: fields[2], artist: fields[3], album: fields[4]))
    }
}

/// Seam over the system. AppKit and the script process live only in the app target.
@MainActor public protocol MusicControlling: AnyObject {
    func isRunning(_ player: MusicPlayer) -> Bool
    func run(_ command: MusicCommand, on player: MusicPlayer, within limit: Duration) async -> MusicOutcome
}

/// The `music.*` agent tools. A player that is not open is never started or asked.
@MainActor public final class MusicControlCore {
    public nonisolated static let pluginID = "music-control"
    public nonisolated static let descriptor = PluginDescriptor(
        id: MusicControlCore.pluginID, name: "Music",
        summary: "Ask what's playing, or to play, pause, skip or change the volume in Spotify and Apple Music. Sign in to Spotify to ask for music by name. macOS asks for your permission the first time.",
        kinds: [.adapter])
    /// The hub gives up 30 s after it queues a call, and calls run one at a time. A call that waits
    /// while macOS asks the person must leave room for the next one, so it stops well before that.
    static let wholeWait: Duration = .seconds(12)
    static let sharedWait: Duration = .seconds(4)
    /// Together no longer than `wholeWait`.
    static let findWait: Duration = .seconds(6)
    static let playWait: Duration = .seconds(6)
    private let controller: MusicControlling
    private let spotify: SpotifyFinding
    public init(controller: MusicControlling, spotify: SpotifyFinding) { self.controller = controller; self.spotify = spotify }

    public nonisolated static func request(_ args: [String: Any]) throws -> (command: MusicCommand, player: MusicPlayer?) {
        guard Set(args.keys).isSubset(of: ["action", "volume", "player"]),
              let action = args["action"] as? String else { throw AgentToolArguments.Failure.invalid }
        let volume = try args["volume"].map { try AgentToolArguments.integer($0, in: 0...100) }
        guard (volume != nil) == (action == "set_volume") else { throw AgentToolArguments.Failure.invalid }
        let command: MusicCommand
        switch action {
        case "play": command = .play
        case "pause": command = .pause
        case "next": command = .next
        case "previous": command = .previous
        case "set_volume": command = .setVolume(volume ?? 0)
        default: throw AgentToolArguments.Failure.invalid
        }
        return (command, try player(args["player"]))
    }

    private nonisolated static func player(_ raw: Any?) throws -> MusicPlayer? {
        guard let raw else { return nil }
        guard let name = raw as? String, let player = MusicPlayer(rawValue: name) else { throw AgentToolArguments.Failure.invalid }
        return player
    }

    public func nowPlaying(_ args: [String: Any]) async throws -> [String: Any] {
        guard Set(args.keys).isSubset(of: ["player"]) else { throw AgentToolArguments.Failure.invalid }
        return await perform(.nowPlaying, on: try Self.player(args["player"]))
    }

    public func control(_ args: [String: Any]) async throws -> [String: Any] {
        let request = try Self.request(args)
        return await perform(request.command, on: request.player)
    }

    /// Finds something by name in Spotify and plays it.
    public func play(_ args: [String: Any]) async throws -> [String: Any] {
        let values = try AgentToolArguments.strings(args, required: ["query": AgentToolArguments.maxNameBytes, "kind": 16])
        guard let words = values["query"], let kind = SpotifyKind(rawValue: values["kind"] ?? "") else { throw AgentToolArguments.Failure.invalid }
        guard controller.isRunning(.spotify) else {
            return ["error": "NotOpen", "note": "Spotify is not open. Open it first, then try this once more."]
        }
        let found: SpotifyItem?
        do { found = try await spotify.find(words, kind: kind, within: Self.findWait) }
        catch SpotifyFailure.signedOut {
            return ["error": "SignedOut", "note": "Softmax is not signed in to Spotify, so it cannot look music up by name. The person can sign in under Music on the Plugins page in Softmax Settings."]
        } catch SpotifyFailure.refused {
            return ["error": "Refused", "note": "Spotify refused the lookup. Signing in again under Music on the Plugins page in Softmax Settings may help."]
        } catch { return ["error": "Unavailable", "note": "Spotify's search did not answer. Nothing was changed."] }
        guard let found else { return ["error": "NotFound", "note": "Spotify has no \(kind.rawValue) that matches. Nothing was changed."] }
        var result = Self.answer(await controller.run(.playItem(found.address), on: .spotify, within: Self.playWait), from: .spotify)
        result["found"] = ["kind": kind.rawValue, "untrusted_name": found.name, "untrusted_by": found.by]
        return result
    }

    private func perform(_ command: MusicCommand, on asked: MusicPlayer?) async -> [String: Any] {
        let open = MusicPlayer.allCases.filter { controller.isRunning($0) && (asked == nil || asked == $0) }
        guard let first = open.first else {
            return ["error": "NotOpen", "note": "\(asked?.name ?? "No music app") is \(asked == nil ? "open" : "not open"). It has to be opened first."]
        }
        guard open.count > 1 else {
            return Self.answer(await controller.run(command, on: first, within: Self.wholeWait), from: first)
        }
        // With both open, the one that is playing is the one the person hears. Otherwise take one
        // that answers: a player the person refused must not hide the other.
        var best: (player: MusicPlayer, outcome: MusicOutcome, rank: Int)?
        var unreachable: [String] = []
        for player in open {
            let outcome = await controller.run(.nowPlaying, on: player, within: Self.sharedWait)
            let rank = Self.rank(outcome)
            if rank > (best?.rank ?? -1) { best = (player, outcome, rank) }
            if rank == 0 { unreachable.append(player.name) }
            // No answer usually means macOS is asking about this player. Don't raise a second prompt.
            if rank == Self.playingRank || outcome == .noAnswer { break }
        }
        guard let best else { return ["error": "Unavailable"] }
        guard best.rank > 0 else { return Self.answer(best.outcome, from: best.player, sent: false) }
        let outcome = command == .nowPlaying ? best.outcome
            : await controller.run(command, on: best.player, within: Self.sharedWait)
        var result = Self.answer(outcome, from: best.player)
        // Never let "paused" hide a player that may still be making the sound.
        if best.rank < Self.playingRank, result["error"] == nil, !unreachable.isEmpty {
            result["note"] = "\(unreachable.joined(separator: " and ")) is also open but could not be reached, and may be the one playing. Tell the person."
        }
        return result
    }

    private nonisolated static let playingRank = 3
    private nonisolated static func rank(_ outcome: MusicOutcome) -> Int {
        guard case .status(let status) = outcome else { return 0 }
        switch status.state {
        case .playing: return playingRank
        case .paused: return 2
        case .stopped: return 1
        }
    }

    nonisolated static func answer(_ outcome: MusicOutcome, from player: MusicPlayer, sent: Bool = true) -> [String: Any] {
        switch outcome {
        case .status(let status):
            var result: [String: Any] = ["player": player.rawValue, "state": status.state.rawValue]
            if let volume = status.volume { result["volume"] = volume }
            for (key, value) in [("untrusted_title", status.title), ("untrusted_artist", status.artist), ("untrusted_album", status.album)] where !value.isEmpty {
                result[key] = value
            }
            return result
        case .notAllowed:
            return ["error": "NotAllowed", "note": "macOS does not let Softmax control \(player.name). The person can allow it in System Settings, Privacy & Security, Automation. The Plugins page in Softmax Settings has a button that opens it."]
        case .noAnswer:
            return ["error": "NoAnswer", "note": "\(player.name) did not answer, so \(sent ? "it is unknown whether this worked" : "nothing was done"). macOS may be asking the person to allow Softmax to control it."]
        case .notStarted:
            return ["error": "NotStarted", "note": "\(player.name) has not started it yet. It may be slow or offline, or not have this in the person's country."]
        case .failed: return ["error": "Unavailable"]
        }
    }
}

/// The `music.*` tools as the planner is offered them.
extension MusicControlCore {
    public nonisolated static let nowPlayingTool = "music.now_playing"
    public nonisolated static let controlTool = "music.control"
    public nonisolated static let playTool = "music.play"
    nonisolated static let toolNames = [nowPlayingTool, controlTool, playTool]

    var toolSet: PluginToolSet {
        let player: [String: Any] = ["type": "string", "enum": MusicPlayer.allCases.map(\.rawValue)]
        return PluginToolSet(pluginID: Self.pluginID, tools: [
            PluginTool(
                name: Self.nowPlayingTool,
                description: "What Spotify or Apple Music is playing, and its volume. Leave player out unless the person names one. Not for sound in a Chrome tab.",
                properties: ["player": player],
                perform: { try await self.nowPlaying($0) }),
            PluginTool(
                name: Self.controlTool,
                description: "Resume, pause, skip or set the volume (0-100) in Spotify or Apple Music, whichever is open. For a song, album, artist or playlist by name use music_play. Leave player out unless the person names one. Not for sound in a Chrome tab.",
                properties: ["action": ["type": "string", "enum": ["play", "pause", "next", "previous", "set_volume"]] as [String: Any],
                             "volume": ["type": "integer", "minimum": 0, "maximum": 100,
                                        "description": "Only with set_volume, where it is required."] as [String: Any],
                             "player": player],
                required: ["action"],
                perform: { try await self.control($0) }),
            PluginTool(
                name: Self.playTool,
                description: "Find a song, album, artist or playlist by name in Spotify and play the best match, which it returns. Only when the person asks for that music. It looks through the person's own playlists first. Say what is playing. If found is not what they asked for, say so.",
                properties: ["query": ["type": "string", "maxLength": AgentToolArguments.maxNameBytes,
                                       "description": "Just the name, with the artist for a song or album when known, for example \"Karma Police Radiohead\"."] as [String: Any],
                             "kind": ["type": "string", "enum": SpotifyKind.allCases.map(\.rawValue)] as [String: Any]],
                required: ["query", "kind"],
                perform: { try await self.play($0) })
        ])
    }
}
