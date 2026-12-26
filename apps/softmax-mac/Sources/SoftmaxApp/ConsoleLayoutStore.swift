import Foundation

/// Keeps the Console page's layout choices over app restarts, because the page's own data store is
/// not persistent. Only the keys below, with short values: never snapshot data.
@MainActor
struct ConsoleLayoutStore {
    static let handlerName = "softmaxLayout"
    static let defaultsKey = "consoleLayout"
    /// What `@coglet/observability-ui` writes to `localStorage`: tree or list, the sort, 'Active only', the
    /// sparklines' time window, what the columns show, the sizes of the details, the logs and the small map,
    /// Table or Map, the stream filters and Load or Pure.
    static let keys: Set<String> = [
        "coglet-console-table", "coglet-console-sort", "coglet-console-window", "coglet-console-columns",
        "coglet-console--side", "coglet-console--logs", "coglet-console--minimap",
        "coglet-console-view", "coglet-console-streams", "coglet-console-lens", "coglet-console-active",
    ]
    static let maxValueBytes = 512
    /// Nil keeps nothing.
    let defaults: UserDefaults?

    var values: [String: String] {
        let saved = defaults?.dictionary(forKey: Self.defaultsKey) as? [String: String] ?? [:]
        return saved.filter { Self.keys.contains($0.key) && $0.value.utf8.count <= Self.maxValueBytes }
    }

    /// The reply to a page message, or nil to refuse it: `load`, or `save` with a null value to forget.
    func handle(_ body: Any) -> Any? {
        guard let message = body as? [String: Any], let kind = message["kind"] as? String else { return nil }
        switch kind {
        case "load" where message.count == 1:
            return values
        case "save" where message.count == 3:
            guard let key = message["key"] as? String, Self.keys.contains(key), let value = message["value"] else { return nil }
            var kept = values
            if value is NSNull {
                kept[key] = nil
            } else if let text = value as? String, text.utf8.count <= Self.maxValueBytes {
                kept[key] = text
            } else {
                return nil
            }
            defaults?.set(kept, forKey: Self.defaultsKey)
            return "ok"
        default:
            return nil
        }
    }
}
