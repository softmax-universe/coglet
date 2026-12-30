import Foundation
#if canImport(AVFoundation)
import AVFoundation
#endif
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif

/// The `media.generate_video` and `media.generate_audio` agent tools. They ask the Gemini API for one
/// short clip, keep it under the display surfaces' admitted folder and return its `file://` URL.
/// See docs/design/softmax-mac-plugins.md (Video and audio generation).
@MainActor public final class MediaGenerationCore {
    public nonisolated static let pluginID = "media-generation"
    public nonisolated static let videoTool = "media.generate_video"
    public nonisolated static let audioTool = "media.generate_audio"
    public nonisolated static let toolNames = [videoTool, audioTool]
    public nonisolated static let descriptor = PluginDescriptor(
        id: MediaGenerationCore.pluginID, name: "Video and audio generation",
        summary: "Make short video, speech and music clips with Google Gemini when you ask. What you ask for, and a reference picture if one is used, is sent to Google, and each clip is billed to your Gemini key.",
        kinds: [.adapter], enabledByDefault: false)

    static let endpoint = URL(string: "https://generativelanguage.googleapis.com/v1beta/interactions")!
    static let videoModel = "gemini-omni-1.2-flash"
    static let speechModel = "gemini-3.8-flash-tts"
    /// Always a 30 second clip.
    static let musicModel = "lyria-3-clip-preview"
    static let videoSeconds = 3...8
    static let maxPromptBytes = 2000
    /// Keeps a spoken clip to about two minutes.
    static let maxSpeechBytes = 1500
    static let maxImageBytes = 4 * 1024 * 1024
    static let maxReplyBytes = 40 * 1024 * 1024
    static let maxClipBytes = 25 * 1024 * 1024
    /// The hub waits longer than this and the key lookup together.
    public nonisolated static let requestSeconds: TimeInterval = 180
    static let voices = ["Kore", "Puck", "Charon", "Fenrir", "Aoede", "Leda", "Orus", "Zephyr"]

    public typealias KeySource = @Sendable () async -> String?
    public typealias Send = @Sendable (URLRequest) async throws -> (status: Int, body: Data)

    private let key: KeySource
    private let send: Send
    private let store: MediaStore
    private let duration: @Sendable (URL) async -> Double?
    private var busy = false

    public init(key: @escaping KeySource, send: @escaping Send, store: MediaStore = MediaStore(),
                duration: @escaping @Sendable (URL) async -> Double? = MediaGenerationCore.duration) {
        self.key = key; self.send = send; self.store = store; self.duration = duration
    }

    /// AVFoundation checks the saved file too: byte signatures alone do not prove it can play.
    public nonisolated static func duration(_ url: URL) async -> Double? {
        #if canImport(AVFoundation)
        let asset = AVURLAsset(url: url)
        guard let time = try? await asset.load(.duration) else { return nil }
        return time.seconds
        #else
        return nil
        #endif
    }

    private enum Clip: String {
        case video, speech, music
        var replyType: String { self == .video ? "video" : "audio" }
    }

    public func generateVideo(_ args: [String: Any]) async throws -> [String: Any] {
        var rest = args
        let seconds = try rest.removeValue(forKey: "duration_seconds")
            .map { try AgentToolArguments.integer($0, in: Self.videoSeconds) } ?? 5
        let values = try AgentToolArguments.strings(rest, required: ["prompt": Self.maxPromptBytes],
                                                    optional: ["aspect_ratio": 4, "image_url": 2048])
        let aspect = values["aspect_ratio"] ?? "16:9"
        guard let prompt = values["prompt"], ["16:9", "9:16"].contains(aspect) else {
            throw AgentToolArguments.Failure.invalid
        }
        var input: Any = prompt
        if let reference = values["image_url"] {
            let image = try store.referenceImage(reference, limit: Self.maxImageBytes)
            input = [["type": "image", "data": image.data.base64EncodedString(), "mime_type": image.mimeType],
                     ["type": "text", "text": prompt]]
        }
        return try await make(.video, body: [
            "model": Self.videoModel, "input": input,
            "response_format": ["type": "video", "duration": "\(seconds)s", "aspect_ratio": aspect]
        ])
    }

    public func generateAudio(_ args: [String: Any]) async throws -> [String: Any] {
        let values = try AgentToolArguments.strings(args, required: ["kind": 6, "prompt": Self.maxPromptBytes],
                                                    optional: ["voice": 16])
        guard let prompt = values["prompt"], let kind = values["kind"].flatMap(Clip.init(rawValue:)),
              kind != .video else { throw AgentToolArguments.Failure.invalid }
        if kind == .music {
            guard values["voice"] == nil else { throw AgentToolArguments.Failure.invalid }
            return try await make(kind, body: ["model": Self.musicModel, "input": prompt])
        }
        let voice = values["voice"] ?? Self.voices[0]
        guard Self.voices.contains(voice), prompt.utf8.count <= Self.maxSpeechBytes else {
            throw AgentToolArguments.Failure.invalid
        }
        return try await make(kind, body: [
            "model": Self.speechModel,
            "input": [["type": "user_input", "content": [["type": "text", "text": prompt]]]],
            "response_format": ["type": "audio"],
            "generation_config": ["speech_config": [["voice": voice]]]
        ])
    }

