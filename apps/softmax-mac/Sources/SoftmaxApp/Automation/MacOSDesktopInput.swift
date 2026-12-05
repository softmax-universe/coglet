import AppKit
import ApplicationServices
import Carbon
import SoftmaxRuntime

struct MacOSStepTarget {
    let identity: MacOSProcessIdentity
    let keyboardFocus: AXUIElement?
    let points: [CGPoint]
    let hits: [AXUIElement]
}

@MainActor
struct MacOSDesktopInput {
    let targets: MacOSTargetValidator

    func prepare(_ step: MacOSStep) throws -> MacOSStepTarget {
        let target = try targets.target(step.target)
        guard AXIsProcessTrusted(), CGPreflightListenEventAccess(), CGPreflightPostEventAccess(),
              !IsSecureEventInputEnabled(), isFrontmost(target) else { throw ExtensionSurfaceFailure.permissionDenied }
        let points: [CGPoint]
        switch step.input {
        case .click(_, let point), .scroll(let point, _): points = [try point.location()]
        case .drag(let start, let end): points = [try start.location(), try end.location()]
        case .text, .chord: points = []
        }
        let focus = try focusedElement(target, required: points.isEmpty)
        let hits = try points.map { try hit($0, in: target) }
        return MacOSStepTarget(identity: target, keyboardFocus: points.isEmpty ? focus : nil, points: points, hits: hits)
    }

