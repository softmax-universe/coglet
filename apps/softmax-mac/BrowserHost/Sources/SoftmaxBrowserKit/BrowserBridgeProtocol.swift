import Foundation
import Security

// Internal Softmax.app <-> SoftmaxBrowserHost <-> extension JSON envelope.
//
//   app -> extension  {id, operation, args, context:{task_id, task_label,
//                       allowed_origins, blocked_origins, sensitive_origins}}
//   extension -> app  {id, result} | {id, error:{code, message}}
//                     {type:"frame", id, data_url}      (screenshot pixels, host-private)
//                     {type:"event", operation, payload} (browser.navigated / browser.stopped)
//                     {type:"kill", reason}              (toolbar Stop)
//   app -> extension  {type:"kill", reason}
//
// Guest-reachable operations are a closed allowlist. `browser.eval` does not
// exist. `browser.commit` has no `confirm_mode`; the authorization nonce is
// added by the host after native consent and is rejected if a guest sends it.

public enum BrowserBridgeError: Swift.Error, Equatable, Sendable {
    case invalidArgument(String)
    case permissionDenied(String)
    case unsupported(String)
    case conflict(String)
    case resourceExhausted(String)
    case unavailable(String)
    case deadlineExceeded
    case cancelled
    case notFound(String)
    case internalError(String)

    public var code: String {
        switch self {
        case .invalidArgument: return "invalid_argument"
        case .permissionDenied: return "permission_denied"
        case .unsupported: return "unsupported"
        case .conflict: return "conflict"
        case .resourceExhausted: return "resource_exhausted"
        case .unavailable: return "unavailable"
        case .deadlineExceeded: return "deadline_exceeded"
        case .cancelled: return "cancelled"
        case .notFound: return "not_found"
        case .internalError: return "internal"
        }
    }

    public var message: String {
        switch self {
        case .invalidArgument(let m), .permissionDenied(let m), .unsupported(let m), .conflict(let m),
             .resourceExhausted(let m), .unavailable(let m), .notFound(let m), .internalError(let m):
            return m
        case .deadlineExceeded: return "deadline exceeded"
        case .cancelled: return "cancelled"
        }
    }

    public static let wireCodes: Set<String> = [
        "invalid_argument", "permission_denied", "unsupported", "conflict", "resource_exhausted",
        "unavailable", "deadline_exceeded", "cancelled", "not_found", "internal"
    ]

    public static func fromWire(code: String, message: String) -> BrowserBridgeError {
        let bounded = BrowserLimits.truncate(message, maxBytes: BrowserLimits.maxErrorMessageBytes)
        switch code {
        case "invalid_argument": return .invalidArgument(bounded)
        case "permission_denied": return .permissionDenied(bounded)
        case "unsupported": return .unsupported(bounded)
        case "conflict": return .conflict(bounded)
        case "resource_exhausted": return .resourceExhausted(bounded)
        case "unavailable": return .unavailable(bounded)
        case "deadline_exceeded": return .deadlineExceeded
        case "cancelled": return .cancelled
        case "not_found": return .notFound(bounded)
        default: return .internalError(bounded)
        }
    }
}

public enum BrowserLimits {
    /// Chromium accepts at most 1 MiB from a native messaging host.
    public static let maxToBrowserMessageBytes = 1_048_576
    /// Extension -> host frames carry screenshot data URLs; bounded well below Chromium's cap.
    public static let maxFromBrowserMessageBytes = 8 * 1_048_576
    public static let maxHelloBytes = 4_096
    public static let maxErrorMessageBytes = 256
    public static let maxResultBytes = 512 * 1024
    public static let maxScreenshotBytes = 6 * 1_048_576
    public static let maxURLBytes = 2_048
    public static let maxSummaryBytes = 256
    public static let maxOriginsPerList = 256

    public static func truncate(_ text: String, maxBytes: Int) -> String {
        guard text.utf8.count > maxBytes else { return text }
        var out = ""
        var used = 0
        for scalar in text.unicodeScalars {
            let size = String(scalar).utf8.count
            if used + size > maxBytes { break }
            out.unicodeScalars.append(scalar)
            used += size
        }
        return out
    }
}

// MARK: - Origins

public enum BrowserOrigin {
    /// Canonical `scheme://host[:port]` for http/https URLs without userinfo.
    /// Returns nil for every other scheme (chrome://, file://, javascript:, data: ...).
    public static func canonical(url string: String) -> String? {
        guard string.utf8.count <= BrowserLimits.maxURLBytes,
              let components = URLComponents(string: string),
              let scheme = components.scheme?.lowercased(),
              scheme == "http" || scheme == "https",
              components.user == nil, components.password == nil,
              let host = components.host?.lowercased(), !host.isEmpty else { return nil }
        var origin = "\(scheme)://\(host)"
        if let port = components.port, !((scheme == "http" && port == 80) || (scheme == "https" && port == 443)) {
            guard (1...65535).contains(port) else { return nil }
            origin += ":\(port)"
        }
        return origin
    }

