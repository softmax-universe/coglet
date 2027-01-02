import AppKit
import ApplicationServices
import Carbon
import SoftmaxCore

/// `macos.ax_*` and `macos.step` for the router, under the Mouse, Keyboard & UI Control switch.
/// No step asks: the person takes over by using the mouse or keyboard, or stops with Esc twice or Stop.
@MainActor final class MacOSUIControl: SoftmaxPlugin, UIControlling {
    let descriptor = ComputerUseCapability.control.descriptor
    private let reader = MacOSAXReader()
    private let hud = MacOSUIHUD()
    private var interlock: MacOSUIInterlock?
    private var watching = false
    private var stoppedTurn: String?
    private var blockedUntil: TimeInterval = 0
    private var idle: Task<Void, Never>?
    /// The router turn under way.
    var currentTurn: () -> String? = { nil }
    /// Cancels that turn and what it queued.
    var onPanic: () -> Void = {}

    init() { hud.stop = { [weak self] in self?.panic() } }

    func activate() {}
    func deactivate() { end() }

    func panic() {
        stoppedTurn = currentTurn()
        // A call that names no turn cannot be told apart, so all are refused for a moment.
        blockedUntil = ProcessInfo.processInfo.systemUptime + 5
        end()
        onPanic()
    }

    private func end() {
        idle?.cancel()
        interlock?.stop()
        interlock = nil
        hud.hide()
    }

    // MARK: - Reading

    private func pid(of bundleID: String?) throws -> pid_t {
        if let bundleID {
            guard let app = NSRunningApplication.runningApplications(withBundleIdentifier: bundleID).first else {
                throw AXRefusal("NotRunning")
            }
            return app.processIdentifier
        }
        guard let front = NSWorkspace.shared.frontmostApplication?.processIdentifier else { throw AXRefusal("NoWindow") }
        return front
    }

    func snapshot(app: String?) async throws -> AXSnapshot {
        try await reader.snapshot(pid: pid(of: app))
    }

    private static func answer(_ snapshot: AXSnapshot, _ nodes: [AXElementNode], cut: Bool) -> [String: Any] {
        let bounded = AXTree.bounded(nodes)
        return ["app": snapshot.app, "bundle_id": snapshot.bundleID, "window": AXTree.clip(snapshot.window, 200),
                "elements": bounded.nodes, "truncated": cut || bounded.truncated]
    }

    static func failure(_ error: Error) -> [String: Any] {
        let code = (error as? AXRefusal)?.code ?? (error is CancellationError ? "Cancelled" : "Unavailable")
        let notes = ["NoAccessibility": "Softmax needs Accessibility access, under Settings, Permissions.",
                     "SecureInput": "A password is being typed somewhere, so nothing is read or controlled.",
                     "UserTookOver": "The person used the mouse or keyboard, so the step was stopped part way. Look again before going on.",
                     "UserActive": "The person is using the Mac. Try again later.",
                     "Stopped": "The person pressed stop. Do not control the Mac again in this turn.",
                     "StaleElement": "That id is from an older snapshot. Take a new one."]
        return ["error": code, "note": notes[code] ?? "Not allowed or not possible."]
    }

    func tree(app: String?) async -> [String: Any] {
        do {
            let snapshot = try await snapshot(app: app)
            return Self.answer(snapshot, snapshot.nodes, cut: snapshot.truncated)
        } catch { return Self.failure(error) }
    }

    func query(app: String?, text: String?, role: String?, limit: Int) async -> [String: Any] {
        do {
            let snapshot = try await snapshot(app: app)
            let found = AXTree.query(snapshot.nodes, text: text, role: role, limit: limit)
            return Self.answer(snapshot, found, cut: snapshot.truncated)
        } catch { return Self.failure(error) }
    }

    // MARK: - Acting

