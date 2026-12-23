import Foundation

public enum FaceExpression: String, CaseIterable, Sendable {
    case neutral, listening, thinking, speaking, happy, concerned
}
public enum FaceError: Error { case invalidArgument }

/// Local presentation seam, not an action-admission/grant authority.
@MainActor public protocol FaceDriver: AnyObject {
    var state: FaceState { get }
    var expression: FaceExpression { get }
    /// Strength of `expression`, 0 to 1.
    var intensity: Double { get }
    var onChange: (() -> Void)? { get set }
    func setState(_ state: FaceState)
    func setExpression(_ name: String, intensity: Int, durationMS: Int) throws
    func tick()
    func reset()
}

@MainActor public final class LocalFaceDriver: FaceDriver {
    public private(set) var state: FaceState = .idle
    public private(set) var expression: FaceExpression = .neutral
    public var onChange: (() -> Void)?
    public private(set) var intensity: Double = 0
    private var expiry: TimeInterval?
    private let now: () -> TimeInterval
    public init(now: @escaping () -> TimeInterval = { ProcessInfo.processInfo.systemUptime }) { self.now = now }
    public func setState(_ state: FaceState) {
        guard state != self.state else { return }
        self.state = state; onChange?()
    }
    public func setExpression(_ name: String, intensity: Int, durationMS: Int) throws {
        guard let expression = FaceExpression(rawValue: name), (0...1000).contains(intensity),
              (0...60000).contains(durationMS) else { throw FaceError.invalidArgument }
        self.expression = durationMS == 0 ? .neutral : expression
        self.intensity = durationMS == 0 ? 0 : Double(intensity) / 1000
        expiry = durationMS == 0 ? nil : now() + Double(durationMS) / 1000
        onChange?()
    }
    public func tick() {
        if let expiry, now() >= expiry {
            self.expiry = nil; expression = .neutral; intensity = 0; onChange?()
        }
    }
    public func reset() { expiry = nil; expression = .neutral; intensity = 0; state = .idle; onChange?() }
}