    func execute(_ step: MacOSStep, target: MacOSStepTarget, interlock: MacOSEscapeInterlock,
                 authorized: @escaping @Sendable () -> Bool) async throws {
        guard let source = CGEventSource(stateID: .privateState) else { throw ExtensionSurfaceFailure.unavailable }
        // Refresh signed process identity, display geometry and AX focus/hit
        // after the person approves, before any input can be posted.
        guard isFrontmost(target.identity) else {
            interlock.abort(.focusLost)
            throw ExtensionSurfaceFailure.cancelled
        }
        let current = try prepare(step)
        guard target.identity == current.identity, target.points == current.points,
              target.hits.count == current.hits.count,
              zip(target.hits, current.hits).allSatisfy({ CFEqual($0.0, $0.1) }),
              sameElement(target.keyboardFocus, current.keyboardFocus) else {
            throw ExtensionSurfaceFailure.permissionDenied
        }

        func send(_ event: CGEvent?, at point: CGPoint? = nil, balance: MacOSEscapeInterlock.Balance = .none) throws {
            guard let event else { throw ExtensionSurfaceFailure.unavailable }
            guard !Task.isCancelled, authorized() else {
                interlock.abort(.kill)
                throw ExtensionSurfaceFailure.cancelled
            }
            guard AXIsProcessTrusted(), CGPreflightListenEventAccess(), CGPreflightPostEventAccess() else {
                interlock.abort(.tccRevoked)
                throw ExtensionSurfaceFailure.cancelled
            }
            guard isFrontmost(target.identity) else {
                interlock.abort(.focusLost)
                throw ExtensionSurfaceFailure.cancelled
            }
            guard !IsSecureEventInputEnabled() else { throw ExtensionSurfaceFailure.permissionDenied }
            let focus = try focusedElement(target.identity, required: target.keyboardFocus != nil)
            if let point {
                let element = try hit(point, in: target.identity)
                for (approvedPoint, approvedHit) in zip(target.points, target.hits) where approvedPoint == point {
                    guard CFEqual(element, approvedHit) else { throw ExtensionSurfaceFailure.permissionDenied }
                }
            } else if !sameElement(target.keyboardFocus, focus) {
                interlock.abort(.focusLost)
                throw ExtensionSurfaceFailure.cancelled
            }
            // AX queries can block across processes. Recheck focus and secure
            // input after those queries as well and address the event to the PID.
            guard isFrontmost(target.identity), !IsSecureEventInputEnabled() else {
                interlock.abort(.focusLost)
                throw ExtensionSurfaceFailure.cancelled
            }
            guard interlock.send(event, balance: balance, authorized: authorized) else {
                throw ExtensionSurfaceFailure.cancelled
            }
        }

        func mouse(_ type: CGEventType, _ point: CGPoint, count: Int) -> CGEvent? {
            let event = CGEvent(mouseEventSource: source, mouseType: type, mouseCursorPosition: point, mouseButton: .left)
            event?.setIntegerValueField(.mouseEventClickState, value: Int64(count))
            return event
        }

        switch step.input {
        case .click(let count, _):
            let point = target.points[0]
            for click in 1...count {
                guard let release = mouse(.leftMouseUp, point, count: click) else { throw ExtensionSurfaceFailure.unavailable }
                try send(mouse(.leftMouseDown, point, count: click), at: point, balance: .hold(-1, release))
                try await Task.sleep(for: .milliseconds(20))
                try send(release, at: point, balance: .release(-1))
                if click < count { try await Task.sleep(for: .milliseconds(30)) }
            }
        case .scroll(_, let delta):
            let point = target.points[0]
            let event = CGEvent(scrollWheelEvent2Source: source, units: .pixel, wheelCount: 1,
                                wheel1: Int32(delta), wheel2: 0, wheel3: 0)
            event?.location = point
            try send(event, at: point)
        case .drag:
            let start = target.points[0]
            let end = target.points[1]
            guard let release = mouse(.leftMouseUp, start, count: 1) else { throw ExtensionSurfaceFailure.unavailable }
            try send(mouse(.leftMouseDown, start, count: 1), at: start, balance: .hold(-1, release))
            for index in 1...12 {
                try await Task.sleep(for: .milliseconds(16))
                let fraction = CGFloat(index) / 12
                let point = index == 12 ? end : CGPoint(x: start.x + (end.x - start.x) * fraction,
                                                       y: start.y + (end.y - start.y) * fraction)
                guard let release = mouse(.leftMouseUp, point, count: 1) else { throw ExtensionSurfaceFailure.unavailable }
                try send(mouse(.leftMouseDragged, point, count: 1), at: point, balance: .hold(-1, release))
            }
            try send(mouse(.leftMouseUp, end, count: 1), at: end, balance: .release(-1))
        case .text(let text):
            for scalar in text.unicodeScalars {
                let units = Array(String(scalar).utf16)
                guard let down = CGEvent(keyboardEventSource: source, virtualKey: 0, keyDown: true),
                      let up = CGEvent(keyboardEventSource: source, virtualKey: 0, keyDown: false) else {
                    throw ExtensionSurfaceFailure.unavailable
                }
                down.flags = []
                up.flags = []
                units.withUnsafeBufferPointer {
                    down.keyboardSetUnicodeString(stringLength: $0.count, unicodeString: $0.baseAddress)
                    up.keyboardSetUnicodeString(stringLength: $0.count, unicodeString: $0.baseAddress)
                }
                try send(down, balance: .hold(0, up))
                try send(up, balance: .release(0))
                try await Task.sleep(for: .milliseconds(8))
            }
        case .chord(let key, let modifiers, _):
            try await chord(key, modifiers: modifiers, source: source) { try send($0, balance: $1) }
        }
    }

    private func chord(_ key: CGKeyCode, modifiers: [MacOSStep.Modifier], source: CGEventSource,
                       send: (CGEvent?, MacOSEscapeInterlock.Balance) throws -> Void) async throws {
        var flags: CGEventFlags = []
        var releases: [(CGKeyCode, CGEvent)] = []
        for modifier in modifiers {
            guard let down = CGEvent(keyboardEventSource: source, virtualKey: modifier.code, keyDown: true),
                  let up = CGEvent(keyboardEventSource: source, virtualKey: modifier.code, keyDown: false) else {
                throw ExtensionSurfaceFailure.unavailable
            }
            up.type = .flagsChanged
            up.flags = flags
            flags.insert(modifier.flag)
            down.type = .flagsChanged
            down.flags = flags
            try send(down, .hold(Int(modifier.code), up))
            releases.append((modifier.code, up))
        }
        guard let down = CGEvent(keyboardEventSource: source, virtualKey: key, keyDown: true),
              let up = CGEvent(keyboardEventSource: source, virtualKey: key, keyDown: false) else {
            throw ExtensionSurfaceFailure.unavailable
        }
        down.flags = flags
        up.flags = flags
        try send(down, .hold(Int(key), up))
        try await Task.sleep(for: .milliseconds(20))
        try send(up, .release(Int(key)))
        for (modifier, release) in releases.reversed() { try send(release, .release(Int(modifier))) }
    }

