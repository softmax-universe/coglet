import AppKit
import ApplicationServices
import Carbon
import SoftmaxCore

struct AXSnapshot: Sendable {
    let app: String
    let bundleID: String
    let window: String
    let nodes: [AXElementNode]
    let truncated: Bool
}

struct AXRefusal: Error, Sendable {
    let code: String
    init(_ code: String) { self.code = code }
}

/// All Accessibility IPC, on its own executor and never on the main actor. A hung app costs at most
/// the messaging timeout per message and the walk has a deadline.
actor MacOSAXReader {
    static let maxNodes = 600
    private static let maxDepth = 30
    private var elements: [String: AXUIElement] = [:]
    private var generation = 0
    private let privacy = PrivateWindowPolicy()

    /// Refuses secure prompts, Softmax, password managers, private windows and secure input.
    func check(pid: pid_t, title: String = "") throws {
        guard AXIsProcessTrusted() else { throw AXRefusal("NoAccessibility") }
        let bundleID = NSRunningApplication(processIdentifier: pid)?.bundleIdentifier
        if let refusal = UIControlPolicy.refusal(bundleID: bundleID, isSoftmaxProcess: pid == getpid(),
                                                 secureInput: IsSecureEventInputEnabled()) {
            throw AXRefusal(refusal)
        }
        if privacy.isPrivate(bundleID: bundleID ?? "", windowTitle: title) { throw AXRefusal("PrivateWindow") }
    }

    /// A new snapshot of the app's focused window and menu bar. Earlier element ids stop working.
    func snapshot(pid: pid_t, publish: Bool = true) throws -> AXSnapshot {
        try check(pid: pid)
        let app = AXUIElementCreateApplication(pid)
        AXUIElementSetMessagingTimeout(app, 0.25)
        let window = element(app, kAXFocusedWindowAttribute) ?? element(app, kAXMainWindowAttribute)
        let windowTitle = window.map { string($0, kAXTitleAttribute) } ?? ""
        try check(pid: pid, title: windowTitle)
        if publish { generation += 1; elements = [:] }
        var nodes: [AXElementNode] = []
        var truncated = false
        let deadline = ContinuousClock.now.advanced(by: .seconds(3))
        // A menu bar or Dock app may have no window: its children are then the roots.
        // Last is walked first: the menu bar is short, and a large window must not crowd it out.
        var stack: [(AXUIElement, Int)] = [window, element(app, kAXMenuBarAttribute)]
            .compactMap { $0.map { ($0, 0) } }
        if window == nil { stack += children(app).reversed().map { ($0, 0) } }
        var visited = Set<CFHashCode>()
        while case let (current, depth)? = stack.popLast() {
            if nodes.count >= Self.maxNodes || ContinuousClock.now >= deadline { truncated = true; break }
            try Task.checkCancellation()
            guard visited.insert(CFHash(current)).inserted else { continue }
            AXUIElementSetMessagingTimeout(current, 0.25)
            let role = string(current, kAXRoleAttribute)
            guard !role.isEmpty else { continue }
            let id = "e\(generation).\(nodes.count + 1)"
            let secure = isSecure(current, role: role)
            var names: CFArray?
            AXUIElementCopyActionNames(current, &names)
            if publish { elements[id] = current }
            nodes.append(AXElementNode(id: id, depth: depth, role: role,
                title: string(current, kAXTitleAttribute), label: string(current, kAXDescriptionAttribute),
                value: secure ? "" : string(current, kAXValueAttribute),
                identifier: string(current, kAXIdentifierAttribute),
                enabled: attribute(current, kAXEnabledAttribute) as? Bool ?? true,
                frame: frame(current), actions: (names as? [String] ?? []).filter { UIControlCore.axActions.contains($0) }))
            // Closed menus hold hundreds of items; the bar's titles are enough to open one.
            if depth < Self.maxDepth, role != kAXMenuBarItemRole as String || isOpen(current) {
                stack += children(current).reversed().map { ($0, depth + 1) }
            }
        }
        return AXSnapshot(app: NSRunningApplication(processIdentifier: pid)?.localizedName ?? "",
            bundleID: NSRunningApplication(processIdentifier: pid)?.bundleIdentifier ?? "",
            window: windowTitle, nodes: nodes, truncated: truncated)
    }

    private func isOpen(_ item: AXUIElement) -> Bool { attribute(item, kAXSelectedAttribute) as? Bool ?? false }

    /// The element of the last snapshot, checked again now, with its current frame.
    private func resolve(_ id: String) throws -> (element: AXUIElement, pid: pid_t) {
        guard let found = elements[id] else { throw AXRefusal("StaleElement") }
        var pid: pid_t = 0
        guard AXUIElementGetPid(found, &pid) == .success else { throw AXRefusal("StaleElement") }
        try check(pid: pid, title: element(found, kAXWindowAttribute).map { string($0, kAXTitleAttribute) } ?? "")
        if isSecure(found, role: string(found, kAXRoleAttribute)) { throw AXRefusal("SecureField") }
        return (found, pid)
    }

    func center(of id: String) throws -> CGPoint {
        guard let frame = frame(try resolve(id).element), !frame.isEmpty else { throw AXRefusal("NoBounds") }
        return CGPoint(x: frame.midX, y: frame.midY)
    }

    func frame(of id: String) -> CGRect? { elements[id].flatMap { frame($0) } }

    func perform(_ id: String, action: String, value: String?, interlock: MacOSUIInterlock, since mark: Int) throws {
        try interlock.act(since: mark, resolve: { try resolve(id).element }) {
            try mutate($0, action: action, value: value)
        }
    }

    private func mutate(_ target: AXUIElement, action: String, value: String?) throws {
        let result: AXError
        switch action {
        case "AXSetValue": result = AXUIElementSetAttributeValue(target, kAXValueAttribute as CFString, (value ?? "") as CFString)
        case "AXFocus": result = AXUIElementSetAttributeValue(target, kAXFocusedAttribute as CFString, NSNumber(value: true))
        default: result = AXUIElementPerformAction(target, action as CFString)
        }
        // An action that opens a modal dialog answers only after the timeout.
        guard result == .success || result == .cannotComplete else { throw AXRefusal("ActionFailed") }
    }

    /// Whatever is under the point must be allowed: menu bar, Dock and other apps' windows included.
    func checkPoint(_ point: CGPoint) throws {
        let system = AXUIElementCreateSystemWide()
        AXUIElementSetMessagingTimeout(system, 0.25)
        var hit: AXUIElement?
        var pid: pid_t = 0
        guard AXIsProcessTrusted() else { throw AXRefusal("NoAccessibility") }
        guard AXUIElementCopyElementAtPosition(system, Float(point.x), Float(point.y), &hit) == .success,
              let hit, AXUIElementGetPid(hit, &pid) == .success else { throw AXRefusal("UnknownTarget") }
        try check(pid: pid, title: element(hit, kAXWindowAttribute).map { string($0, kAXTitleAttribute) } ?? "")
        if isSecure(hit, role: string(hit, kAXRoleAttribute)) { throw AXRefusal("SecureField") }
    }

    /// Keys go to the focused element, which is not always in the front app (Spotlight).
    func checkKeyboard(frontmost: pid_t) throws {
        try check(pid: frontmost)
        let system = AXUIElementCreateSystemWide()
        AXUIElementSetMessagingTimeout(system, 0.25)
        var value: CFTypeRef?
        let status = AXUIElementCopyAttributeValue(system, kAXFocusedUIElementAttribute as CFString, &value)
        let focused = try Self.focusTarget(status, value)
        var pid: pid_t = 0
        guard AXUIElementGetPid(focused, &pid) == .success else { throw AXRefusal("UnknownTarget") }
        try check(pid: pid, title: element(focused, kAXWindowAttribute).map { string($0, kAXTitleAttribute) } ?? "")
        if isSecure(focused, role: string(focused, kAXRoleAttribute)) { throw AXRefusal("SecureField") }
    }

    /// Without the focused element it is unknown where keys would go, a private window perhaps.
    static func focusTarget(_ status: AXError, _ value: CFTypeRef?) throws -> AXUIElement {
        guard status == .success, let value, CFGetTypeID(value) == AXUIElementGetTypeID() else {
            throw AXRefusal("UnknownTarget")
        }
        return unsafeDowncast(value, to: AXUIElement.self)
    }

    private func isSecure(_ target: AXUIElement, role: String) -> Bool {
        role == "AXSecureTextField" || string(target, kAXSubroleAttribute) == "AXSecureTextField"
            || attribute(target, "AXProtectedContent") as? Bool == true
    }

    private func attribute(_ target: AXUIElement, _ name: String) -> CFTypeRef? {
        var value: CFTypeRef?
        return AXUIElementCopyAttributeValue(target, name as CFString, &value) == .success ? value : nil
    }

    private func string(_ target: AXUIElement, _ name: String) -> String {
        let value = attribute(target, name)
        if let text = value as? String { return AXTree.clip(text, 500) }
        return (value as? NSNumber)?.stringValue ?? ""
    }

    private func element(_ target: AXUIElement, _ name: String) -> AXUIElement? {
        guard let value = attribute(target, name), CFGetTypeID(value) == AXUIElementGetTypeID() else { return nil }
        return unsafeDowncast(value, to: AXUIElement.self)
    }

    private func children(_ target: AXUIElement) -> [AXUIElement] {
        attribute(target, kAXChildrenAttribute) as? [AXUIElement] ?? []
    }

    private func frame(_ target: AXUIElement) -> CGRect? {
        guard let position = attribute(target, kAXPositionAttribute), CFGetTypeID(position) == AXValueGetTypeID(),
              let extent = attribute(target, kAXSizeAttribute), CFGetTypeID(extent) == AXValueGetTypeID() else { return nil }
        var origin = CGPoint.zero
        var size = CGSize.zero
        guard AXValueGetValue(unsafeDowncast(position, to: AXValue.self), .cgPoint, &origin),
              AXValueGetValue(unsafeDowncast(extent, to: AXValue.self), .cgSize, &size) else { return nil }
        return CGRect(origin: origin, size: size)
    }
}