    /// Normalizes a user-configured origin ("https://example.com" or a bare URL).
    public static func canonicalOrigin(_ string: String) -> String? { canonical(url: string) }

    /// What a person types for a site: an address, or a host alone, which means https.
    /// `*.example.com` means `example.com`. Nil for a host the extension could not read,
    /// because one such entry makes it refuse every site.
    public static func typed(_ text: String) -> String? {
        let text = text.trimmingCharacters(in: .whitespacesAndNewlines)
        let address = (text.contains("://") ? text : "https://\(text)").replacingOccurrences(of: "://*.", with: "://")
        guard address.rangeOfCharacter(from: CharacterSet(charactersIn: "*%").union(.whitespacesAndNewlines)) == nil,
              let origin = canonical(url: address), let host = host(origin) else { return nil }
        // A last label of digits makes a host an IPv4 address, or invalid.
        let labels = host.split(separator: ".", omittingEmptySubsequences: false)
        if let last = labels.last, last.allSatisfy(\.isNumber) {
            guard labels.count == 4, labels.allSatisfy({ UInt8($0) != nil }) else { return nil }
        }
        return origin
    }

    /// Blocking a site covers its subdomains, http and https, and every port.
    /// `allowedURL` in the extension applies the same rule.
    public static func blocking(_ site: String, covers origin: String) -> Bool {
        guard let blocked = host(site), let host = host(origin) else { return false }
        return host == blocked || host.hasSuffix(".\(blocked)")
    }
    private static func host(_ origin: String) -> String? {
        guard let host = URLComponents(string: origin)?.host?.lowercased(), !host.isEmpty else { return nil }
        return host.hasSuffix(".") ? String(host.dropLast()) : host
    }
}

public struct BrowserTaskContext: Sendable, Equatable {
    public var taskID: String
    public var taskLabel: String?
    /// Every site except the blocked ones. The extension treats a missing field as false.
    public var allSites: Bool
    public var allowedOrigins: [String]
    public var blockedOrigins: [String]
    public var sensitiveOrigins: [String]
    /// Native-only mailbox identity; never a guest field or control grant.
    public var observationScope: String?
    /// Native-only (ADR-0063): whether the extension notes where the person is looking, and
    /// answers with it. Older extensions ignore it.
    public var attention: Bool?
    /// Tells the extension that a second toolbar click can restart this task after a Stop.
    /// Without it the extension must not send `restart`: an older app would drop the connection.
    public var canRestart = false
    /// Opt-in fixed disabled reasons; absent for older native clients.
    public var disabledReasons = false

    public init(taskID: String, taskLabel: String? = nil, allSites: Bool = false, allowedOrigins: [String] = [],
                blockedOrigins: [String] = [], sensitiveOrigins: [String] = [], observationScope: String? = nil) {
        self.taskID = taskID
        self.taskLabel = taskLabel
        self.allSites = allSites
        self.allowedOrigins = allowedOrigins
        self.blockedOrigins = blockedOrigins
        self.sensitiveOrigins = sensitiveOrigins
        self.observationScope = observationScope
    }

    public func json() -> BrowserJSON {
        var fields: [String: BrowserJSON] = [
            "task_id": .string(taskID),
            "allowed_origins": .array(allowedOrigins.map { .string($0) }),
            "blocked_origins": .array(blockedOrigins.map { .string($0) }),
            "sensitive_origins": .array(sensitiveOrigins.map { .string($0) })
        ]
        if allSites { fields["all_sites"] = .bool(true) }
        if canRestart { fields["can_restart"] = .bool(true) }
        if disabledReasons { fields["disabled_reasons"] = .bool(true) }
        if let taskLabel { fields["task_label"] = .string(taskLabel) }
        if let observationScope { fields["observation_scope"] = .string(observationScope) }
        if let attention { fields["attention"] = .bool(attention) }
        return .object(fields)
    }
}

// MARK: - Guest operation validation

public enum BrowserOperationPolicy {
    /// The complete set of coglet-reachable operations. Anything else
    /// (including `browser.eval`, `task.*`, `policy.*`, `browser.prepare_commit`)
    /// is `unsupported` for a guest.
    public static let guestOperations: Set<String> = [
        "browser.tabs", "browser.open", "browser.snapshot", "browser.extract", "browser.batch",
        "browser.screenshot", "browser.keep", "browser.close", "browser.commit", "browser.downloads",
        "browser.bookmarks", "browser.history", "browser.cookies", "browser.query", "browser.edit",
        "browser.kept"
    ]

