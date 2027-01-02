import Foundation

/// One element of an Accessibility snapshot. Frames are global screen points, top-left origin.
public struct AXElementNode: Equatable, Sendable {
    public let id: String
    public let depth: Int
    public let role, title, label, value, identifier: String
    public let enabled: Bool
    public let frame: CGRect?
    public let actions: [String]

    public init(id: String, depth: Int = 0, role: String, title: String = "", label: String = "", value: String = "",
                identifier: String = "", enabled: Bool = true, frame: CGRect? = nil, actions: [String] = []) {
        self.id = id; self.depth = depth; self.role = role; self.title = title; self.label = label
        self.value = value; self.identifier = identifier; self.enabled = enabled; self.frame = frame
        self.actions = actions
    }

    /// Only what says something, so that a large window still fits in one tool result.
    public var json: [String: Any] {
        var out: [String: Any] = ["id": id, "depth": depth, "role": role]
        for (key, text) in [("title", title), ("label", label), ("value", value), ("identifier", identifier)]
        where !text.isEmpty { out[key] = AXTree.clip(text, key == "value" ? 200 : 80) }
        if !enabled { out["enabled"] = false }
        if let frame {
            out["bounds"] = [Int(frame.minX), Int(frame.minY), Int(frame.width), Int(frame.height)]
        }
        if !actions.isEmpty { out["actions"] = actions }
        return out
    }
}

public enum AXTree {
    /// The planner refuses results over 64 KiB.
    public static let maxResultBytes = 48_000

    public static func clip(_ text: String, _ limit: Int) -> String {
        text.count <= limit ? text : String(text.prefix(limit)) + "…"
    }

    /// As many nodes, in order, as fit the limit.
    public static func bounded(_ nodes: [AXElementNode], maxBytes: Int = maxResultBytes) -> (nodes: [[String: Any]], truncated: Bool) {
        var out: [[String: Any]] = [], bytes = 0
        for node in nodes {
            let entry = node.json
            bytes += ((try? JSONSerialization.data(withJSONObject: entry))?.count ?? maxBytes) + 1
            if bytes > maxBytes { return (out, true) }
            out.append(entry)
        }
        return (out, false)
    }

    /// Fuzzy match by role and by words in title, label, value or identifier. Best first, then tree order.
    public static func query(_ nodes: [AXElementNode], text: String?, role: String?, limit: Int = 20) -> [AXElementNode] {
        func plain(_ value: String) -> String {
            value.folding(options: [.caseInsensitive, .diacriticInsensitive], locale: nil)
        }
        let wantedRole = role.map { plain($0).replacingOccurrences(of: "ax", with: "") }
        let needle = plain(text ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        let scored: [(Int, Int, AXElementNode)] = nodes.enumerated().compactMap { index, node in
            if let wantedRole, !plain(node.role).replacingOccurrences(of: "ax", with: "").contains(wantedRole) { return nil }
            guard !needle.isEmpty else { return (1, index, node) }
            let best = [node.title, node.label, node.identifier, node.value].map { score(needle, plain($0)) }.max() ?? 0
            return best > 0 ? (best, index, node) : nil
        }
        return scored.sorted { $0.0 != $1.0 ? $0.0 > $1.0 : $0.1 < $1.1 }.prefix(max(0, limit)).map(\.2)
    }

    /// 100 equal, 80 prefix, 60 contains, 40 every word, 20 letters in order (three or more).
    private static func score(_ needle: String, _ hay: String) -> Int {
        if hay.isEmpty { return 0 }
        if hay == needle { return 100 }
        if hay.hasPrefix(needle) { return 80 }
        if hay.contains(needle) { return 60 }
        if needle.split(separator: " ").allSatisfy({ hay.contains($0) }) { return 40 }
        var rest = Substring(needle)
        for character in hay where character == rest.first { rest = rest.dropFirst() }
        return needle.count >= 3 && rest.isEmpty && hay.count <= needle.count * 3 ? 20 : 0
    }
}

/// What no autonomous step may touch.
public enum UIControlPolicy {
    public static let securePromptBundles: Set<String> = [
        "com.apple.securityagent", "com.apple.authorizationhost", "com.apple.security.ui",
        "com.apple.coreautha.bundle", "com.apple.coreautha", "com.apple.keychainaccess",
        "com.apple.loginwindow", "com.apple.localauthentication.remoteui",
        "com.apple.localauthentication.uiagent", "com.apple.passwords"
    ]

    /// Nil when the app may be read and controlled. Unsigned, development and multi-instance apps may be.
    /// Every window of Softmax itself is refused, Settings among them.
    public static func refusal(bundleID: String?, isSoftmaxProcess: Bool, secureInput: Bool) -> String? {
        let id = (bundleID ?? "").lowercased()
        if secureInput { return "SecureInput" }
        if isSoftmaxProcess || id == "com.softmax" || id.hasPrefix("com.softmax.") { return "OwnWindow" }
        if securePromptBundles.contains(id) { return "SecurePrompt" }
        return nil
    }
}

/// One Accessibility read. A failed read is never taken for an empty or missing value.
public enum AXRead<Value> {
    case value(Value), absent, failed
}

/// The window an element is in, as far as it could be read.
public enum AXWindowFacts {
    case title(AXRead<String>), menuBar, unknown
}

extension UIControlPolicy {
    /// The title to judge privacy by, or nil when it decides and could not be read.
    public static func windowTitle(_ window: AXWindowFacts, titleDecides: Bool) -> String? {
        guard titleDecides else { return "" }
        switch window {
        case .title(.value(let title)): return title
        case .menuBar: return ""
        case .title, .unknown: return nil
        }
    }

    /// Refuses secure fields, and elements whose secureness could not be read.
    public static func contentRefusal(role: AXRead<String>, subrole: AXRead<String>, protected: AXRead<Bool>) -> String? {
        guard case .value(let role) = role else { return "UnknownTarget" }
        var kinds = [role]
        switch subrole {
        case .value(let value): kinds.append(value)
        case .absent: break
        case .failed: return "UnknownTarget"
        }
        if kinds.contains("AXSecureTextField") { return "SecureField" }
        switch protected {
        case .value(let value): return value ? "SecureField" : nil
        case .absent: return nil
        case .failed: return "UnknownTarget"
        }
    }
}

/// Decides what an input event means while Softmax drives the Mac. Pure, so it can be tested.
public struct InputInterlockState: Sendable {
    /// `CGEventField.eventSourceUserData` of every event Softmax posts ("SFTMAXUI").
    public static let syntheticTag: Int64 = 0x5346_544D_4158_5549
    public static let doubleEscapeWindow: TimeInterval = 0.6
    public static let yieldDuration: TimeInterval = 2
    public static let escapeKeyCode: Int64 = 53

    public enum Verdict: Equatable, Sendable { case synthetic, yield, panic }

    public private(set) var yieldUntil: TimeInterval = 0
    private var lastEscape: TimeInterval?

    public init() {}

    /// `escapeDown` is a key-down of Escape that is not an automatic repeat.
    public mutating func receive(tag: Int64, escapeDown: Bool, at time: TimeInterval) -> Verdict {
        guard tag != Self.syntheticTag else { return .synthetic }
        yieldUntil = time + Self.yieldDuration
        guard escapeDown else { return .yield }
        if let lastEscape, time - lastEscape <= Self.doubleEscapeWindow {
            self.lastEscape = nil
            return .panic
        }
        lastEscape = time
        return .yield
    }

    public func mustYield(at time: TimeInterval) -> Bool { time < yieldUntil }
}
