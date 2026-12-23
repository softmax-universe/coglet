import Foundation

public enum FaceState: Equatable, Sendable {
    case idle, listening(level: Double), thinking, speaking(level: Double)
    public var label: String {
        switch self {
        case .idle: "Idle"
        case .listening: "Listening"
        case .thinking: "Thinking"
        case .speaking: "Speaking"
        }
    }
}
