import Foundation

/// Words that on-device speech recognition should expect, such as the person's project names.
/// Only `LocalSpeechInput` takes them: they stay on this Mac and are never logged.
public enum SpeechHints {
    public static let mostNames = 50
    public static let longestName = 40

    /// The first `mostNames` usable names, each once whatever its case. A name that is too long
    /// is left out rather than cut, because a part of a name is not what the person says.
    public static func bounded(_ names: [String]) -> [String] {
        var seen = Set<String>(), kept: [String] = []
        for name in names {
            guard kept.count < mostNames else { break }
            let name = name.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !name.isEmpty, name.count <= longestName,
                  !name.unicodeScalars.contains(where: CharacterSet.controlCharacters.contains),
                  seen.insert(name.lowercased()).inserted else { continue }
            kept.append(name)
        }
        return kept
    }
}