    private func isFrontmost(_ target: MacOSProcessIdentity) -> Bool {
        guard let app = NSWorkspace.shared.frontmostApplication else { return false }
        return !app.isTerminated && app.processIdentifier == target.pid
            && app.bundleIdentifier == target.bundleID && app.launchDate == target.startTime
    }

    private func sameElement(_ first: AXUIElement?, _ second: AXUIElement?) -> Bool {
        if let first, let second { return CFEqual(first, second) }
        return first == nil && second == nil
    }

    private func focusedElement(_ target: MacOSProcessIdentity, required: Bool) throws -> AXUIElement? {
        let axApp = AXUIElementCreateApplication(target.pid)
        AXUIElementSetMessagingTimeout(axApp, 0.15)
        var value: CFTypeRef?
        let result = AXUIElementCopyAttributeValue(axApp, kAXFocusedUIElementAttribute as CFString, &value)
        if !required && (result == .noValue || result == .attributeUnsupported) { return nil }
        guard result == .success, let value, CFGetTypeID(value) == AXUIElementGetTypeID() else {
            throw ExtensionSurfaceFailure.permissionDenied
        }
        let element = unsafeDowncast(value, to: AXUIElement.self)
        try check(element, pid: target.pid)
        return element
    }

    private func hit(_ point: CGPoint, in target: MacOSProcessIdentity) throws -> AXUIElement {
        let system = AXUIElementCreateSystemWide()
        AXUIElementSetMessagingTimeout(system, 0.15)
        var element: AXUIElement?
        guard AXUIElementCopyElementAtPosition(system, Float(point.x), Float(point.y), &element) == .success,
              let element else { throw ExtensionSurfaceFailure.permissionDenied }
        try check(element, pid: target.pid)
        return element
    }

    private func check(_ element: AXUIElement, pid: pid_t) throws {
        var current = element
        for _ in 0..<24 {
            AXUIElementSetMessagingTimeout(current, 0.15)
            var elementPID: pid_t = 0
            guard AXUIElementGetPid(current, &elementPID) == .success, elementPID == pid,
                  let role = try attribute(current, kAXRoleAttribute) as? String else {
                throw ExtensionSurfaceFailure.permissionDenied
            }
            let subrole = try attribute(current, kAXSubroleAttribute) as? String ?? ""
            let protected = try attribute(current, "AXProtectedContent") as? Bool == true
            guard !protected, !Self.secureMarker(role), !Self.secureMarker(subrole) else {
                throw ExtensionSurfaceFailure.permissionDenied
            }
            if role == kAXApplicationRole { return }
            for name in [kAXIdentifierAttribute, kAXTitleAttribute, kAXDescriptionAttribute, kAXHelpAttribute] {
                if let label = try attribute(current, name) as? String, Self.secureMarker(label) {
                    throw ExtensionSurfaceFailure.permissionDenied
                }
            }
            guard let parent = try attribute(current, kAXParentAttribute), CFGetTypeID(parent) == AXUIElementGetTypeID() else {
                throw ExtensionSurfaceFailure.permissionDenied
            }
            current = unsafeDowncast(parent, to: AXUIElement.self)
        }
        throw ExtensionSurfaceFailure.permissionDenied
    }

    static func secureMarker(_ value: String) -> Bool {
        let normalized = value.lowercased()
        return ["axsecuretextfield", "password", "passcode", "passkey", "keychain", "authentication", "verification code"]
            .contains { normalized.contains($0) }
    }

    private func attribute(_ element: AXUIElement, _ attribute: String) throws -> CFTypeRef? {
        var value: CFTypeRef?
        switch AXUIElementCopyAttributeValue(element, attribute as CFString, &value) {
        case .success: return value
        case .noValue, .attributeUnsupported, .notImplemented: return nil
        default: throw ExtensionSurfaceFailure.permissionDenied
        }
    }
}
