import CoreGraphics
import Foundation
import SoftmaxCore

/// The human take-back of autonomous input. A listen-only tap on its own run loop sees the person's
/// mouse and keyboard: any of it pauses Softmax, and Escape twice stops it. Softmax's own events carry
/// `InputInterlockState.syntheticTag` and are ignored. Without Input Monitoring there is no tap, and
/// the Stop button is the way to stop.
final class MacOSUIInterlock: @unchecked Sendable {
    private let lock = NSLock()
    private var state = InputInterlockState()
    private var held: [(Int, CGEvent)] = []
    private var stopped = false
    private var tap: CFMachPort?
    private var loop: CFRunLoop?
    private let panic: @Sendable () -> Void
    private let post: @Sendable (CGEvent) -> Void
    private let clock: @Sendable () -> TimeInterval

    init(panic: @escaping @Sendable () -> Void,
         post: @escaping @Sendable (CGEvent) -> Void = { $0.post(tap: .cghidEventTap) },
         clock: @escaping @Sendable () -> TimeInterval = { ProcessInfo.processInfo.systemUptime }) {
        self.panic = panic
        self.post = post
        self.clock = clock
    }

    var isStopped: Bool { lock.withLock { stopped } }
    var mustYield: Bool { lock.withLock { state.mustYield(at: clock()) } }

    /// False when the person's input cannot be watched. That is no failure: nothing else depends on it.
    @discardableResult
    func listen(permitted: Bool = CGPreflightListenEventAccess()) async -> Bool {
        guard permitted else { return false }
        return await withCheckedContinuation { ready in
            Thread.detachNewThread { [self] in
                let types: [CGEventType] = [.keyDown, .flagsChanged, .leftMouseDown, .rightMouseDown, .otherMouseDown,
                                            .mouseMoved, .leftMouseDragged, .rightMouseDragged, .scrollWheel]
                let mask = types.reduce(CGEventMask(0)) { $0 | CGEventMask(1) << $1.rawValue }
                guard let port = CGEvent.tapCreate(tap: .cgSessionEventTap, place: .headInsertEventTap,
                        options: .listenOnly, eventsOfInterest: mask, callback: { _, type, event, context in
                            if let context {
                                Unmanaged<MacOSUIInterlock>.fromOpaque(context).takeUnretainedValue()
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
                    return true
                }
                ready.resume(returning: armed)
                if armed { CFRunLoopRun() }
                CFMachPortInvalidate(port)
                lock.withLock { tap = nil; loop = nil }
            }
        }
    }

    func receive(_ type: CGEventType, event: CGEvent) {
        if type == .tapDisabledByTimeout || type == .tapDisabledByUserInput {
            lock.withLock { if let tap { CGEvent.tapEnable(tap: tap, enable: true) } }
            return
        }
        let escape = type == .keyDown
            && event.getIntegerValueField(.keyboardEventKeycode) == InputInterlockState.escapeKeyCode
            && event.getIntegerValueField(.keyboardEventAutorepeat) == 0
        let verdict = lock.withLock {
            let verdict = state.receive(tag: event.getIntegerValueField(.eventSourceUserData),
                                        escapeDown: escape, at: clock())
            if verdict != .synthetic { releaseLocked() }
            return verdict
        }
        if verdict == .panic { stop(); panic() }
    }

    /// Posts one tagged event, unless stopped or the person is using the Mac. `release` is posted
    /// for a held key or button if the step is interrupted before it lets go itself.
    func send(_ event: CGEvent, hold: (key: Int, release: CGEvent)? = nil, letsGo: Int? = nil) -> Bool {
        lock.withLock {
            guard !stopped, !state.mustYield(at: clock()) else { releaseLocked(); return false }
            event.setIntegerValueField(.eventSourceUserData, value: InputInterlockState.syntheticTag)
            if let hold {
                hold.release.setIntegerValueField(.eventSourceUserData, value: InputInterlockState.syntheticTag)
                held.removeAll { $0.0 == hold.key }
                held.append((hold.key, hold.release))
            }
            if let letsGo { held.removeAll { $0.0 == letsGo } }
            post(event)
            return true
        }
    }

    func release() { lock.withLock { releaseLocked() } }

    private func releaseLocked() {
        for (_, event) in held.reversed() { post(event) }
        held.removeAll()
    }

    func stop() {
        lock.withLock {
            stopped = true
            releaseLocked()
            if let loop {
                CFRunLoopPerformBlock(loop, CFRunLoopMode.defaultMode.rawValue) { CFRunLoopStop(loop) }
                CFRunLoopWakeUp(loop)
            }
        }
    }
}