    /// Host-only operations the app may send; never reachable from guest args.
    public static let hostOnlyOperations: Set<String> = [
        "task.begin", "task.end", "policy.configure", "browser.prepare_commit", "browser.prepare_read",
        "task.join_active", "task.join_earlier", "task.list_tabs", "task.arrange_tabs",
        "task.media", "task.picture", "task.save_text", "task.watch", "task.watches", "task.print", "task.aloud", "task.load_more",
<<<<<<< a513671b41866057b191a5fbb8dcaaa331762a8e
        "task.attach_file", "task.look"
=======
        "task.attach_file", "extension.status", "extension.enable"
>>>>>>> 807839282206ca75f4e2485a7f2158cdbedb8db0
    ]

    public static let outboundOperations: Set<String> = guestOperations.union(hostOnlyOperations)

    public static let batchStepKinds: Set<String> = [
        "click", "hover", "check", "type", "select", "scroll", "press_key", "wait_for",
        "dismiss_banner", "hide", "click_at", "drag_at", "scroll_into_view"
    ]
    public static let sensitiveOnlyKinds: Set<String> = ["submit", "accept_dialog", "upload", "download", "bookmark", "delete_cookies"]
    public static let extractModes: Set<String> = ["article", "tables", "links"]
    public static let keepReasons: Set<String> = ["result", "waiting"]

