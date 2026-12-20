import Foundation

/// Check receipt metadata against the fixed destination constructed by the Rust
/// original owner. The URL is never forwarded as a destination or adopted socket.
public enum RealtimeNativeEndpoint {
    public static func accepts(_ token: EphemeralRealtimeToken) -> Bool {
        guard let raw = token.url, let url = RealtimeTokenReceipt.endpoint(raw, route: token.route),
              let parts = URLComponents(url: url, resolvingAgainstBaseURL: false) else { return false }
        switch token.route {
        case .openaiRealtime:
            return parts.queryItems == [URLQueryItem(name: "model", value: token.model)]
        case .geminiLive: return parts.query == nil
        default: return false
        }
    }
}

/// Closed media-only seam. The native owner creates its own original TLS
/// connection; this interface cannot adopt a socket or publish a tool result.
public enum RealtimeNativeCommand: Sendable, Equatable {
    case setup(model: String, instructions: String)
    case begin
    case audio(Data)
    case commit
}

@MainActor public protocol RealtimeNativeMedia: AnyObject {
    /// Synchronous bounded admission, not evidence of a provider write.
    func enqueue(_ command: RealtimeNativeCommand)
    /// Must synchronously fence the original physical writer before returning.
    func retire()
}

/// A selection-scoped handle cannot retire or enqueue into a successor owner.
@MainActor public final class RealtimeNativeMediaLease: RealtimeNativeMedia {
    private let current: () -> Bool
    private let send: (RealtimeNativeCommand) -> Void
    private var fence: (() -> Void)?
    public init(current: @escaping () -> Bool, send: @escaping (RealtimeNativeCommand) -> Void,
                fence: @escaping () -> Void) {
        self.current = current; self.send = send; self.fence = fence
    }
    public func enqueue(_ command: RealtimeNativeCommand) {
        guard fence != nil, current() else { return }; send(command)
    }
    public func retire() {
        guard let fence else { return }; self.fence = nil
        if current() { fence() }
    }
}

/// A single ordered native lane shared by media and SDK observations. Pending
/// operations count against both bounds until their actual handler returns.
/// Retirement never waits behind a suspended operation and never replays it.
@MainActor public final class NativeRealtimeFIFO<Element> {
    private var queue: [(Element, Int)] = []
    private var retainedBytes = 0
    private var active = false
    public private(set) var retired = false
    private let maximumCount: Int
    private let maximumBytes: Int
    private let fence: () -> Void
    public init(maximumCount: Int = 256, maximumBytes: Int = 1_048_576, fence: @escaping () -> Void) {
        self.maximumCount = maximumCount; self.maximumBytes = maximumBytes; self.fence = fence
    }
    @discardableResult public func append(_ element: Element, bytes: Int) -> Bool {
        guard !retired else { return false }
        guard bytes >= 0, bytes <= maximumBytes, queue.count < maximumCount,
              retainedBytes <= maximumBytes - bytes else { retire(); return false }
        queue.append((element, bytes)); retainedBytes += bytes
        return true
    }
    public func drain(_ handle: @MainActor (Element) async throws -> Void) async throws {
        guard !active, !retired else { return }
        active = true; defer { active = false }
        while !retired, let next = queue.first {
            do { try await handle(next.0) }
            catch { retire(); throw error }
            guard !retired else { return }
            queue.removeFirst(); retainedBytes -= next.1
        }
    }
    public func retire() {
        guard !retired else { return }
        retired = true; queue.removeAll(); retainedBytes = 0
        fence()
    }
    public var isEmpty: Bool { queue.isEmpty }
}
