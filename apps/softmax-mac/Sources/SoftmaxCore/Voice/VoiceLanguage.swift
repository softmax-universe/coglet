import Foundation

/// The language Babybear listens for and replies in: the Mac's first preferred language.
/// Left to guess, providers can hear a short or noisy English turn as another language.
public struct VoiceLanguage: Equatable, Sendable {
    /// BCP-47 tag with a region, such as `en-US`. Gemini takes this form.
    public let tag: String
    /// ISO-639-1 code, such as `en`. OpenAI takes this form.
    public var code: String { String(tag.prefix(2)) }

    /// Tags both transcription providers accept; the first for a language is its default.
    /// Any other language stays on automatic detection, because OpenAI rejects unknown codes.
    static let supported = [
        "af-ZA", "ar-EG", "az-AZ", "be-BY", "bg-BG", "bs-BA", "ca-ES", "cs-CZ", "da-DK", "de-DE", "el-GR",
        "en-US", "en-GB", "en-IN", "es-419", "es-US", "et-EE", "fa-IR", "fi-FI", "fr-FR", "gl-ES", "he-IL",
        "hi-IN", "hr-HR", "hu-HU", "hy-AM", "id-ID", "is-IS", "it-IT", "ja-JP", "kk-KZ", "kn-IN", "ko-KR",
        "lt-LT", "lv-LV", "mk-MK", "mr-IN", "ms-MY", "ne-NP", "nl-NL", "pl-PL", "pt-BR", "pt-PT", "ro-RO",
        "ru-RU", "sk-SK", "sl-SI", "sr-RS", "sv-SE", "sw-KE", "th-TH", "tr-TR", "uk-UA", "vi-VN"
    ]

    public static func preferred(_ languages: [String] = Locale.preferredLanguages) -> VoiceLanguage? {
        guard let first = languages.first else { return nil }
        // `en-Latn-US` and `en_US` name the same language and region as `en-US`.
        let parts = first.replacingOccurrences(of: "_", with: "-").split(separator: "-").map(String.init)
        guard let code = parts.first?.lowercased() else { return nil }
        let exact = parts.count > 1 ? "\(code)-\(parts[parts.count - 1].uppercased())" : ""
        let tag = supported.first { $0 == exact } ?? supported.first { $0.hasPrefix("\(code)-") }
        return tag.map(VoiceLanguage.init(tag:))
    }

    /// Added to a spoken conversation's instructions.
    var instruction: String {
        "The person's language is \(tag) (BCP 47). Always reply in it unless they ask for another language."
    }
}
