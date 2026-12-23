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

    /// Arguments for `MusicScript`. Only these fixed words and a checked number reach it.
    public var scriptArguments: [String] {
        switch self {
        case .nowPlaying: return ["now_playing"]
        case .play: return ["play"]
        case .pause: return ["pause"]
        case .next: return ["next"]
        case .previous: return ["previous"]
        case .setVolume(let level): return ["set_volume", String(level)]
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
    case failed
}

/// The one reviewed script. Everything variable arrives through argv and is compared as text.
public enum MusicScript {
    private static let separator: Character = "\u{1F}"
    private static let maxFieldCharacters = 200

    public static func source(for player: MusicPlayer) -> String {
        """
        on run argv
            set wanted to item 1 of argv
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
                end if
            end tell
            if wanted is not "now_playing" then delay 0.5
            set stateWord to "stopped"
            set volumeText to ""
            set trackTitle to ""
            set trackArtist to ""
            set trackAlbum to ""
            tell application id "\(player.bundleID)"
                if player state is playing then
                    set stateWord to "playing"
                else if player state is paused then
                    set stateWord to "paused"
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
        guard exitStatus == 0 else { return output.contains("(-1743)") ? .notAllowed : .failed }
        let fields = output.split(separator: separator, omittingEmptySubsequences: false).map(clean)
        guard fields.count == 5, let state = MusicStatus.State(rawValue: fields[0]) else { return .failed }
        return .status(MusicStatus(state: state, volume: Int(fields[1]),
                                   title: fields[2], artist: fields[3], album: fields[4]))
    }

    /// Whoever published the track wrote these words, so keep them short and on one line.
    private static func clean(_ field: Substring) -> String {
        let line = String(String.UnicodeScalarView(field.unicodeScalars.map {
            CharacterSet.controlCharacters.contains($0) || CharacterSet.newlines.contains($0) ? " " : $0
        }))
        return String(line.trimmingCharacters(in: .whitespaces).prefix(maxFieldCharacters))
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
        summary: "Ask what's playing, or to play, pause, skip or change the volume in Spotify and Apple Music. macOS asks for your permission the first time.",
        kinds: [.adapter])
    /// The router drops a tool call after 30 s. The first call to a player waits while macOS asks
    /// the person, so give it most of that, and share it out when both players are asked.
    static let wholeWait: Duration = .seconds(25)
    static let sharedWait: Duration = .seconds(8)
    private let controller: MusicControlling
    public init(controller: MusicControlling) { self.controller = controller }

    public nonisolated static func request(_ args: [String: Any]) throws -> (command: MusicCommand, player: MusicPlayer?) {
        guard Set(args.keys).isSubset(of: ["action", "volume", "player"]),
              let action = args["action"] as? String else { throw AgentToolArguments.Failure.invalid }
        let volume = try args["volume"].map(level)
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

    /// JSON numbers only: `true` is not a volume.
    private nonisolated static func level(_ raw: Any) throws -> Int {
        guard !(raw is String), let number = raw as? NSNumber, String(cString: number.objCType) != "c",
              (0...100).contains(number.doubleValue), number.doubleValue == number.doubleValue.rounded() else {
            throw AgentToolArguments.Failure.invalid
        }
        return number.intValue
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

    private func perform(_ command: MusicCommand, on asked: MusicPlayer?) async -> [String: Any] {
        let open = MusicPlayer.allCases.filter { controller.isRunning($0) && (asked == nil || asked == $0) }
        guard var target = open.first else {
            return ["error": "NotOpen", "note": "\(asked?.name ?? "No music app") is \(asked == nil ? "open" : "not open"). It can be opened with apps_launch first."]
        }
        // With both open, the one that is playing is the one the person hears.
        let limit = open.count > 1 ? Self.sharedWait : Self.wholeWait
        if open.count > 1 {
            for player in open {
                if case .status(let status) = await controller.run(.nowPlaying, on: player, within: limit), status.state == .playing {
                    target = player
                    break
                }
            }
        }
        return Self.answer(await controller.run(command, on: target, within: limit), from: target)
    }

    nonisolated static func answer(_ outcome: MusicOutcome, from player: MusicPlayer) -> [String: Any] {
        switch outcome {
        case .status(let status):
            var result: [String: Any] = ["player": player.name, "state": status.state.rawValue]
            if let volume = status.volume { result["volume"] = volume }
            for (key, value) in [("title", status.title), ("artist", status.artist), ("album", status.album)] where !value.isEmpty {
                result[key] = value
            }
            return result
        case .notAllowed:
            return ["error": "NotAllowed", "note": "macOS does not let Softmax control \(player.name). The person can allow it in System Settings, Privacy & Security, Automation."]
        case .noAnswer:
            return ["error": "NoAnswer", "note": "\(player.name) did not answer, so it is unknown whether this worked. macOS may be asking the person to allow Softmax to control it."]
        case .failed: return ["error": "Unavailable"]
        }
    }
}
