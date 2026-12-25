/// One app's unread updates as notification bubbles: the newest few, with the rest behind a stack.
public struct UnreadBubbles: Equatable, Sendable {
    public static let maxCollapsed = 3

    public let domain: String
    public let label: String
    /// Newest first. An older router sends no text, so there is one summary with an empty `id`.
    public let shown: [HubUnreadUpdate]
    /// Unread updates not in `shown`.
    public let stacked: Int
    /// The router sent the text of some stacked updates, so the stack can expand.
    public let canExpand: Bool
    public let isExpanded: Bool

    public init(_ update: HubPendingDomainUpdate, expanded: Bool = false) {
        domain = update.domain
        label = update.badge.label
        guard !update.items.isEmpty else {
            let noun = update.count == 1 ? "1 new update" : "\(update.count) new updates"
            shown = [HubUnreadUpdate(id: "", text: "\(noun) from \(update.badge.label)")]
            stacked = 0; canExpand = false; isExpanded = false
            return
        }
        let overflows = update.items.count > Self.maxCollapsed
        isExpanded = expanded && overflows
        canExpand = !expanded && overflows
        shown = isExpanded ? update.items : Array(update.items.prefix(Self.maxCollapsed))
        stacked = max(0, update.count - shown.count)
    }
}

public extension HubPendingDomainUpdate {
    /// Without the updates in `ids`; nil when nothing is left.
    func removing(_ ids: Set<String>) -> HubPendingDomainUpdate? {
        let kept = items.filter { !ids.contains($0.id) }
        let left = count - (items.count - kept.count)
        return left > 0 ? .init(domain: domain, badge: badge, count: left, items: kept) : nil
    }

    /// Something arrived that `earlier` did not have. Fewer or equal updates are not news.
    func hasNews(since earlier: HubPendingDomainUpdate) -> Bool {
        if count > earlier.count { return true }
        guard let newest = items.first else { return false }
        return !earlier.items.isEmpty && !earlier.items.contains(newest)
    }
}
