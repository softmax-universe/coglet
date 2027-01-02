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
    /// The app alone. Each element is also judged by `admit` before it is acted on.
    func check(pid: pid_t) throws {
        guard AXIsProcessTrusted() else { throw AXRefusal("NoAccessibility") }
        guard let running = NSRunningApplication(processIdentifier: pid) else { throw AXRefusal("UnknownTarget") }
        let bundleID = running.bundleIdentifier
        if let refusal = UIControlPolicy.refusal(bundleID: bundleID, isSoftmaxProcess: pid == getpid(),
                                                 secureInput: IsSecureEventInputEnabled()) {
            throw AXRefusal(refusal)
        }
        if privacy.isPrivate(bundleID: bundleID ?? "", windowTitle: "") { throw AXRefusal("PrivateWindow") }
    }

    /// A new snapshot of the app's focused window and menu bar. Earlier element ids stop working.
    func snapshot(pid: pid_t, publish: Bool = true) throws -> AXSnapshot {
        try check(pid: pid)
        let app = AXUIElementCreateApplication(pid)
        AXUIElementSetMessagingTimeout(app, 0.25)
        let bundleID = NSRunningApplication(processIdentifier: pid)?.bundleIdentifier ?? ""
        var window: AXUIElement?
        for name in [kAXFocusedWindowAttribute, kAXMainWindowAttribute] {
            switch Self.read(Self.copy(app, name), Self.asElement) {
            case .value(let found): window = found
            case .absent: continue
            case .failed: throw AXRefusal("UnknownTarget")
            }
            break
        }
        if let window { try Self.admitWindow(of: window, bundleID: bundleID, privacy: privacy) }
        let windowTitle = window.map { Self.contentRefusal($0) == nil ? string($0, kAXTitleAttribute) : "" } ?? ""
        if publish { generation += 1; elements = [:] }
        // A menu bar or Dock app may have no window: its children are then the roots.
        // Last is walked first: the menu bar is short, and a large window must not crowd it out.
        var roots = [window, element(app, kAXMenuBarAttribute)].compactMap { $0 }
        if window == nil { roots += Self.children(app).reversed() }
        let walked = try Self.walk(roots, generation: generation, bundleID: bundleID, privacy: privacy)
        if publish { elements = walked.elements }
        return AXSnapshot(app: NSRunningApplication(processIdentifier: pid)?.localizedName ?? "",
            bundleID: NSRunningApplication(processIdentifier: pid)?.bundleIdentifier ?? "",
            window: windowTitle, nodes: walked.nodes, truncated: walked.truncated)
    }

    /// A refused element is left out with everything under it, before any of its content is read.
    static func walk(_ roots: [AXUIElement], generation: Int, bundleID: String, privacy: PrivateWindowPolicy,
                     lookup: Lookup = MacOSAXReader.copy) throws
        -> (nodes: [AXElementNode], elements: [String: AXUIElement], truncated: Bool) {
        var nodes: [AXElementNode] = []
        var elements: [String: AXUIElement] = [:]
        var truncated = false
        let deadline = ContinuousClock.now.advanced(by: .seconds(3))
        var stack = roots.map { ($0, 0) }
        var visited = Set<CFHashCode>()
        while case let (current, depth)? = stack.popLast() {
            if nodes.count >= maxNodes || ContinuousClock.now >= deadline { truncated = true; break }
            try Task.checkCancellation()
            guard visited.insert(CFHash(current)).inserted, contentRefusal(current, lookup: lookup) == nil else { continue }
            func text(_ name: String) -> String {
                let value = lookup(current, name).1
                if let text = value as? String { return AXTree.clip(text, 500) }
                return (value as? NSNumber)?.stringValue ?? ""
            }
            let role = text(kAXRoleAttribute)
            // Without a focused window the app's other windows are walked: each is judged on its own.
            if role == "AXWindow", (try? admitWindow(of: current, bundleID: bundleID, privacy: privacy,
                                                     lookup: lookup)) == nil { continue }
            let id = "e\(generation).\(nodes.count + 1)"
            var names: CFArray?
            AXUIElementCopyActionNames(current, &names)
            elements[id] = current
            nodes.append(AXElementNode(id: id, depth: depth, role: role, title: text(kAXTitleAttribute),
                label: text(kAXDescriptionAttribute), value: text(kAXValueAttribute),
                identifier: text(kAXIdentifierAttribute),
                enabled: lookup(current, kAXEnabledAttribute).1 as? Bool ?? true,
                frame: frame(current, lookup: lookup),
                actions: (names as? [String] ?? []).filter { UIControlCore.axActions.contains($0) }))
            // Closed menus hold hundreds of items; the bar's titles are enough to open one.
            if depth < maxDepth, role != kAXMenuBarItemRole as String
                || lookup(current, kAXSelectedAttribute).1 as? Bool == true {
                stack += children(current, lookup: lookup).reversed().map { ($0, depth + 1) }
            }
        }
        return (nodes, elements, truncated)
    }

    /// The element of the last snapshot, checked again now, with its current frame.
    private func resolve(_ id: String) throws -> (element: AXUIElement, pid: pid_t) {
        guard let found = elements[id] else { throw AXRefusal("StaleElement") }
        var pid: pid_t = 0
        guard AXUIElementGetPid(found, &pid) == .success else { throw AXRefusal("StaleElement") }
        try admit(found, pid: pid)
        return (found, pid)
    }

    func center(of id: String) throws -> CGPoint {
        guard let frame = Self.frame(try resolve(id).element), !frame.isEmpty else { throw AXRefusal("NoBounds") }
        return CGPoint(x: frame.midX, y: frame.midY)
    }

    func frame(of id: String) -> CGRect? { elements[id].flatMap { Self.frame($0) } }

    func perform(_ id: String, action: String, value: String?, interlock: MacOSUIInterlock) throws {
        try interlock.act(resolve: { try resolve(id).element }) {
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
        try admit(hit, pid: pid)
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
        try admit(focused, pid: pid)
    }

    /// Without the focused element it is unknown where keys would go, a private window perhaps.
    static func focusTarget(_ status: AXError, _ value: CFTypeRef?) throws -> AXUIElement {
        guard status == .success, let value, CFGetTypeID(value) == AXUIElementGetTypeID() else {
            throw AXRefusal("UnknownTarget")
        }
        return unsafeDowncast(value, to: AXUIElement.self)
    }

    private func admit(_ target: AXUIElement, pid: pid_t) throws {
        try check(pid: pid)
        try Self.admit(target, bundleID: NSRunningApplication(processIdentifier: pid)?.bundleIdentifier ?? "",
                       privacy: privacy)
    }

    typealias Lookup = (AXUIElement, String) -> (AXError, CFTypeRef?)

    static func copy(_ target: AXUIElement, _ name: String) -> (AXError, CFTypeRef?) {
        AXUIElementSetMessagingTimeout(target, 0.25)
        var value: CFTypeRef?
        let status = AXUIElementCopyAttributeValue(target, name as CFString, &value)
        return (status, value)
    }

    private static func read<Value>(_ answer: (AXError, CFTypeRef?), _ cast: (CFTypeRef) -> Value?) -> AXRead<Value> {
        switch answer.0 {
        case .success:
            guard let raw = answer.1, let value = cast(raw) else { return .failed }
            return .value(value)
        case .noValue, .attributeUnsupported, .notImplemented: return .absent
        default: return .failed
        }
    }

    private static func asElement(_ value: CFTypeRef) -> AXUIElement? {
        CFGetTypeID(value) == AXUIElementGetTypeID() ? unsafeDowncast(value, to: AXUIElement.self) : nil
    }

    /// The window of one element, and the content of it and of everything it is in.
    static func admit(_ target: AXUIElement, bundleID: String, privacy: PrivateWindowPolicy,
                      lookup: Lookup = MacOSAXReader.copy) throws {
        try admitWindow(of: target, bundleID: bundleID, privacy: privacy, lookup: lookup)
        var current = target
        for _ in 0..<100 {
            if let refusal = contentRefusal(current, lookup: lookup) { throw AXRefusal(refusal) }
            switch read(lookup(current, kAXParentAttribute), asElement) {
            case .value(let parent): current = parent
            case .absent: return
            case .failed: throw AXRefusal("UnknownTarget")
            }
        }
        throw AXRefusal("UnknownTarget")
    }

    /// A title only makes a browser window private, or one of an app without a bundle id.
    private static func admitWindow(of target: AXUIElement, bundleID: String, privacy: PrivateWindowPolicy,
                                    lookup: Lookup = MacOSAXReader.copy) throws {
        let titleDecides = bundleID.isEmpty || privacy.browserBundleIDs.contains(bundleID)
        let facts: AXWindowFacts = titleDecides ? windowFacts(of: target, lookup: lookup) : .unknown
        guard let title = UIControlPolicy.windowTitle(facts, titleDecides: titleDecides) else {
            throw AXRefusal("UnknownTarget")
        }
        if privacy.isPrivate(bundleID: bundleID, windowTitle: title) { throw AXRefusal("PrivateWindow") }
    }

    private static func windowFacts(of target: AXUIElement, lookup: Lookup) -> AXWindowFacts {
        func text(_ element: AXUIElement, _ name: String) -> AXRead<String> {
            read(lookup(element, name)) { $0 as? String }
        }
        switch read(lookup(target, kAXWindowAttribute), asElement) {
        case .value(let window): return .title(text(window, kAXTitleAttribute))
        case .failed: return .unknown
        case .absent:
            // A window itself, or a menu bar item, which is in no window.
            var current = target
            for _ in 0..<12 {
                guard case .value(let role) = text(current, kAXRoleAttribute) else { return .unknown }
                if role == "AXWindow" { return .title(text(current, kAXTitleAttribute)) }
                if role == "AXMenuBar" { return .menuBar }
                guard case .value(let parent) = read(lookup(current, kAXParentAttribute), asElement) else {
                    return .unknown
                }
                current = parent
            }
            return .unknown
        }
    }

    private static func contentRefusal(_ target: AXUIElement, lookup: Lookup = MacOSAXReader.copy) -> String? {
        UIControlPolicy.contentRefusal(role: read(lookup(target, kAXRoleAttribute)) { $0 as? String },
            subrole: read(lookup(target, kAXSubroleAttribute)) { $0 as? String },
            protected: read(lookup(target, "AXProtectedContent")) { $0 as? Bool })
    }

    private func string(_ target: AXUIElement, _ name: String) -> String {
        let value = Self.copy(target, name).1
        if let text = value as? String { return AXTree.clip(text, 500) }
        return (value as? NSNumber)?.stringValue ?? ""
    }

    private func element(_ target: AXUIElement, _ name: String) -> AXUIElement? {
        Self.copy(target, name).1.flatMap(Self.asElement)
    }

    private static func children(_ target: AXUIElement, lookup: Lookup = MacOSAXReader.copy) -> [AXUIElement] {
        lookup(target, kAXChildrenAttribute).1 as? [AXUIElement] ?? []
    }

    private static func frame(_ target: AXUIElement, lookup: Lookup = MacOSAXReader.copy) -> CGRect? {
        guard let position = lookup(target, kAXPositionAttribute).1, CFGetTypeID(position) == AXValueGetTypeID(),
              let extent = lookup(target, kAXSizeAttribute).1, CFGetTypeID(extent) == AXValueGetTypeID() else { return nil }
        var origin = CGPoint.zero
        var size = CGSize.zero
        guard AXValueGetValue(unsafeDowncast(position, to: AXValue.self), .cgPoint, &origin),
              AXValueGetValue(unsafeDowncast(extent, to: AXValue.self), .cgSize, &size) else { return nil }
        return CGRect(origin: origin, size: size)
    }
}
