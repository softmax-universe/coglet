import Foundation

/// One named click, checkbox change or quoted typing, parsed from the person's whole request.
/// Anything else is nil and takes the ordinary model route.
public struct LocalPageAction: Equatable, Sendable {
    public enum Kind: Equatable, Sendable { case click, check(Bool), type(String) }
    public let kind: Kind
    /// The control's accessible name. Matched exactly, ignoring case.
    public let name: String

    /// Steps that may be hard to undo, and secrets, are never taken without the model, which
    /// asks for approval where that is needed. The extension's own barrier applies as well.
    private static let unsafe = "send|post|publish|submit|buy|pay|purchase|checkout|order|book|transfer|delete|remove|"
        + "archive|authorize|grant|upload|download|sign|password|secret"
    /// More than one thing was asked for, or with a condition.
    private static let compound = "and|then|except|unless"

    public static func parse(_ request: String) -> Self? {
        guard request.utf8.count <= 512,
              !request.unicodeScalars.contains(where: CharacterSet.controlCharacters.union(.newlines).contains) else { return nil }
        var text = request.trimmingCharacters(in: .whitespaces)
        if text.lowercased().hasPrefix("please ") { text = String(text.dropFirst(7)).trimmingCharacters(in: .whitespaces) }
        if text.hasSuffix(".") || text.hasSuffix("!") { text.removeLast() }
        let kind: Kind, target: String
        if let found = captures("click (?:on )?(.+)", text) {
            (kind, target) = (.click, found[0])
        } else if let found = captures("(check|tick|uncheck|untick) (.+)", text) {
            (kind, target) = (.check(!found[0].lowercased().hasPrefix("un")), found[1])
        } else if let found = captures("type [\"“]([^\"“”]*)[\"”] (?:into|in) (.+)", text) {
            (kind, target) = (.type(found[0]), found[1])
        } else { return nil }
        var name = target.trimmingCharacters(in: .whitespaces)
        if let found = captures("[\"“]([^\"“”]+)[\"”]", name) ?? captures("the (.+) (?:button|link|checkbox|field)", name) {
            name = found[0]
        }
        // The snapshot's `query` takes at most 128 characters.
        guard !name.isEmpty, name.unicodeScalars.count <= 128,
              !hasWord(unsafe, in: name), !hasWord(compound, in: name) else { return nil }
        return Self(kind: kind, name: name)
    }

    private static func hasWord(_ words: String, in text: String) -> Bool {
        text.range(of: "\\b(?:\(words))\\b", options: [.regularExpression, .caseInsensitive]) != nil
    }

    private static func captures(_ pattern: String, _ text: String) -> [String]? {
        guard let expression = try? NSRegularExpression(pattern: "^\(pattern)$", options: .caseInsensitive),
              let match = expression.firstMatch(in: text, range: NSRange(text.startIndex..., in: text)) else { return nil }
        return (1..<match.numberOfRanges).compactMap { Range(match.range(at: $0), in: text).map { String(text[$0]) } }
    }

    private var roles: Set<String> {
        switch kind {
        case .click: return ["button", "link", "tab"]
        case .check: return ["checkbox"]
        case .type: return ["textbox", "searchbox", "combobox"]
        }
    }

    /// What to do on a snapshot: nil when the page does not name exactly one such control,
    /// empty when it is already as asked, else one step for `browser.batch`.
    public func steps(on page: [String: Any]) -> [[String: Any]]? {
        // A cut snapshot may leave out a second control of the same name.
        guard page["truncated"] as? Bool == false, let nodes = page["nodes"] as? [[String: Any]] else { return nil }
        let wanted = Self.folded(name)
        let found = nodes.filter { node in
            guard node["interactive"] as? Bool == true, node["disabled"] as? Bool == false,
                  let role = node["role"] as? String, roles.contains(role),
                  let label = node["name"] as? String else { return false }
            return Self.folded(label) == wanted
        }
        guard found.count == 1, let ref = found[0]["ref"] as? String else { return nil }
        switch kind {
        case .click:
            return [["kind": "click", "ref": ref]]
        case .check(let checked):
            guard let now = found[0]["checked"] as? String, ["true", "false"].contains(now) else { return nil }
            return now == String(checked) ? [] : [["kind": "check", "ref": ref]]
        case .type(let text):
            return found[0]["value"] as? String == text ? [] : [["kind": "type", "ref": ref, "text": text]]
        }
    }

    /// Whether a later snapshot shows the asked state: nil when it does not list the control.
    /// A click has no state to show.
    public func confirms(_ page: [String: Any], ref: String) -> Bool? {
        guard let node = (page["nodes"] as? [[String: Any]])?.first(where: { $0["ref"] as? String == ref }) else { return nil }
        switch kind {
        case .click: return true
        case .check(let checked): return node["checked"] as? String == String(checked)
        case .type(let text): return (node["value"] as? String ?? "") == text
        }
    }

    private static func folded(_ text: String) -> String { text.precomposedStringWithCanonicalMapping.lowercased() }
}