    /// Validates guest args against the closed per-operation record and returns a
    /// normalized copy. Unknown keys fail (this is where `confirm_mode`,
    /// `script`, `authorization_nonce` and friends die).
    public static func validateGuest(operation: String, args: BrowserJSON) throws -> BrowserJSON {
        guard guestOperations.contains(operation) else {
            throw BrowserBridgeError.unsupported("operation is not available")
        }
        guard case .object(let fields) = args else {
            throw BrowserBridgeError.invalidArgument("args must be an object")
        }
        switch operation {
        case "browser.tabs", "browser.downloads":
            try closed(fields, required: [], optional: [])
        case "browser.bookmarks":
            try closed(fields, required: ["query"], optional: [])
            _ = try text(fields["query"], min: 1, max: 128, name: "query")
        case "browser.history":
            // No approval field: only the native card can allow reading.
            try closed(fields, required: [], optional: ["query", "start_ms", "end_ms"])
            if let q = fields["query"] { _ = try text(q, min: 1, max: 128, name: "query") }
            for key in ["start_ms", "end_ms"] where fields[key] != nil {
                _ = try range(fields, key, 0...9_007_199_254_740_991)
            }
        case "browser.cookies":
            try closed(fields, required: ["origin"], optional: [])
            try origin(fields["origin"])
        case "browser.open":
            try closed(fields, required: ["url"], optional: ["tab_id", "task_label"])
            try url(fields["url"])
            if fields["tab_id"] != nil { _ = try uint(fields, "tab_id") }
            if let label = fields["task_label"] { _ = try text(label, min: 1, max: 64, name: "task_label") }
        case "browser.snapshot":
            try closed(fields, required: ["tab_id", "max_nodes"], optional: ["query"])
            _ = try uint(fields, "tab_id")
            _ = try range(fields, "max_nodes", 32...512)
            if let q = fields["query"] { _ = try text(q, min: 1, max: 128, name: "query") }
        case "browser.extract":
            try closed(fields, required: ["tab_id", "mode", "max_bytes"], optional: [])
            _ = try uint(fields, "tab_id")
            let mode = try text(fields["mode"], min: 1, max: 16, name: "mode")
            guard extractModes.contains(mode) else { throw BrowserBridgeError.invalidArgument("mode") }
            _ = try range(fields, "max_bytes", 1_024...65_536)
        case "browser.query":
            // An XPath expression is data for the browser's own evaluator, never script.
            try closed(fields, required: ["tab_id", "xpath", "max_nodes"], optional: ["ref", "columns", "depth"])
            _ = try uint(fields, "tab_id")
            _ = try text(fields["xpath"], min: 1, max: 1_024, name: "xpath")
            _ = try range(fields, "max_nodes", 1...512)
            if fields["ref"] != nil { _ = try ref(fields["ref"]) }
            if fields["depth"] != nil { _ = try range(fields, "depth", 0...8) }
            if let asked = fields["columns"] {
                guard let columns = asked.arrayValue, (1...12).contains(columns.count) else {
                    throw BrowserBridgeError.invalidArgument("columns must hold 1..12 entries")
                }
                for column in columns { _ = try text(column, min: 1, max: 1_024, name: "columns") }
            }
        case "browser.edit":
            try closed(fields, required: ["tab_id", "nav_seq", "edits"], optional: [])
            _ = try uint(fields, "tab_id"); _ = try uint(fields, "nav_seq")
            guard let edits = fields["edits"]?.arrayValue, (1...20).contains(edits.count) else {
                throw BrowserBridgeError.invalidArgument("edits must hold 1..20 entries")
            }
            for edit in edits { try validateEdit(edit) }
        case "browser.kept":
            try closed(fields, required: ["action"], optional: ["id"])
            let action = try text(fields["action"], min: 1, max: 16, name: "action")
            guard ["list", "on", "off", "forget"].contains(action), (action == "list") == (fields["id"] == nil) else {
                throw BrowserBridgeError.invalidArgument("action")
            }
            if fields["id"] != nil { _ = try text(fields["id"], min: 1, max: 64, name: "id") }
        case "browser.batch":
            try closed(fields, required: ["tab_id", "nav_seq", "steps"], optional: [])
            _ = try uint(fields, "tab_id"); _ = try uint(fields, "nav_seq")
            guard let steps = fields["steps"]?.arrayValue, (1...20).contains(steps.count) else {
                throw BrowserBridgeError.invalidArgument("steps must hold 1..20 entries")
            }
            for step in steps { try validateStep(step, sensitive: false) }
        case "browser.screenshot":
            try closed(fields, required: ["tab_id", "save_artifact"], optional: [])
            _ = try uint(fields, "tab_id")
            guard case .bool(_)? = fields["save_artifact"] else { throw BrowserBridgeError.invalidArgument("save_artifact") }
        case "browser.keep":
            try closed(fields, required: ["tab_id", "why"], optional: [])
            _ = try uint(fields, "tab_id")
            guard keepReasons.contains(try text(fields["why"], min: 1, max: 16, name: "why")) else {
                throw BrowserBridgeError.invalidArgument("why")
            }
        case "browser.close":
            try closed(fields, required: ["tab_id"], optional: [])
            _ = try uint(fields, "tab_id")
        case "browser.commit":
            // No confirm_mode, no authorization fields: they are unknown keys here.
            try closed(fields, required: ["tab_id", "nav_seq", "step", "summary"], optional: [])
            _ = try uint(fields, "tab_id"); _ = try uint(fields, "nav_seq")
            guard let step = fields["step"] else { throw BrowserBridgeError.invalidArgument("step") }
            try validateStep(step, sensitive: true)
            let summary = try text(fields["summary"], min: 1, max: BrowserLimits.maxSummaryBytes, name: "summary")
            guard !summary.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
                throw BrowserBridgeError.invalidArgument("summary")
            }
        default:
            throw BrowserBridgeError.unsupported("operation is not available")
        }
        return args
    }

    /// CSS and HTML are data for the extension's fixed code, which decides what reaches the page.
    /// Only their shape and size are checked here.
    public static func validateEdit(_ edit: BrowserJSON) throws {
        guard case .object(let fields) = edit, let kind = fields["kind"]?.stringValue else {
            throw BrowserBridgeError.invalidArgument("edit must be an object with kind")
        }
        func parts() throws {
            guard (fields["refs"] == nil) != (fields["xpath"] == nil) else { throw BrowserBridgeError.invalidArgument("refs or xpath") }
            if fields["xpath"] != nil { _ = try text(fields["xpath"], min: 1, max: 1_024, name: "xpath"); return }
            guard let refs = fields["refs"]?.arrayValue, (1...256).contains(refs.count) else { throw BrowserBridgeError.invalidArgument("refs") }
            for item in refs { _ = try ref(item) }
        }
        func one(_ key: String, of allowed: Set<String>) throws {
            guard allowed.contains(try text(fields[key], min: 1, max: 16, name: key)) else { throw BrowserBridgeError.invalidArgument(key) }
        }
        let places: Set<String> = ["before", "after", "start", "end"]
        switch kind {
        case "look":
            try closed(fields, required: ["kind", "look"], optional: [])
            try one("look", of: ["dark", "light", "dim", "sepia", "grey", "normal"])
        case "css":
            try closed(fields, required: ["kind", "css"], optional: [])
            _ = try text(fields["css"], min: 1, max: 16_384, name: "css")
        case "style":
            try closed(fields, required: ["kind", "css"], optional: ["refs", "xpath"]); try parts()
            _ = try text(fields["css"], min: 1, max: 2_048, name: "css")
        case "text":
            try closed(fields, required: ["kind", "items"], optional: [])
            guard let items = fields["items"]?.arrayValue, (1...256).contains(items.count) else { throw BrowserBridgeError.invalidArgument("items") }
            for item in items {
                guard case .object(let entry) = item else { throw BrowserBridgeError.invalidArgument("items") }
                try closed(entry, required: ["ref", "text"], optional: []); _ = try ref(entry["ref"])
                _ = try text(entry["text"], min: 0, max: 4_096, name: "text")
            }
        case "replace":
            try closed(fields, required: ["kind", "find", "with"], optional: [])
            _ = try text(fields["find"], min: 1, max: 256, name: "find"); _ = try text(fields["with"], min: 0, max: 256, name: "with")
        case "insert":
            try closed(fields, required: ["kind", "ref", "where", "html"], optional: []); _ = try ref(fields["ref"])
            try one("where", of: places.union(["instead"]))
            _ = try text(fields["html"], min: 1, max: 32_768, name: "html")
        case "remove":
            try closed(fields, required: ["kind"], optional: ["refs", "xpath"]); try parts()
        case "move", "copy":
            try closed(fields, required: ["kind", "to", "where"], optional: ["refs", "xpath"]); try parts()
            _ = try ref(fields["to"]); try one("where", of: places)
        case "undo":
            try closed(fields, required: ["kind"], optional: ["steps"])
            if fields["steps"] != nil { _ = try range(fields, "steps", 1...1_000) }
        case "keep":
            try closed(fields, required: ["kind", "for", "name"], optional: [])
            try one("for", of: ["page", "site"]); _ = try text(fields["name"], min: 1, max: 80, name: "name")
        default:
            throw BrowserBridgeError.invalidArgument("unknown edit kind")
        }
    }

    /// Host-only (ADR-0073): a script for one page, which the person reads on the card. Characters
    /// that hide or reorder text could make the card show something else than what runs.
    public static func validateScript(_ args: BrowserJSON) throws {
        guard case .object(let fields) = args else { throw BrowserBridgeError.invalidArgument("args must be an object") }
        try closed(fields, required: ["tab_id", "nav_seq", "code", "summary"], optional: [])
        _ = try uint(fields, "tab_id"); _ = try uint(fields, "nav_seq")
        let summary = try text(fields["summary"], min: 1, max: BrowserLimits.maxSummaryBytes, name: "summary")
        let code = try text(fields["code"], min: 1, max: 16_384, name: "code")
        for value in [summary, code] where value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            throw BrowserBridgeError.invalidArgument("code and summary can't be blank")
        }
        guard isReadable(code, lines: true) else { throw BrowserBridgeError.invalidArgument("code has characters that can't be shown") }
        guard isReadable(summary, lines: false) else { throw BrowserBridgeError.invalidArgument("summary has characters that can't be shown") }
        // Code far below an empty stretch is easy to miss on the card.
        var blank = 0
        for line in code.split(separator: "\n", omittingEmptySubsequences: false) {
            blank = line.allSatisfy(\.isWhitespace) ? blank + 1 : 0
            guard blank <= 10 else { throw BrowserBridgeError.invalidArgument("code has too many blank lines in a row") }
        }
    }

    /// Whether every character shows. One that doesn't could make two names look the same, or hold hidden text.
    private static func isReadable(_ text: String, lines: Bool) -> Bool {
        var last: Unicode.Scalar?
        for scalar in text.unicodeScalars {
            defer { last = scalar }
            // Gives an emoji its colours. A few emoji are also letters of a name.
            if scalar.value == 0xfe0f, let before = last, before.value > 0x7f, before.properties.isEmoji, !before.properties.isIDContinue { continue }
            if lines, scalar == "\n" || scalar == "\t" { continue }
            // Blank or missing pictures that count as characters.
            if scalar.properties.isDefaultIgnorableCodePoint || scalar.value == 0x2800 || scalar.value == 0xfffc { return false }
            switch scalar.properties.generalCategory {
            case .control, .format, .lineSeparator, .paragraphSeparator: return false
            default: break
            }
        }
        return true
    }

    public static func validateStep(_ step: BrowserJSON, sensitive: Bool) throws {
        guard case .object(let fields) = step, let kind = fields["kind"]?.stringValue else {
            throw BrowserBridgeError.invalidArgument("step must be an object with kind")
        }
        let milli: ClosedRange<Int64> = 0...10_000
        switch kind {
        case "click", "hover", "check":
            try closed(fields, required: ["kind", "ref"], optional: []); _ = try ref(fields["ref"])
        case "type":
            try closed(fields, required: ["kind", "ref", "text"], optional: []); _ = try ref(fields["ref"])
            _ = try text(fields["text"], min: 0, max: 4_096, name: "text")
        case "select":
            try closed(fields, required: ["kind", "ref", "option"], optional: []); _ = try ref(fields["ref"])
            _ = try text(fields["option"], min: 1, max: 256, name: "option")
        case "scroll":
            try closed(fields, required: ["kind", "dy_px"], optional: ["ref"])
            if fields["ref"] != nil { _ = try ref(fields["ref"]) }
            _ = try range(fields, "dy_px", -100_000...100_000)
        case "scroll_into_view":
            // Only a batch result can say whether the part shows.
            guard !sensitive else { throw BrowserBridgeError.invalidArgument("scroll_into_view runs in a batch") }
            try closed(fields, required: ["kind", "ref"], optional: []); _ = try ref(fields["ref"])
        case "press_key":
            try closed(fields, required: ["kind", "key"], optional: [])
            _ = try text(fields["key"], min: 1, max: 64, name: "key")
        case "wait_for":
            try closed(fields, required: ["kind", "text", "timeout_ms"], optional: [])
            _ = try text(fields["text"], min: 1, max: 256, name: "text")
            _ = try range(fields, "timeout_ms", 0...10_000)
        case "dismiss_banner":
            try closed(fields, required: ["kind"], optional: [])
        case "hide":
            // Changes only what the page shows, so there is nothing for the person to approve.
            guard !sensitive else { throw BrowserBridgeError.invalidArgument("hide runs in a batch") }
            try closed(fields, required: ["kind"], optional: ["ref"])
            if fields["ref"] != nil { _ = try ref(fields["ref"]) }
        case "click_at":
            try closed(fields, required: ["kind", "x_milli", "y_milli"], optional: [])
            _ = try range(fields, "x_milli", milli); _ = try range(fields, "y_milli", milli)
        case "drag_at":
            try closed(fields, required: ["kind", "x_milli", "y_milli", "to_x_milli", "to_y_milli"], optional: [])
            for key in ["x_milli", "y_milli", "to_x_milli", "to_y_milli"] { _ = try range(fields, key, milli) }
        case "submit":
            guard sensitive else { throw BrowserBridgeError.permissionDenied("sensitive step is not allowed in a batch") }
            try closed(fields, required: ["kind", "ref"], optional: []); _ = try ref(fields["ref"])
        case "accept_dialog":
            guard sensitive else { throw BrowserBridgeError.permissionDenied("sensitive step is not allowed in a batch") }
            try closed(fields, required: ["kind"], optional: [])
        case "upload":
            guard sensitive else { throw BrowserBridgeError.permissionDenied("sensitive step is not allowed in a batch") }
            try closed(fields, required: ["kind", "ref", "path"], optional: []); _ = try ref(fields["ref"])
            _ = try text(fields["path"], min: 1, max: 1_024, name: "path")
        case "download":
            guard sensitive else { throw BrowserBridgeError.permissionDenied("sensitive step is not allowed in a batch") }
            try closed(fields, required: ["kind", "url"], optional: [])
            try url(fields["url"])
        case "bookmark":
            guard sensitive else { throw BrowserBridgeError.permissionDenied("sensitive step is not allowed in a batch") }
            try closed(fields, required: ["kind", "url", "title"], optional: [])
            try url(fields["url"])
            _ = try text(fields["title"], min: 1, max: 96, name: "title")
        case "delete_cookies":
            guard sensitive else { throw BrowserBridgeError.permissionDenied("sensitive step is not allowed in a batch") }
            try closed(fields, required: ["kind", "origin", "names"], optional: [])
            try origin(fields["origin"])
            // The card shows every name in full, so together they must fit on it.
            guard let names = fields["names"]?.arrayValue, (1...8).contains(names.count),
                  names.allSatisfy({ isCookieName($0.stringValue ?? "") }),
                  names.reduce(0, { $0 + ($1.stringValue ?? "").utf8.count + 2 }) <= 215 else {
                throw BrowserBridgeError.invalidArgument("names")
            }
        default:
            throw BrowserBridgeError.invalidArgument("unknown step kind")
        }
    }

    // MARK: helpers

    static func closed(_ fields: [String: BrowserJSON], required: Set<String>, optional: Set<String>) throws {
        for key in required where fields[key] == nil {
            throw BrowserBridgeError.invalidArgument("missing field \(key)")
        }
        for key in fields.keys where !required.contains(key) && !optional.contains(key) {
            throw BrowserBridgeError.invalidArgument("unknown field \(BrowserLimits.truncate(key, maxBytes: 32))")
        }
    }

    static func uint(_ fields: [String: BrowserJSON], _ key: String) throws -> Int64 {
        guard let value = fields[key]?.intValue, value >= 0 else { throw BrowserBridgeError.invalidArgument(key) }
        return value
    }

    static func range(_ fields: [String: BrowserJSON], _ key: String, _ bounds: ClosedRange<Int64>) throws -> Int64 {
        guard let value = fields[key]?.intValue, bounds.contains(value) else { throw BrowserBridgeError.invalidArgument(key) }
        return value
    }

    @discardableResult
    static func text(_ value: BrowserJSON?, min: Int, max: Int, name: String) throws -> String {
        guard let string = value?.stringValue, string.utf8.count >= min, string.utf8.count <= max else {
            throw BrowserBridgeError.invalidArgument(name)
        }
        return string
    }

    /// Visible ASCII without separators, so no name can disguise itself in a list on the card.
    public static func isCookieName(_ name: String) -> Bool {
        (1...128).contains(name.utf8.count) &&
            name.utf8.allSatisfy { $0 > 0x20 && $0 < 0x7f && !"\",;=\\".utf8.contains($0) }
    }

    /// An exact origin such as `https://example.com`, not a longer address.
    static func origin(_ value: BrowserJSON?) throws {
        let string = try text(value, min: 1, max: BrowserLimits.maxURLBytes, name: "origin")
        guard BrowserOrigin.canonical(url: string) == string else { throw BrowserBridgeError.invalidArgument("origin") }
    }

    static func ref(_ value: BrowserJSON?) throws -> String { try text(value, min: 1, max: 32, name: "ref") }

    static func url(_ value: BrowserJSON?) throws {
        let string = try text(value, min: 1, max: BrowserLimits.maxURLBytes, name: "url")
        guard BrowserOrigin.canonical(url: string) != nil else {
            throw BrowserBridgeError.permissionDenied("only http(s) URLs without credentials are allowed")
        }
    }
}

