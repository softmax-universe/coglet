import Foundation

/// Caller-supplied timing only. No speech recognition, uploads or generated transcript.
public struct DisplayAudio: Equatable, Sendable {
    public struct Span: Codable, Equatable, Sendable {
        public let start: Double
        public let end: Double
        public let text: String
        public init(start: Double, end: Double, text: String) {
            self.start = start; self.end = end; self.text = text
        }
    }
    /// The planner refuses tool arguments over 16 KiB; a transcript at both limits still fits.
    public static let maxSpans = 150
    public static let maxTextBytes = 8192
    public let url: URL
    /// Each entry can be a word or a segment; intervals must be ordered and nonoverlapping.
    public let transcript: [Span]
    public init(url: URL, transcript: [Span] = []) { self.url = url; self.transcript = transcript }
    public func validate() throws {
        guard transcript.count <= Self.maxSpans,
              transcript.reduce(0, { $0 + $1.text.utf8.count }) <= Self.maxTextBytes else {
            throw DisplaySurfaceError.invalidAudio
        }
        var previous = 0.0
        for span in transcript {
            guard span.start.isFinite, span.end.isFinite, span.start >= previous,
                  span.end > span.start, span.end <= 3600, !span.text.isEmpty,
                  span.text.utf8.count <= 4096 else { throw DisplaySurfaceError.invalidAudio }
            previous = span.end
        }
    }
    public func activeSpan(at time: Double) -> Int? {
        transcript.firstIndex { time >= $0.start && time < $0.end }
    }
}

extension DisplayTools {
    nonisolated static let audioToolNames = ["display.show_audio", "display.seek_audio"]
    var audioTools: [PluginTool] {
        let number: [String: Any] = ["type": "number", "minimum": 0, "maximum": 3600]
        return [
            PluginTool(name: "display.show_audio",
                description: "Open admitted audio (file, https or loopback http), paused. Up to 64 MiB / one hour. Optional ordered transcript (start/end seconds, literal text): at most 150 words or segments and 8192 bytes of text; use segments for longer audio. No transcription or recording. Returns an id for seek/list/close.",
                properties: ["url": PluginTool.string(AgentToolArguments.maxURLBytes),
                    "title": PluginTool.string(AgentToolArguments.maxTitleBytes),
                    "transcript": ["type": "array", "maxItems": DisplayAudio.maxSpans, "items": [
                        "type": "object", "additionalProperties": false,
                        "properties": ["start": number, "end": number, "text": PluginTool.string(4096)],
                        "required": ["start", "end", "text"]]]], required: ["url"],
                perform: { try self.showAudio($0) }),
            PluginTool(name: "display.seek_audio",
                description: "Seek an agent-opened audio window to seconds without changing play/pause. Optional span is a zero-based transcript index to highlight; omit it to follow playback. Refuses windows not opened by this tool set.",
                properties: ["id": PluginTool.string(AgentToolArguments.maxIDBytes), "seconds": number,
                    "span": ["type": "integer", "minimum": 0, "maximum": DisplayAudio.maxSpans - 1]],
                required: ["id", "seconds"], perform: { try self.seekAudio($0) })
        ]
    }
    /// A JSON number: `true` and `"1"` are not. (`0 as Any is Bool` holds for bridged numbers.)
    private static func seconds(_ raw: Any?) -> Double? {
        guard let raw, !(raw is String), let number = raw as? NSNumber, String(cString: number.objCType) != "c",
              number.doubleValue.isFinite else { return nil }
        return number.doubleValue
    }
    private func showAudio(_ args: [String: Any]) throws -> [String: Any] {
        guard Set(args.keys).isSubset(of: ["url", "title", "transcript"]),
              let rawURL = args["url"] as? String else { throw AgentToolArguments.Failure.invalid }
        guard case .success(let url) = surfaces.policy.validate(rawURL) else { return ["error": "Denied"] }
        var spans: [DisplayAudio.Span] = []
        if let raw = args["transcript"] {
            guard let rows = raw as? [[String: Any]], rows.count <= DisplayAudio.maxSpans,
                  rows.allSatisfy({ Set($0.keys) == ["start", "end", "text"] &&
                      Self.seconds($0["start"]) != nil && Self.seconds($0["end"]) != nil }),
                  JSONSerialization.isValidJSONObject(rows) else { throw AgentToolArguments.Failure.invalid }
            let data = try JSONSerialization.data(withJSONObject: rows)
            guard data.count <= 256 * 1024 else { throw AgentToolArguments.Failure.invalid }
            spans = try JSONDecoder().decode([DisplayAudio.Span].self, from: data)
        }
        let audio = DisplayAudio(url: url, transcript: spans)
        try audio.validate()
        var title = url.lastPathComponent
        if let raw = args["title"] {
            guard let text = raw as? String, text.utf8.count <= AgentToolArguments.maxTitleBytes else {
                throw AgentToolArguments.Failure.invalid
            }
            if !text.isEmpty { title = text }
        }
        do {
            let id = try surfaces.open(.audio(audio), title: Self.titlePrefix + title)
            prune(); opened.append(id)
            return ["id": id.uuidString, "kind": "audio"]
        } catch DisplaySurfaceError.pluginDisabled { return ["error": "Unavailable"] }
        catch { return ["error": "Denied"] }
    }
    private func seekAudio(_ args: [String: Any]) throws -> [String: Any] {
        guard Set(args.keys).isSubset(of: ["id", "seconds", "span"]),
              let rawID = args["id"] as? String, rawID.utf8.count <= AgentToolArguments.maxIDBytes,
              let seconds = Self.seconds(args["seconds"]), (0...3600).contains(seconds) else {
            throw AgentToolArguments.Failure.invalid
        }
        let span = try args["span"].map { try AgentToolArguments.integer($0, in: 0...(DisplayAudio.maxSpans - 1)) }
        prune()
        guard let id = UUID(uuidString: rawID), opened.contains(id) else { return ["error": "Denied"] }
        do {
            guard try surfaces.seekAudio(id, seconds: seconds, span: span) else { return ["error": "Denied"] }
            return ["id": id.uuidString, "seconds": seconds]
        } catch DisplaySurfaceError.pluginDisabled { return ["error": "Unavailable"] }
    }
}