    private func make(_ clip: Clip, body: [String: Any]) async throws -> [String: Any] {
        try Task.checkCancellation()
        guard MediaTurnCall.isActive() else { throw CancellationError() }
        guard !busy else { return Self.unavailable("A clip is already being made. Wait for it before making another.") }
        busy = true
        defer { busy = false }
        guard let key = await key() else {
            return Self.unavailable("No Gemini key: this Mac's token-broker did not give one.")
        }
        try Task.checkCancellation()
        guard MediaTurnCall.isActive() else { throw CancellationError() }
        var request = URLRequest(url: Self.endpoint, timeoutInterval: Self.requestSeconds)
        request.httpMethod = "POST"
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.setValue(key, forHTTPHeaderField: "x-goog-api-key")
        request.setValue("2026-05-20", forHTTPHeaderField: "Api-Revision")
        // Google keeps no copy of the exchange to continue from.
        request.httpBody = try JSONSerialization.data(withJSONObject: body.merging(["store": false]) { a, _ in a })
        let reply: (status: Int, body: Data)
        do { reply = try await send(request) } catch {
            // Never the error's own words: they can name the request.
            return Self.unavailable("Gemini did not answer in time or could not be reached.")
        }
        // Switched off or abandoned meanwhile: keep nothing.
        try Task.checkCancellation()
        guard MediaTurnCall.isActive() else { throw CancellationError() }
        guard reply.status == 200 else { return Self.unavailable("Gemini refused the request (HTTP \(reply.status)).") }
        guard reply.body.count <= Self.maxReplyBytes, let data = Self.media(in: reply.body, type: clip.replyType),
              data.count <= Self.maxClipBytes, let suffix = Self.fileSuffix(data, video: clip == .video) else {
            return Self.unavailable("Gemini returned no \(clip.replyType) that can be kept. It may have refused the prompt.")
        }
        guard let url = try? store.stage(data, suffix: suffix) else {
            return Self.unavailable("The clip could not be saved on this Mac.")
        }
        var committed = false
        defer { if !committed { try? store.discard(url) } }
        let seconds = await duration(url)
        guard !Task.isCancelled, MediaTurnCall.isActive(), let seconds, seconds.isFinite, seconds > 0,
              seconds <= (clip == .video ? 9 : clip == .music ? 31 : 120) else {
            return Self.unavailable("Gemini returned a clip that could not play or was too long.")
        }
        store.commit(url)
        committed = true
        return ["url": url.absoluteString, "kind": clip.rawValue, "bytes": data.count,
                "duration_seconds": seconds,
                "note": clip == .video ? "Play it with display.show, kind movie, and this url."
                    : "Play it with display.show_audio and this url."]
    }

    private static func unavailable(_ note: String) -> [String: Any] { ["error": "Unavailable", "note": note] }

    /// The last clip of this type among the model's output steps.
    static func media(in body: Data, type: String) -> Data? {
        guard let reply = try? JSONSerialization.jsonObject(with: body) as? [String: Any],
              let steps = reply["steps"] as? [[String: Any]] else { return nil }
        let parts = steps.filter { $0["type"] as? String == "model_output" }
            .flatMap { $0["content"] as? [[String: Any]] ?? [] }
        return parts.last { $0["type"] as? String == type }
            .flatMap { $0["data"] as? String }
            .flatMap { Data(base64Encoded: $0) }
    }

    /// Named by what the bytes are, not by what the reply says they are. Nil for anything else.
    static func fileSuffix(_ data: Data, video: Bool) -> String? {
        let head = [UInt8](data.prefix(12))
        guard head.count == 12 else { return nil }
        if video { return Array(head[4..<8]) == Array("ftyp".utf8) ? "mp4" : nil }
        if Array(head[0..<4]) == Array("RIFF".utf8), Array(head[8..<12]) == Array("WAVE".utf8) { return "wav" }
        if Array(head[0..<3]) == Array("ID3".utf8) || (head[0] == 0xFF && head[1] & 0xE0 == 0xE0) { return "mp3" }
        return nil
    }

    var toolSet: PluginToolSet {
        PluginToolSet(pluginID: Self.pluginID, tools: [
            PluginTool(
                name: Self.videoTool,
                description: "Make a short video clip with sound from a description, only when the person asks. Takes a minute or more and costs money. duration_seconds 3-8 (default 5); aspect_ratio 16:9 or 9:16; image_url is an optional PNG or JPEG file URL inside Softmax's surfaces folder. Returns a url to play with display.show kind movie.",
                properties: [
                    "prompt": PluginTool.string(Self.maxPromptBytes),
                    "duration_seconds": ["type": "integer", "minimum": Self.videoSeconds.lowerBound, "maximum": Self.videoSeconds.upperBound],
                    "aspect_ratio": ["type": "string", "enum": ["16:9", "9:16"]],
                    "image_url": PluginTool.string(2048)
                ], required: ["prompt"],
                perform: { try await self.generateVideo($0) }),
            PluginTool(
                name: Self.audioTool,
                description: "Make an audio clip, only when the person asks; it costs money. kind speech reads prompt aloud (at most 1500 bytes, optional voice); kind music makes a 30 second music or soundscape clip from the description. Returns a url to play with display.show kind movie.",
                properties: [
                    "kind": ["type": "string", "enum": ["speech", "music"]],
                    "prompt": PluginTool.string(Self.maxPromptBytes),
                    "voice": ["type": "string", "enum": Self.voices]
                ], required: ["kind", "prompt"],
                perform: { try await self.generateAudio($0) })
        ])
    }
}