// MARK: - Envelope encode/decode

public enum BrowserInbound: Sendable, Equatable {
    case response(id: String, result: BrowserJSON)
    case failure(id: String, error: BrowserBridgeError)
    case frame(id: String, dataURL: String)
    case event(operation: String, payload: BrowserJSON, observationScope: String?)
    case kill(reason: String)
    /// The person clicked the toolbar again after their Stop. A wish, never an approval.
    case restart
}

public enum BrowserEnvelope {
    public static let eventOperations: Set<String> = ["browser.stopped", "browser.navigated"]
    public static let stopReasons: Set<String> = ["user_toolbar_stop", "extension_disconnected", "browser_closed"]

    public static func isRequestID(_ id: String) -> Bool {
        id.utf8.count == 32 && id.utf8.allSatisfy { ($0 >= 0x30 && $0 <= 0x39) || ($0 >= 0x61 && $0 <= 0x66) }
    }

    public static func encodeRequest(id: String, operation: String, args: BrowserJSON, context: BrowserTaskContext) throws -> Data {
        guard BrowserOperationPolicy.outboundOperations.contains(operation) else {
            throw BrowserBridgeError.unsupported("operation is not available")
        }
        if BrowserExtensionControl.operations.contains(operation) {
            try BrowserExtensionControl.validateRequest(operation: operation, args: args)
        }
        guard isRequestID(id) else { throw BrowserBridgeError.internalError("bad request id") }
        let data = try BrowserJSON.object([
            "id": .string(id), "operation": .string(operation), "args": args, "context": context.json()
        ]).serialized()
        guard data.count <= BrowserLimits.maxToBrowserMessageBytes else {
            throw BrowserBridgeError.resourceExhausted("request too large")
        }
        return data
    }

