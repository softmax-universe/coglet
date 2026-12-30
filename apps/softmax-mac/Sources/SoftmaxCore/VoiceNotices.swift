import Foundation

/// What a person reads when a voice turn goes wrong, above Babybear and in Settings.
public enum VoiceNotices {
    public static let router = "That wasn't sent, because the router couldn't take it. Check its connection in Settings."
    public static let runtime = "That wasn't sent, because this Mac's runtime couldn't take it. Check Runtime & logs in Settings."
    public static let speech = "That speech wasn't recognized. Try again, or click Babybear and type."
    public static let speechPermission = "Speech Recognition is not allowed. Check Voice & Shortcuts in Settings, or click Babybear and type."
    public static let stopped = "The router stopped before it finished replying."
    public static let silence = "Nothing was heard. Try again, a little closer to the microphone."
    public static let unavailable = "Speech recognition isn't available on this Mac. Click Babybear and type instead."
    public static let textOnly = "Voice is set to text only. Choose another voice in Settings, or click Babybear and type."
    public static let provider = "The voice provider stopped before it finished. Try again."
    public static let microphone = "The microphone didn't work. Check it in System Settings, under Sound."

    /// Returns true when a voice transcript contains at least one letter or digit
    /// (rejecting empty, whitespace-only, or pure-punctuation ASR artifacts such as ".").
    public static func isSpokenTranscript(_ text: String) -> Bool {
        text.contains { $0.isLetter || $0.isNumber }
    }

    /// Why the chosen voice route is not the one in use. Codes come from the voice session.
    public static func fallback(_ code: String) -> String {
        switch code {
        case "hub_disconnected", "offline": "the router is offline"
        case "token_unavailable", "token_invalid", "token_expired", "token_endpoint_invalid": "the router gave no access to the voice provider"
        case "setup_timeout", "connection_lost", "provider_error", "transcription_timeout": "the voice provider didn't respond"
        case "router_conversation_unavailable": "the router couldn't take the last turn"
        case "local_speech_unavailable": "speech recognition on this Mac didn't work"
        default: code.replacingOccurrences(of: "_", with: " ")
        }
    }
}
