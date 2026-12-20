// Test-only native accessibility accounting, NOT a ControlRegistry catalog.
// Keep every census record: the existing multiset comparator receives the union
// of actual remote registrations and this finite route/state-specific manifest.
// There is no prefix/label exclusion, and registry admission is always a failure.
enum MCPNativeControlCensus {
    struct Node: Equatable {
        let id: String
        let role: String
        let enabled: Bool
    }
    static let allIDs: Set<String> = [
        "settings.coglets.mcp.server", "settings.coglets.mcp.pins",
        "settings.coglets.mcp.review_enable", "settings.coglets.mcp.check_installed",
        "settings.coglets.mcp.disable", "settings.coglets.mcp.request_writes"
    ]

    // Only the actual default-off/empty-inventory presentation is qualified by
    // these route censuses. This does not approve installed/busy/enabled states.
    static func expectedDefault(owner: String, route: String, expanded: Bool = false) -> [Node] {
        guard owner == "settings", route == "connectedapps", expanded else { return [] }
        return [Node(id: "settings.coglets.mcp.check_installed", role: "button", enabled: true),
                Node(id: "settings.coglets.mcp.disable", role: "button", enabled: false)]
    }

    static func expectedChecked(runtimeRunning: Bool) -> [Node] {
        expectedDefault(owner: "settings", route: "connectedapps", expanded: true) +
            [Node(id: "settings.coglets.mcp.review_enable", role: "button", enabled: runtimeRunning)]
    }

    static func failures(actual: [Node], allRegisteredIDs: Set<String>, expected: [Node]) -> [String] {
        var result: [String] = []
        for id in allIDs.intersection(allRegisteredIDs) {
            result.append("native-only-registered:" + id)
        }
        let expectedIDs = Set(expected.map(\.id))
        for node in actual where allIDs.contains(node.id) && !expectedIDs.contains(node.id) {
            result.append("unexpected-native-only:" + node.id)
        }
        for node in expected {
            let found = actual.filter { $0.id == node.id }
            if found.count != 1 { result.append("native-only-count:" + node.id) }
            for item in found {
                if item.role != node.role { result.append("native-only-role:" + node.id) }
                if item.enabled != node.enabled { result.append("native-only-enabled:" + node.id) }
            }
        }
        return result.sorted()
    }
}