    public static func encodeKill(reason: String) throws -> Data {
        try BrowserJSON.object(["type": .string("kill"), "reason": .string(reason)]).serialized()
    }

    /// Strict, closed parsing of everything the extension may send. Anything
    /// else is rejected: the extension can never originate a request.
    public static func decodeInbound(_ data: Data, disabledReasons: Bool = false) throws -> BrowserInbound {
        let json = try BrowserJSON.parse(data, maxBytes: BrowserLimits.maxFromBrowserMessageBytes)
        guard case .object(let fields) = json else { throw BrowserBridgeError.invalidArgument("message must be an object") }
        if let type = fields["type"]?.stringValue {
            switch type {
            case "frame":
                try BrowserOperationPolicy.closed(fields, required: ["type", "id", "data_url"], optional: [])
                guard let id = fields["id"]?.stringValue, isRequestID(id),
                      let dataURL = fields["data_url"]?.stringValue else {
                    throw BrowserBridgeError.invalidArgument("frame")
                }
                return .frame(id: id, dataURL: dataURL)
            case "event":
                try BrowserOperationPolicy.closed(fields, required: ["type", "operation", "payload"], optional: ["observation_scope"])
                guard let op = fields["operation"]?.stringValue, eventOperations.contains(op),
                      let payload = fields["payload"] else { throw BrowserBridgeError.invalidArgument("event") }
                try validateEvent(operation: op, payload: payload)
                let scope = fields["observation_scope"]?.stringValue
                if op == "browser.navigated" {
                    guard let scope, isRequestID(scope) else { throw BrowserBridgeError.invalidArgument("observation scope") }
                } else if fields["observation_scope"] != nil {
                    throw BrowserBridgeError.invalidArgument("global Stop cannot be observation-scoped")
                }
                return .event(operation: op, payload: payload, observationScope: scope)
            case "kill":
                try BrowserOperationPolicy.closed(fields, required: ["type", "reason"], optional: [])
                guard let reason = fields["reason"]?.stringValue, reason.utf8.count <= 64 else {
                    throw BrowserBridgeError.invalidArgument("kill")
                }
                return .kill(reason: reason)
            case "restart":
                try BrowserOperationPolicy.closed(fields, required: ["type"], optional: [])
                return .restart
            default:
                throw BrowserBridgeError.invalidArgument("unknown message type")
            }
        }
        guard let id = fields["id"]?.stringValue, isRequestID(id) else { throw BrowserBridgeError.invalidArgument("id") }
        if let error = fields["error"] {
            try BrowserOperationPolicy.closed(fields, required: ["id", "error"], optional: [])
            guard case .object(let e) = error, let code = e["code"]?.stringValue else {
                throw BrowserBridgeError.invalidArgument("error")
            }
            try BrowserOperationPolicy.closed(e, required: ["code", "message"], optional: ["reason"])
            _ = try BrowserDisabledReason.validate(error: e, optedIn: disabledReasons)
            let message = e["message"]?.stringValue ?? ""
            let known = BrowserBridgeError.wireCodes.contains(code) ? code : "internal"
            return .failure(id: id, error: .fromWire(code: known, message: message))
        }
        try BrowserOperationPolicy.closed(fields, required: ["id", "result"], optional: [])
        guard let result = fields["result"], case .object = result else { throw BrowserBridgeError.invalidArgument("result") }
        return .response(id: id, result: result)
    }

