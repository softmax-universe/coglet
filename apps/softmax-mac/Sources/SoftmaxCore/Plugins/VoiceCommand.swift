import Foundation

/// A transcript a voice-command plugin recognised. `payload` is plugin-defined and
/// opaque to the router; `confirmation` is the short local reply to show.
public struct VoiceCommandMatch: Equatable, Sendable {
    public let pluginID: String
    public let payload: String
    public init(pluginID: String, payload: String) { self.pluginID = pluginID; self.payload = payload }
}

/// What performing a match produced. Replies are local messages, never hub turns.
public struct VoiceCommandResult: Equatable, Sendable {
    public let reply: String
    public let succeeded: Bool
    public init(reply: String, succeeded: Bool) { self.reply = reply; self.succeeded = succeeded }
}

/// A `.voiceCommand` plugin: a deterministic local intent matched on the transcript
/// before hub delivery. `match` must be cheap, pure and conservative; returning nil
/// sends the turn to the hub unchanged.
@MainActor public protocol VoiceCommandPlugin: SoftmaxPlugin {
    func match(_ utterance: String) -> VoiceCommandMatch?
    func perform(_ match: VoiceCommandMatch) async -> VoiceCommandResult
}

/// Cheap prefilter shared by command plugins so ordinary turns cost nothing.
public enum VoiceCommandPrefilter {
    public static let maxWords = 8
    /// Leading verbs, longest first so "switch to" wins over a bare "switch".
    public static let verbs = ["switch to", "launch", "start", "open", "run"]
    private static let verbWords = verbs.map { $0.split(separator: " ").map(String.init) }
    /// Politeness words that may trail or lead a command without changing its meaning.
    private static let filler: Set<String> = ["please", "now", "up", "the", "app", "application", "thanks"]

    /// Lowercased alphanumeric words; punctuation and symbols separate words.
    public static func words(_ text: String) -> [String] {
        var result: [String] = []
        var current = ""
        for scalar in text.lowercased().unicodeScalars {
            if CharacterSet.alphanumerics.contains(scalar) { current.unicodeScalars.append(scalar) }
            else if scalar == "'" || scalar == "\u{2019}" { continue }
            else if !current.isEmpty { result.append(current); current = "" }
        }
        if !current.isEmpty { result.append(current) }
        return result
    }

    /// For `<verb> <target...>` utterances returns the target words (filler removed),
    /// or nil when the utterance is too long, has no leading verb, or has no target.
    public static func target(of utterance: String) -> [String]? {
        ShortCommandTarget.target(of: utterance, verbs: verbWords, filler: filler)
    }
}

/// Shared short-command syntax; each plugin keeps its own ordered verbs and fillers.
internal enum ShortCommandTarget {
    static func target(of utterance: String, verbs: [[String]], filler: Set<String>) -> [String]? {
        var words = VoiceCommandPrefilter.words(utterance)
        guard !words.isEmpty, words.count <= VoiceCommandPrefilter.maxWords else { return nil }
        // Count the polite wrapper toward the limit, before removing it.
        if words.first == "please" { words.removeFirst() }
        for verb in verbs where words.count > verb.count && Array(words.prefix(verb.count)) == verb {
            var target = Array(words.dropFirst(verb.count))
            while let last = target.last, filler.contains(last) { target.removeLast() }
            while let first = target.first, filler.contains(first) { target.removeFirst() }
            return target.isEmpty ? nil : target
        }
        return nil
    }
}

/// What the router decided for a transcript.
public struct VoiceCommandHandled: Equatable, Sendable {
    public let match: VoiceCommandMatch
    public let result: VoiceCommandResult
}

/// Iterates enabled voice-command plugins in registration order; the first match wins.
@MainActor public final class VoiceCommandRouter {
    private let registry: PluginRegistry
    private var plugins: [any VoiceCommandPlugin] = []

    public init(registry: PluginRegistry) { self.registry = registry }

    /// Registers the implementation with the registry (it activates only while enabled)
    /// and remembers its position for matching.
    public func register(_ plugin: any VoiceCommandPlugin) {
        plugins.removeAll { $0.descriptor.id == plugin.descriptor.id }
        plugins.append(plugin)
        registry.register(plugin)
    }

    /// First enabled plugin's match, without performing it.
    public func firstMatch(_ utterance: String) -> (plugin: any VoiceCommandPlugin, match: VoiceCommandMatch)? {
        for plugin in plugins where registry.isEnabled(plugin.descriptor.id) {
            if let match = plugin.match(utterance) { return (plugin, match) }
        }
        return nil
    }

    /// Performs the first match; nil means the turn continues to the hub unchanged.
    public func handle(_ utterance: String) async -> VoiceCommandHandled? {
        guard let (plugin, match) = firstMatch(utterance) else { return nil }
        return VoiceCommandHandled(match: match, result: await plugin.perform(match))
    }
}
