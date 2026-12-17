import Foundation
import CogletTypes

extension DecisionRouter {
    /// Routes a single-question host recording, as emitted by `coglet-llm`'s
    /// `decide::Journal.replay_bytes` / `result_json`. Pass the original question
    /// name and the complete menu that was offered. Multi-question recordings
    /// are refused, not silently projected onto one answer.
    ///
    /// This is a local adapter, not a new wire protocol or a journal verifier.
    /// The host records unsigned integer millionths, NOT provider floats:
    /// no normalization, rounding, clamping or residual redistribution occurs.
    /// Usage fields are validated as uint64 but confer no spend authority.
    /// Duplicate JSON keys (including escaped aliases) are refused before any
    /// dictionary can discard them. Unicode identities compare exact UTF-8 bytes.
    ///
    /// No I/O, retry, callback or effect occurs. The caller must retain the host's
    /// request/replay binding and recheck freshness, legality and grants before
    /// executing the returned original candidate. Fixtures are not provider proof.
    public func routeRecordedChoice<Value>(
        _ recording: Result<Data, any Error>,
        question: String,
        menu: LegalMenu<Value>
    ) -> DecisionRoute<Value> {
        switch recording {
        case .failure:
            return .fallback(.backendError)
        case .success(let bytes):
            do {
                guard !question.isEmpty, question.utf8.count <= 256,
                      bytes.count <= 1_048_576 else { throw RecordedChoiceFailure.malformed }
                var parser = CatalogJSON(Array(bytes), recordedDecision: true)
                let root = try recordedFields(parser.parse(), keys: ["answers", "usage"])
                let usage = try recordedFields(root[1], keys: ["input_tokens", "cost_microunits"])
                for field in usage {
                    guard case .unsigned = field else { throw RecordedChoiceFailure.malformed }
                }
                let answers = try recordedFields(root[0], keys: [question])
                let answer = try recordedFields(answers[0], keys: ["kind", "choice", "probabilities", "confidence"])
                guard case .text(let kind) = answer[0], kind.utf8.elementsEqual("choice".utf8),
                      case .text(let choice) = answer[1],
                      case .map(let probabilities) = answer[2] else { throw RecordedChoiceFailure.malformed }
                let distribution = try probabilities.map {
                    DecisionLabelProbability(label: $0.key, millionths: try recordedProbability($0.value))
                }
                // Reuse the existing exact menu/distribution validator and router.
                return routeChoice(.success(DecisionChoiceAnswer(
                    label: choice, confidenceMillionths: try recordedProbability(answer[3]),
                    probabilities: distribution)), menu: menu)
            } catch {
                return .fallback(.malformedResult)
            }
        }
    }
}

private enum RecordedChoiceFailure: Error { case malformed }

/// Closed fields match the host's persisted output, not its permissive JSON
/// intermediate parser. No optional/default answer, confidence or usage fields.
private func recordedFields(_ value: CBORValue, keys: [String]) throws -> [CBORValue] {
    guard case .map(let entries) = value, entries.count == keys.count else {
        throw RecordedChoiceFailure.malformed
    }
    return try keys.map { key in
        guard let entry = entries.first(where: { $0.key.utf8.elementsEqual(key.utf8) }) else {
            throw RecordedChoiceFailure.malformed
        }
        return entry.value
    }
}

private func recordedProbability(_ value: CBORValue) throws -> Int {
    guard case .unsigned(let number) = value, number <= UInt64(DecisionProbability.scale) else {
        throw RecordedChoiceFailure.malformed
    }
    return Int(number)
}