    static func validateEvent(operation: String, payload: BrowserJSON) throws {
        guard case .object(let fields) = payload else { throw BrowserBridgeError.invalidArgument("payload") }
        switch operation {
        case "browser.stopped":
            try BrowserOperationPolicy.closed(fields, required: ["reason"], optional: [])
            guard let reason = fields["reason"]?.stringValue, stopReasons.contains(reason) else {
                throw BrowserBridgeError.invalidArgument("reason")
            }
        case "browser.navigated":
            try BrowserOperationPolicy.closed(fields, required: ["tab_id", "nav_seq", "url"], optional: [])
            _ = try BrowserOperationPolicy.uint(fields, "tab_id"); _ = try BrowserOperationPolicy.uint(fields, "nav_seq")
            try BrowserOperationPolicy.url(fields["url"])
        default:
            throw BrowserBridgeError.invalidArgument("event")
        }
    }
}

// MARK: - Framing

public enum BrowserFraming {
    /// Chromium native messaging: 4-byte length in native byte order (little-endian on every supported Mac).
    public static func encodeNative(_ payload: Data) throws -> Data {
        guard payload.count <= BrowserLimits.maxToBrowserMessageBytes else {
            throw BrowserBridgeError.resourceExhausted("message exceeds native messaging limit")
        }
        return header(UInt32(payload.count).littleEndian) + payload
    }

