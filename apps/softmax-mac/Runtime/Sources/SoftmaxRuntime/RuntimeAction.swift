import Foundation
import CogletTypes

public struct RuntimeAction: Sendable, Equatable {
    public let capability: String
    public let arguments: CBORValue
    public let text: String?
    public let expression: String?
    public let stream: String?
    public let chunk: UInt64?
    public let final: Bool
    public let intensity: UInt64?
    public let durationMS: UInt64?
    public let owner: String
    public let id: String
    public let epoch: UInt64
    public let deadline: UInt64
    /// Captured from the SDK-staged (turn, epoch) binding, never provider input
    /// or the current UI session at delivery time. Nil is deliberately unroutable.
    public internal(set) var speechProviderGeneration: String?
    /// Wall-clock time at which `RuntimeHost` listed this action, also when it
    /// came too late to run. Nil until then.
    public internal(set) var observedAt: Date?
    /// Code of the failed completion, kept by `RuntimeHost`. Nil while the action
    /// is not completed and after a success, so nil never means success.
    public internal(set) var errorCode: String?
    let ticket = UUID()
    init(action: CBORValue, epoch: UInt64) {
        capability = action["capability"]!.hostText!
        arguments = action["args"] ?? .map([])
        text = action["args"]?["text"]?.hostText
        expression = action["args"]?["expression"]?.hostText
        stream = action["args"]?["stream"]?.hostText
        if case .unsigned(let value) = action["args"]?["chunk"] { chunk = value } else { chunk = nil }
        final = action["args"]?["final"] == .boolean(true)
        if case .unsigned(let value) = action["args"]?["intensity"] { intensity = value } else { intensity = nil }
        if case .unsigned(let value) = action["args"]?["duration_ms"] { durationMS = value } else { durationMS = nil }
        owner = action["coglet"]!.hostText!; id = action["id"]!.hostText!; self.epoch = epoch
        if case .unsigned(let value) = action["deadline"] { deadline = value } else { deadline = 0 }
    }
    mutating func bindSpeechProvider(_ providers: [String: (epoch: UInt64, turn: CBORValue)]) {
        speechProviderGeneration = nil
        guard capability == "speech.work_result" else { return }
        let matches = providers.filter {
            arguments["epoch"] == .unsigned($0.value.epoch) && arguments["turn"] == $0.value.turn
        }
        // Ambiguous provenance must never disclose a result to either session.
        if matches.count == 1 { speechProviderGeneration = matches.first?.key }
    }
}
extension CBORValue {
    var hostText: String? { if case .text(let value) = self { value } else { nil } }
}

