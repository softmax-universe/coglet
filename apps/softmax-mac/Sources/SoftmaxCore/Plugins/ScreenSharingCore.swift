import Foundation

/// Seam over the system: opens a `vnc://` URL in the built-in Screen Sharing app.
/// AppKit lives only in the app target.
@MainActor public protocol ScreenSharingOpening: AnyObject {
    /// Opens `url` (always `vnc://<host>`). Returns false if the system could not open it.
    func open(_ url: URL) async -> Bool
}

/// Voice command plugin `voice.screen-sharing`: "connect to Mac Mini One", "screen share
/// the MacBook". Opens macOS Screen Sharing (`vnc://<host>`) to a computer the user saved in
/// Settings -> Plugins. Deterministic and conservative; anything unrecognised goes to the hub.
/// Auth, Keychain credentials and High Performance mode are Screen Sharing.app's job:
/// Softmax implements no VNC client and stores no passwords.
@MainActor public final class ScreenSharingCore: VoiceCommandPlugin {
    public nonisolated static let pluginID = "voice.screen-sharing"
    public nonisolated static let descriptor = PluginDescriptor(
        id: ScreenSharingCore.pluginID, name: "Screen sharing",
        summary: "Say \"connect to Mac Mini One\" to open macOS Screen Sharing to a computer saved here.",
        kinds: [.voiceCommand, .adapter])
    public var descriptor: PluginDescriptor { Self.descriptor }

    /// Leading phrases, longest first. Matched on normalized words.
    static let verbs: [[String]] = [
        ["open", "screen", "sharing", "to"], ["share", "screen", "with"], ["screen", "share", "with"],
        ["screen", "share", "to"], ["remote", "into"], ["connect", "to"], ["screen", "share"]
    ]
    private static let filler: Set<String> = ["please", "now", "thanks", "the", "my", "computer"]
    private static let maxWords = 8

    private let opener: ScreenSharingOpening
    private let store: RemoteComputerStore
    private let matcher = RemoteComputerMatcher()

    public init(opener: ScreenSharingOpening, store: RemoteComputerStore = RemoteComputerStore()) {
        self.opener = opener; self.store = store
    }

    public func activate() {}
    public func deactivate() {}

    /// Target words after a screen-sharing verb, or nil for anything else.
    static func target(of utterance: String) -> [String]? {
        var words = VoiceCommandPrefilter.words(utterance)
        guard !words.isEmpty, words.count <= maxWords else { return nil }
        if words.first == "please" { words.removeFirst() }
        var rest: [String]?
        for verb in verbs where words.count > verb.count && Array(words.prefix(verb.count)) == verb {
            rest = Array(words.dropFirst(verb.count)); break
        }
        guard var target = rest else { return nil }
        while let last = target.last, filler.contains(last) { target.removeLast() }
        while let first = target.first, filler.contains(first) { target.removeFirst() }
        return target.isEmpty ? nil : target
    }

    /// Matches only a short utterance that starts with a screen-sharing verb and whose target
    /// names a saved computer. Two equally good computers are reported (not opened) so the
    /// user is asked which one; unknown names fall through to the hub.
    public func match(_ utterance: String) -> VoiceCommandMatch? {
        guard let target = Self.target(of: utterance) else { return nil }
        switch matcher.resolve(target, in: store.load()) {
        case .computer(let computer): return VoiceCommandMatch(pluginID: descriptor.id, payload: "computer\u{1F}" + computer.id)
        case .ambiguous(let computers):
            return VoiceCommandMatch(pluginID: descriptor.id,
                                     payload: "ambiguous\u{1F}" + computers.map(\.name).joined(separator: "\u{1F}"))
        case .notFound: return nil
        }
    }

    public func perform(_ match: VoiceCommandMatch) async -> VoiceCommandResult {
        let parts = match.payload.components(separatedBy: "\u{1F}")
        guard let kind = parts.first else { return .init(reply: "I couldn't do that.", succeeded: false) }
        if kind == "ambiguous" {
            let names = Array(parts.dropFirst())
            let list = names.count == 2 ? "\(names[0]) and \(names[1])"
                : names.dropLast().joined(separator: ", ") + ", and " + (names.last ?? "")
            return .init(reply: "I found \(list) \u{2014} which one?", succeeded: false)
        }
        // Re-resolve from the saved list by id so only a saved, validated host is ever opened.
        guard kind == "computer", parts.count == 2,
              let computer = store.load().first(where: { $0.id == parts[1] }),
              let url = RemoteComputerHost.vncURL(computer.host) else {
            return .init(reply: "I couldn't find that computer.", succeeded: false)
        }
        if await opener.open(url) { return .init(reply: "Connecting to \(computer.name)", succeeded: true) }
        return .init(reply: "I couldn't connect to \(computer.name).", succeeded: false)
    }
}

/// The `screen_share.connect` agent tool: saved computers only.
extension ScreenSharingCore {
    public nonisolated static let connectTool = "screen_share.connect"

    static func toolSet(opener: @escaping () -> ScreenSharingOpening, computers: RemoteComputerStore) -> PluginToolSet {
        PluginToolSet(pluginID: pluginID, tools: [
            PluginTool(
                name: connectTool, description: "Open Screen Sharing to a saved remote computer by name.",
                properties: ["computer": PluginTool.string(AgentToolArguments.maxNameBytes)], required: ["computer"],
                perform: { await Self.connect(try AgentToolArguments.name($0, key: "computer"), saved: computers.load(), with: opener()) })
        ])
    }

    private static func connect(_ name: String, saved: [RemoteComputer], with opener: ScreenSharingOpening) async -> [String: Any] {
        switch RemoteComputerMatcher().resolve(RemoteComputerMatcher.tokens(name), in: saved) {
        case .notFound: return ["error": "Unknown", "known": saved.map(\.name)]
        case .ambiguous(let found): return ["error": "Ambiguous", "candidates": found.map(\.name)]
        case .computer(let computer):
            guard let url = RemoteComputerHost.vncURL(computer.host) else { return ["error": "Denied"] }
            return await opener.open(url) ? ["connected_to": computer.name] : ["error": "Unavailable"]
        }
    }
}