    /// Private socket framing: 4-byte big-endian length.
    public static func encodeSocket(_ payload: Data) throws -> Data {
        guard payload.count <= BrowserLimits.maxFromBrowserMessageBytes else {
            throw BrowserBridgeError.resourceExhausted("message too large")
        }
        return header(UInt32(payload.count).bigEndian) + payload
    }

    public static func decodeNativeLength(_ header: Data) -> Int {
        Int(UInt32(littleEndian: header.withUnsafeBytes { $0.loadUnaligned(as: UInt32.self) }))
    }

    public static func decodeSocketLength(_ header: Data) -> Int {
        Int(UInt32(bigEndian: header.withUnsafeBytes { $0.loadUnaligned(as: UInt32.self) }))
    }

    private static func header(_ value: UInt32) -> Data {
        var v = value
        return withUnsafeBytes(of: &v) { Data($0) }
    }
}

public enum BrowserRandom {
    public static func hex(bytes: Int) throws -> String {
        var buffer = [UInt8](repeating: 0, count: bytes)
        let status = SecRandomCopyBytes(kSecRandomDefault, bytes, &buffer)
        guard status == errSecSuccess else { throw BrowserBridgeError.internalError("random source unavailable") }
        return buffer.map { String(format: "%02x", $0) }.joined()
    }
}
