/// Value-only path reports keep Network.framework at the app boundary.
/// Ordering of interfaces and gateways is not a network change.
public struct VoiceNetworkPath: Equatable, Sendable {
    public let satisfied: Bool
    public let interfaces: Set<String>
    public let gateways: Set<String>

    public init(satisfied: Bool, interfaces: [String], gateways: [String]) {
        self.satisfied = satisfied
        self.interfaces = Set(interfaces)
        self.gateways = Set(gateways)
    }
}

extension RealtimeVoiceSession {
    /// Retire only an unused connection. A committed transcription retains its
    /// turn until its transcript arrives, even after the microphone closes.
    /// The owner resets WarmEars and requests a new warm connection on true.
    public func pathChanged(_ path: VoiceNetworkPath, microphoneOpen: Bool) -> Bool {
        let previous = networkPath
        networkPath = path
        guard path.satisfied, let previous, previous.satisfied,
              path != previous, !microphoneOpen, !isTurnActive,
              canRetireForNetworkChange else { return false }
        close()
        return true
    }
}
