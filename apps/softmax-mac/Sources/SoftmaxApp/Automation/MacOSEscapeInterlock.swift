import CoreGraphics
import Foundation
import SoftmaxCore

enum MacOSInterruption: String, Sendable {
    case userEscape = "user_escape"
    case focusLost = "focus_lost"
    case tccRevoked = "tcc_revoked"
    case kill
}

/// The event tap runs on its own CFRunLoop. Its callback synchronously takes
/// the same lock as every native post, latches the stop and releases held input
/// before it returns. No MainActor hop is required to stop synthesis.
final class MacOSEscapeInterlock: @unchecked Sendable {
    enum Balance {
        case none
        case hold(Int, CGEvent)
        case release(Int)
    }

    private let lock = NSLock()
    private let pid: pid_t
    private let interrupted: @Sendable (MacOSInterruption) -> Void
    private let post: @Sendable (CGEvent, pid_t) -> Void
    private var held: [(Int, CGEvent)] = []
    private var tap: CFMachPort?
    private var loop: CFRunLoop?
    private var stopped = false
    private var interruption: MacOSInterruption?

    init(pid: pid_t, interrupted: @escaping @Sendable (MacOSInterruption) -> Void,
         post: @escaping @Sendable (CGEvent, pid_t) -> Void = { $0.postToPid($1) }) {
        self.pid = pid
        self.interrupted = interrupted
        self.post = post
    }

    func start() async -> Bool {
        await withCheckedContinuation { ready in
            Thread.detachNewThread { [self] in
                let mask = CGEventMask(1) << CGEventType.keyDown.rawValue
                guard CGPreflightListenEventAccess(),
                      let port = CGEvent.tapCreate(tap: .cgSessionEventTap, place: .headInsertEventTap,
                        options: .listenOnly, eventsOfInterest: mask, callback: { _, type, event, context in
                            if let context {
                                Unmanaged<MacOSEscapeInterlock>.fromOpaque(context).takeUnretainedValue()
                                    .receive(type, event: event)
                            }
                            return Unmanaged.passUnretained(event)
                        }, userInfo: Unmanaged.passUnretained(self).toOpaque()),
                      let source = CFMachPortCreateRunLoopSource(kCFAllocatorDefault, port, 0),
                      let current = CFRunLoopGetCurrent() else {
                    ready.resume(returning: false)
                    return
                }
                CFRunLoopAddSource(current, source, .defaultMode)
                let armed = lock.withLock {
                    guard !stopped else { return false }
                    tap = port
                    loop = current
                    CGEvent.tapEnable(tap: port, enable: true)
                    return CGEvent.tapIsEnabled(tap: port)
                }
                ready.resume(returning: armed)
                if armed { CFRunLoopRun() }
                CFMachPortInvalidate(port)
                lock.withLock { tap = nil; loop = nil }
            }
        }
    }

    func receive(_ type: CGEventType, event: CGEvent) {
        if type == .keyDown, event.getIntegerValueField(.keyboardEventKeycode) == 53,
           event.getIntegerValueField(.eventSourceUserData) != InputInterlockState.syntheticTag {
            abort(.userEscape)
        } else if type == .tapDisabledByTimeout || type == .tapDisabledByUserInput {
            abort(.tccRevoked)
        }
    }

    func send(_ event: CGEvent, balance: Balance = .none, authorized: () -> Bool,
              tapIsLive: ((CFMachPort?) -> Bool)? = nil) -> Bool {
        lock.withLock {
            guard !stopped, interruption == nil else { return false }
            guard authorized() else { interruptLocked(.kill); return false }
            let enabled = tapIsLive?(tap) ?? tap.map { CGEvent.tapIsEnabled(tap: $0) } ?? false
            guard enabled else { interruptLocked(.tccRevoked); return false }
            switch balance {
            case .none: break
            case .hold(let key, let release):
                held.removeAll { $0.0 == key }
                held.append((key, release))
            case .release(let key): held.removeAll { $0.0 == key }
            }
            post(event, pid)
            return true
        }
    }

    func abort(_ reason: MacOSInterruption) { lock.withLock { interruptLocked(reason) } }

    private func interruptLocked(_ reason: MacOSInterruption) {
        guard !stopped, interruption == nil else { return }
        interruption = reason
        releaseLocked()
        interrupted(reason)
    }

    private func releaseLocked() {
        for (_, event) in held.reversed() { post(event, pid) }
        held.removeAll()
    }

    /// Returns the final state while atomically disarming further callbacks.
    @discardableResult
    func close() -> MacOSInterruption? {
        lock.withLock {
            stopped = true
            releaseLocked()
            if let loop {
                // Queue a stop even when startup has armed the port but has
                // yet to enter CFRunLoopRun.
                CFRunLoopPerformBlock(loop, CFRunLoopMode.defaultMode.rawValue) { CFRunLoopStop(loop) }
                CFRunLoopWakeUp(loop)
            }
            return interruption
        }
    }
}
