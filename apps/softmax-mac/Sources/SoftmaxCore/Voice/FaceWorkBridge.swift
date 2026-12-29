import Foundation

public enum RealtimeInjectionMode: String, Sendable { case passive, whenIdle = "when_idle", interrupt }

/// The provider-facing half both Realtime transports share.
@MainActor public protocol RealtimeVoiceTransport: AnyObject {
    func toolResult(call nativeCall: String, output: [String: Any])
    func inject(text: String)
    func inject(text: String, mode: RealtimeInjectionMode)
}

public extension RealtimeVoiceTransport {
    func inject(text: String, mode: RealtimeInjectionMode) { if mode != .passive { inject(text: text) } }
}

extension OpenAIRealtimeTransport: RealtimeVoiceTransport {
    /// A `started` ack lets the voice say "on it" right away.
    public func toolResult(call nativeCall: String, output: [String: Any]) {
        toolResult(call: nativeCall, output: output, respond: true)
    }
}
extension GeminiLiveTransport: RealtimeVoiceTransport {}

/// Routes admitted Face replies back to the exact provider function. The work
/// profile completes it once with a verified terminal result, never a `started`
/// acknowledgement followed by an unrelated injected message. Legacy
/// speech.tool_result is separate; RealtimeVoiceSession rejects unknown calls.
@MainActor public final class FaceWorkBridge {
    private weak var transport: RealtimeVoiceTransport?
    private var acked: Set<String> = []
    private var finished: Set<String> = []
    public init(transport: RealtimeVoiceTransport) { self.transport = transport }

    /// `speech.tool_result {call, status, value?}` from Face.
    @discardableResult
    public func toolResult(call: String, status: String, value: [String: Any]? = nil) -> Bool {
        guard let transport, acked.insert(call).inserted else { return false }
        var output: [String: Any] = ["status": status]
        if let value { output["value"] = value }
        transport.toolResult(call: call, output: output)
        return true
    }

    /// `speech.work_result {call, status, value}` from Face.
    @discardableResult
    public func workResult(call: String, status: String, value: [String: Any]) -> Bool {
        guard ["succeeded", "failed"].contains(status),
              let transport, !acked.contains(call), finished.insert(call).inserted else { return false }
        acked.insert(call)
        // Work profile holds the provider function open until verified completion.
        // Complete that exact function; an unrelated injected message would leave
        // its pending call unanswered and could claim success without evidence.
        transport.toolResult(call: call, output: ["status": status, "value": value])
        return true
    }

    /// Short system note for the model; never carries raw payloads.
    static func spoken(status: String, value: [String: Any]) -> String {
        func clip(_ s: String) -> String { s.count > 500 ? String(s.prefix(500)) + "…" : s }
        if status == "succeeded" {
            let summary = (value["summary"] as? String).map(clip) ?? "done"
            return "Background work finished: \(summary). Tell the user briefly."
        }
        let message = (value["message"] as? String).map(clip) ?? "it did not finish"
        return "Background work failed: \(message). Tell the user briefly and offer to retry."
    }
}
