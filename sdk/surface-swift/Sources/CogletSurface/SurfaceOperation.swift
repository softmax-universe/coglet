import Foundation

public struct SurfaceOperation: Sendable {
    public enum Direction: Sendable { case event, read, action }
    public let name: String
    public let entry: String
    public let direction: Direction
    public let inputRule: String
    public let outputRule: String?
    public let resources: [String]
    public init(name: String, entry: String, direction: Direction, inputRule: String, outputRule: String?, resources: [String]) {
        self.name = name; self.entry = entry; self.direction = direction
        self.inputRule = inputRule; self.outputRule = outputRule; self.resources = resources
    }
    /// Frozen built-ins. Products select only operations their backend implements.
    public static let builtins: [SurfaceOperation] = [
        .init(name: "speech.config", entry: "speech.control", direction: .read, inputRule: "surface::empty-map", outputRule: "speech::speech-config", resources: []),
        .init(name: "speech.speak_chunk", entry: "speech.control", direction: .action, inputRule: "speech::speak-chunk", outputRule: "surface::empty-map", resources: ["audio.speaker"]),
        .init(name: "speech.stop", entry: "speech.control", direction: .action, inputRule: "speech::stop", outputRule: "surface::empty-map", resources: ["audio.speaker"]),
        .init(name: "speech.backchannel", entry: "speech.control", direction: .action, inputRule: "speech::backchannel", outputRule: "surface::empty-map", resources: ["audio.speaker"]),
        .init(name: "speech.session_open", entry: "speech.session", direction: .action, inputRule: "speech::session-open", outputRule: "surface::empty-map", resources: ["audio.mic", "audio.speaker"]),
        .init(name: "speech.session_close", entry: "speech.session", direction: .action, inputRule: "speech::session-close", outputRule: "surface::empty-map", resources: ["audio.mic", "audio.speaker"]),
        .init(name: "speech.tool_result", entry: "speech.session", direction: .action, inputRule: "speech::tool-result", outputRule: "surface::empty-map", resources: ["audio.mic", "audio.speaker"]),
        .init(name: "speech.heard", entry: "speech.history", direction: .read, inputRule: "speech::heard-query", outputRule: "speech::heard-record", resources: ["audio.speaker"]),
        .init(name: "speech.work_state", entry: "speech.work", direction: .read, inputRule: "surface::empty-map", outputRule: "speech::work-state", resources: ["audio.mic", "audio.speaker"]),
        .init(name: "speech.work_result", entry: "speech.work", direction: .action, inputRule: "speech::work-result", outputRule: "surface::empty-map", resources: ["audio.mic", "audio.speaker"]),
        .init(name: "expression.set_expression", entry: "expression.control", direction: .action, inputRule: "expression::set-expression", outputRule: "surface::empty-map", resources: ["display.face"]),
        .init(name: "expression.state", entry: "expression.control", direction: .read, inputRule: "surface::empty-map", outputRule: "expression::expression-state", resources: ["display.face"])
    ] + ["start", "partial", "end", "position", "barge_in", "tool_call", "work_intent", "work_done"].map { name in
        let entry = name == "tool_call" ? "speech.session" : (name.hasPrefix("work_") ? "speech.work" : "speech.control")
        let resources = ["position"].contains(name) ? ["audio.speaker"] : ["audio.mic", "audio.speaker"]
        let rule = (["tool_call", "work_intent", "work_done"].contains(name) ? "" : "speech-") + name.replacingOccurrences(of: "_", with: "-")
        return .init(name: "speech." + name, entry: entry, direction: .event,
            inputRule: "speech::" + rule, outputRule: nil, resources: resources)
    }
}

