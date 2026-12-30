import Foundation

public enum FaceExpression: String, CaseIterable, Sendable {
    case neutral, listening, thinking, speaking, happy, concerned
}
public enum FaceError: Error { case invalidArgument }

/// Local presentation seam, not an action-admission/grant authority.
@MainActor public protocol FaceDriver: AnyObject {
    var state: FaceState { get }
    var expression: FaceExpression { get }
    /// Open presentation name; the closed expression remains the legacy adapter projection.
    var behaviour: String { get }
    /// Changes for each gesture event, including repeated identical gestures.
    var animationSequence: Int { get }
    /// Strength of `expression`, 0 to 1.
    var intensity: Double { get }
    var onChange: (() -> Void)? { get set }
    func setState(_ state: FaceState)
    func setExpression(_ name: String, intensity: Int, durationMS: Int) throws
    func tick()
    func reset()
}

extension FaceDriver {
    public var behaviour: String { expression.rawValue }
    public var animationSequence: Int { 0 }
}

@MainActor public final class LocalFaceDriver: FaceDriver {
    public private(set) var state: FaceState = .idle
    public private(set) var expression: FaceExpression = .neutral
    public var onChange: (() -> Void)?
    public private(set) var intensity: Double = 0
    public private(set) var behaviour = "neutral"
    public private(set) var animationSequence = 0
    private var mood = "neutral"
    private var moodIntensity: Double = 0
    private var gestureExpiry: TimeInterval?
    private var expiry: TimeInterval?
    private let now: () -> TimeInterval
    public init(now: @escaping () -> TimeInterval = { ProcessInfo.processInfo.systemUptime }) { self.now = now }
    public func setState(_ state: FaceState) {
        guard state != self.state else { return }
        self.state = state; onChange?()
    }
    public func setExpression(_ name: String, intensity: Int, durationMS: Int) throws {
        guard !name.isEmpty, name.utf8.count <= 64, (0...1000).contains(intensity),
              (0...60000).contains(durationMS) else { throw FaceError.invalidArgument }
        let name = name.lowercased()
        tick()
        if durationMS == 0 {
            // An immediate expression reset cancels overlays, but not speech state.
            expiry = nil; gestureExpiry = nil
            mood = "neutral"; moodIntensity = 0
            behaviour = "neutral"; self.intensity = 0
        } else if let seconds = BearBehaviour.gestures[name] {
            animationSequence &+= 1
            behaviour = name
            self.intensity = Double(intensity) / 1000
            gestureExpiry = now() + min(seconds, Double(durationMS) / 1000)
        } else {
            mood = name
            moodIntensity = Double(intensity) / 1000
            expiry = now() + Double(durationMS) / 1000
            if gestureExpiry == nil { behaviour = mood; self.intensity = moodIntensity }
        }
        expression = FaceExpression.nearest(behaviour)
        onChange?()
    }
    public func tick() {
        var changed = false
        if let expiry, now() >= expiry {
            self.expiry = nil; mood = "neutral"; moodIntensity = 0; changed = true
        }
        if let end = gestureExpiry, now() >= end { gestureExpiry = nil; changed = true }
        if changed {
            if gestureExpiry == nil { behaviour = mood; intensity = moodIntensity }
            expression = FaceExpression.nearest(behaviour); onChange?()
        }
    }
    public func reset() {
        expiry = nil; gestureExpiry = nil
        mood = "neutral"; behaviour = "neutral"; moodIntensity = 0
        expression = .neutral; intensity = 0; state = .idle; onChange?()
    }
}
