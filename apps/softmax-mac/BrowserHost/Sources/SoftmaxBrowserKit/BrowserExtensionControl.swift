import Foundation

/// Private native-port setup operations. Not tools, grants, or task operations.
public enum BrowserExtensionControl {
    public static let operations: Set<String> = ["extension.status", "extension.enable"]

    public static func validateRequest(operation: String, args: BrowserJSON) throws {
        guard operations.contains(operation) else { throw BrowserBridgeError.unsupported("unknown extension operation") }
        guard let fields = args.objectValue else { throw BrowserBridgeError.invalidArgument("args") }
        try BrowserOperationPolicy.closed(fields, required: operation == "extension.enable" ? ["user_gesture"] : [], optional: [])
        if operation == "extension.enable", fields["user_gesture"] != .bool(true) {
            throw BrowserBridgeError.permissionDenied("explicit native person click required")
        }
    }

    /// A missing/false capability is not evidence that one-click enable works.
    public static func validateResult(_ result: BrowserJSON) throws -> Bool {
        guard let fields = result.objectValue else { throw BrowserBridgeError.invalidArgument("extension status") }
        try BrowserOperationPolicy.closed(fields, required: ["enabled", "can_enable"], optional: [])
        guard case .bool(let enabled)? = fields["enabled"], case .bool(let supported)? = fields["can_enable"] else {
            throw BrowserBridgeError.invalidArgument("extension status")
        }
        guard supported else { throw BrowserBridgeError.unsupported("native extension enable unavailable") }
        return enabled
    }

    /// Off-state admission only; authentication and argument validation precede this.
    /// Kill is out of band and MUST still revoke work while disabled.
    public static func allowedWhileDisabled(_ operation: String) -> Bool {
        operation == "task.end" || operations.contains(operation)
    }
}

/// Fixed native-only diagnostics. They never contain page text or grant authority.
public enum BrowserDisabledReason: String, CaseIterable, Sendable {
    case extensionOff = "extension_off"
    case historyOff = "history_off"
    case cookiesOff = "cookies_off"
    case bookmarksOff = "bookmarks_off"
    case scriptsOff = "scripts_off"

    public var message: String {
        let subject: String
        switch self {
        case .extensionOff: subject = "Softmax"
        case .historyOff: subject = "history"
        case .cookiesOff: subject = "cookies"
        case .bookmarksOff: subject = "bookmarks"
        case .scriptsOff: subject = "adding scripts"
        }
        return "\(subject) is turned off in the extension"
    }

    public static func validate(error: [String: BrowserJSON], optedIn: Bool) throws -> BrowserDisabledReason? {
        guard let reason = error["reason"] else { return nil }
        guard optedIn, error["code"] == .string("permission_denied"),
              let raw = reason.stringValue, let fixed = Self(rawValue: raw),
              error["message"] == .string(fixed.message) else {
            throw BrowserBridgeError.invalidArgument("disabled reason")
        }
        return fixed
    }
}