    /// Opens or keeps the take-back watch and the pill, and waits while the person is busy.
    private func begin(_ summary: String) async throws -> MacOSUIInterlock {
        let turn = currentTurn()
        guard turn.map({ $0 != stoppedTurn }) ?? (ProcessInfo.processInfo.systemUptime >= blockedUntil) else {
            throw AXRefusal("Stopped")
        }
        guard AXIsProcessTrusted() else { throw AXRefusal("NoAccessibility") }
        idle?.cancel()
        let active: MacOSUIInterlock
        if let interlock, !interlock.isStopped { active = interlock }
        else {
            active = MacOSUIInterlock(panic: { [weak self] in Task { @MainActor [weak self] in self?.panic() } })
            interlock = active
            watching = await active.listen()
        }
        hud.show(summary, watching: watching)
        let deadline = ContinuousClock.now.advanced(by: .seconds(10))
        while active.mustYield {
            guard ContinuousClock.now < deadline else { throw AXRefusal("UserActive") }
            try await Task.sleep(for: .milliseconds(100))
        }
        guard !active.isStopped else { throw AXRefusal("Stopped") }
        return active
    }

    /// The pill and the watch stay a while, so that stopping also works between steps.
    private func settleSoon() {
        idle?.cancel()
        idle = Task { [weak self] in
            try? await Task.sleep(for: .seconds(20))
            if !Task.isCancelled { self?.end() }
        }
    }

    func action(element: String, action: String, value: String?) async -> [String: Any] {
        defer { settleSoon() }
        do {
            let interlock = try await begin(action == "AXSetValue" ? "set value" : String(action.dropFirst(2)).lowercased())
            let mark = interlock.mark
            if let frame = await reader.frame(of: element) { hud.highlight(frame) }
            try await reader.perform(element, action: action, value: value, interlock: interlock, since: mark)
            return ["done": action]
        } catch { return Self.failure(error) }
    }

    func step(_ step: UIStep) async -> [String: Any] {
        defer { settleSoon() }
        do {
            if step.action == .wait_settle { return ["done": "wait_settle", "settled": try await waitSettle()] }
            let interlock = try await begin(step.summary)
            defer { interlock.release() }
            var start: CGPoint?, end: CGPoint?
            if let target = step.target { start = try await location(target) }
            if let destination = step.destination { end = try await location(destination) }
            // A scroll with no target goes to whatever is under the pointer, so that is checked too.
            if step.action == .scroll, start == nil {
                guard let pointer = CGEvent(source: nil)?.location else { throw AXRefusal("UnknownTarget") }
                start = pointer
            }
            // Both ends are checked before the ring is drawn over them.
            for point in [start, end].compactMap({ $0 }) { try await reader.checkPoint(point) }
            for point in [start, end].compactMap({ $0 }) {
                hud.highlight(CGRect(x: point.x - 16, y: point.y - 16, width: 32, height: 32))
            }
            try await perform(step, interlock, reader: reader, start: start, end: end)
            return ["done": step.action.rawValue]
        } catch { return Self.failure(error) }
    }

    /// Until two looks at the front window's elements match, for at most about three seconds.
    /// An Accessibility walk can outlast `FrameSettleSampler`'s 250 ms, so only its fingerprint is used.
    private func waitSettle() async throws -> Bool {
        let target = try pid(of: nil)
        let deadline = ContinuousClock.now.advanced(by: .seconds(3))
        var last: UInt64?
        repeat {
            let snapshot = try await reader.snapshot(pid: target, publish: false)
            let text = snapshot.nodes.map { "\($0.role)|\($0.title)|\($0.value)|\(String(describing: $0.frame))" }
            let fingerprint = FrameSettleSampler.dataFingerprint(Data(text.joined(separator: "\n").utf8))
            if fingerprint == last { return true }
            last = fingerprint
            try await Task.sleep(for: .milliseconds(150))
        } while ContinuousClock.now < deadline
        return false
    }

    private func location(_ point: UIPoint) async throws -> CGPoint {
        switch point {
        case .element(let id): return try await reader.center(of: id)
        case .display(let id, let x, let y):
            let display = id ?? CGMainDisplayID()
            guard CGDisplayIsActive(display) != 0 else { throw AXRefusal("NoDisplay") }
            let bounds = CGDisplayBounds(display)
            return CGPoint(x: bounds.minX + (bounds.width - 1) * CGFloat(x) / 10_000,
                           y: bounds.minY + (bounds.height - 1) * CGFloat(y) / 10_000)
        }
    }
}
