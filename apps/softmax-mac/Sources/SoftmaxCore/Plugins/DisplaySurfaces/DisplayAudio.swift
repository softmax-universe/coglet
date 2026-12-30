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
    public let url: URL
    /// Each entry can be a word or a segment; intervals must be ordered and nonoverlapping.
    public let transcript: [Span]
    public init(url: URL, transcript: [Span] = []) { self.url = url; self.transcript = transcript }
    public func validate() throws {
        guard transcript.count <= 2000,
              transcript.reduce(0, { $0 + $1.text.utf8.count }) <= 64 * 1024 else {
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
                description: "Open admitted audio (file, https or loopback http), paused. Up to 64 MiB / one hour. Optional ordered transcript entries (start/end seconds and literal text), each a word or segment. No transcription or recording. Returns an id for seek/list/close.",
                properties: ["url": PluginTool.string(AgentToolArguments.maxURLBytes),
                    "title": PluginTool.string(AgentToolArguments.maxTitleBytes),
                    "transcript": ["type": "array", "maxItems": 2000, "items": [
                        "type": "object", "additionalProperties": false,
                        "properties": ["start": number, "end": number, "text": PluginTool.string(4096)],
                        "required": ["start", "end", "text"]]]], required: ["url"],
                perform: { try self.showAudio($0) }),
            PluginTool(name: "display.seek_audio",
                description: "Seek an agent-opened audio window to seconds without changing play/pause. Optional span is a zero-based transcript index to highlight; omit it to follow playback. Refuses windows not opened by this tool set.",
                properties: ["id": PluginTool.string(AgentToolArguments.maxIDBytes), "seconds": number,
                    "span": ["type": "integer", "minimum": 0, "maximum": 1999]],
                required: ["id", "seconds"], perform: { try self.seekAudio($0) })
        ]
    }
    private func showAudio(_ args: [String: Any]) throws -> [String: Any] {
        guard Set(args.keys).isSubset(of: ["url", "title", "transcript"]),
              let rawURL = args["url"] as? String else { throw AgentToolArguments.Failure.invalid }
        guard case .success(let url) = surfaces.policy.validate(rawURL) else { return ["error": "Denied"] }
        var spans: [DisplayAudio.Span] = []
        if let raw = args["transcript"] {
            guard let rows = raw as? [[String: Any]], rows.count <= 2000,
                  rows.allSatisfy({ Set($0.keys) == ["start", "end", "text"] &&
                      !($0["start"] is Bool) && !($0["end"] is Bool) }),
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
              let seconds = args["seconds"] as? NSNumber, CFGetTypeID(seconds) != CFBooleanGetTypeID(),
              seconds.doubleValue.isFinite, (0...3600).contains(seconds.doubleValue) else {
            throw AgentToolArguments.Failure.invalid
        }
        var span: Int?
        if let raw = args["span"] {
            guard let n = raw as? NSNumber, CFGetTypeID(n) != CFBooleanGetTypeID(),
                  n.doubleValue.isFinite, n.doubleValue.rounded() == n.doubleValue,
                  (0...1999).contains(n.doubleValue) else { throw AgentToolArguments.Failure.invalid }
            span = n.intValue
        }
        prune()
        guard let id = UUID(uuidString: rawID), opened.contains(id) else { return ["error": "Denied"] }
        do {
            guard try surfaces.seekAudio(id, seconds: seconds.doubleValue, span: span) else { return ["error": "Denied"] }
            return ["id": id.uuidString, "seconds": seconds.doubleValue]
        } catch DisplaySurfaceError.pluginDisabled { return ["error": "Unavailable"] }
    }
}
