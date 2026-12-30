import Foundation
import FaceMac

/// Local endpointing on echo-cancelled PCM; bounded memory, no provider-controlled capture.
public struct HandsFreeInput {
    public private(set) var speaking = false
    private var quiet = 0.0
    private var duration = 0.0
    private var frames: [PCMFrame] = []
    public init() {}
    public mutating func reset() { self = Self() }
    public mutating func accept(_ frame: PCMFrame, operation: UInt64) -> (started: Bool, utterance: Utterance?) {
        guard frame.sampleRate.isFinite, frame.sampleRate > 0, !frame.samples.isEmpty,
              frame.samples.allSatisfy({ $0.isFinite }) else { return (false, nil) }
        let rms = sqrt(frame.samples.reduce(0.0) { $0 + Double($1 * $1) } / Double(frame.samples.count))
        let active = rms > 0.015
        let started = active && !speaking
        if started { speaking = true }
        guard speaking else { return (false, nil) }
        let seconds = Double(frame.samples.count) / frame.sampleRate
        duration += seconds; quiet = active ? 0 : quiet + seconds
        frames.append(frame)
        guard quiet >= 0.6 || duration >= 30 else { return (started, nil) }
        let result = Utterance(operationID: operation, frames: frames,
            startedAt: frames.first!.timestamp, endedAt: frame.timestamp + seconds)
        reset()
        return (started, result)
    }
}

public enum SpeechCaptureMode: String, Sendable {
    case pushToTalk = "speech.push_to_talk", handsFree = "speech.hands_free"
    public func isOpen(pttListening: Bool, handsFreeRunning: Bool) -> Bool {
        self == .handsFree ? handsFreeRunning : pttListening
    }
}
