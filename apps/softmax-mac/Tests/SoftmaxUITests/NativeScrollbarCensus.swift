import XCTest

/// Shared by both native AX censuses. No exclusions without independently
/// queried native-scrollbar ancestry and a unique exact multiset match.
enum NativeScrollbarCensus {
    // Only independent descendants of a native scrollbar can supply candidates.
    // No geometry-only inference, identifier blanket filter, or registry subtraction.
    struct CensusNode {
        let type: XCUIElement.ElementType
        let rawID: String?
        let enabled: Bool?
        let hittable: Bool?
        let frame: [Double]
        var label: String? = ""

        var isKnownScrollbarButton: Bool {
            type == .button && rawID == "" && label == "" && enabled == false && hittable == false
                && frame.count == 4 && frame.allSatisfy { $0.isFinite }
                && frame[2] > 0 && frame[3] >= 0
        }

        func sameKey(as other: CensusNode) -> Bool { type == other.type && frame == other.frame }
    }

    struct ScrollbarPart {
        let parentIndex: Int
        let descendantIndex: Int
        let node: CensusNode
    }

    /// A conservative one-to-one multiset join. Ambiguous keys on EITHER side
    /// retain every census record, including an unrelated overlapping button.
    /// Any incomplete parent query disables all exclusions for this checkpoint.
    static func accountedScrollbarParts(_ census: [CensusNode], parts: [ScrollbarPart],
        truncated: Bool) -> [Int: Int] {
        guard !truncated else { return [:] }
        var matches: [Int: Int] = [:]
        for (index, node) in census.enumerated() where node.isKnownScrollbarButton {
            let candidates = parts.indices.filter { parts[$0].node.sameKey(as: node) }
            guard candidates.count == 1, let candidate = candidates.first,
                  parts[candidate].node.isKnownScrollbarButton,
                  census.filter({ $0.sameKey(as: node) }).count == 1 else { continue }
            matches[index] = candidate
        }
        return matches
    }

    @MainActor
    static func censusNode(_ element: XCUIElement) throws -> CensusNode {
        // Each XCUIElement attribute read can resolve the remote AX tree again.
        // Fetch the immutable attributes together, but keep the real hittability
        // query: XCUIElementSnapshot does not expose isHittable. A failed snapshot
        // throws; it must never silently remove a node from the census.
        let snapshot = try element.snapshot()
        let frame = snapshot.frame
        return CensusNode(type: snapshot.elementType, rawID: snapshot.identifier,
            enabled: snapshot.isEnabled, hittable: element.isHittable,
            frame: [Double(frame.origin.x), Double(frame.origin.y), Double(frame.width), Double(frame.height)],
            label: snapshot.label)
    }

    @MainActor
    static func account(scope: XCUIElement, census: [CensusNode], actual: [String],
                        records: [[String: Any]]) throws -> (actual: [String], records: [[String: Any]], evidence: [String: Any]) {
        // Finite evidence bounds; a truncated/changing query never authorizes a
        // partial exclusion. The complete original census above is NOT capped.
        let parentLimit = 8, descendantLimit = 32
        let parents = scope.descendants(matching: .scrollBar)
        let parentCount = parents.count
        var accountingTruncated = parentCount > parentLimit
        var parts: [ScrollbarPart] = []
        var parentEvidence: [[String: Any]] = []
        for parentIndex in 0..<min(parentCount, parentLimit) {
            let parent = parents.element(boundBy: parentIndex)
            let descendants = parent.descendants(matching: .any)
            let count = descendants.count
            accountingTruncated = accountingTruncated || count > descendantLimit
            for descendantIndex in 0..<min(count, descendantLimit) {
                parts.append(ScrollbarPart(parentIndex: parentIndex, descendantIndex: descendantIndex,
                    node: try censusNode(descendants.element(boundBy: descendantIndex))))
            }
            accountingTruncated = accountingTruncated || descendants.count != count
            let frame = parent.frame
            parentEvidence.append(["scrollbar_index": parentIndex, "raw_id": parent.identifier,
                "frame": [frame.origin.x, frame.origin.y, frame.width, frame.height],
                "descendant_count": count, "descendants_truncated": count > descendantLimit])
        }
        accountingTruncated = accountingTruncated || parents.count != parentCount
        let accounted = accountedScrollbarParts(census, parts: parts, truncated: accountingTruncated)
        var excluded: [[String: Any]] = []
        for index in records.indices where accounted[index] != nil {
            guard let partIndex = accounted[index] else { continue }
            let part = parts[partIndex]
            var record = records[index]
            record["classification"] = "excluded_scrollbar_part"
            record["census_index"] = index
            record["parent_scrollbar_index"] = part.parentIndex
            record["descendant_index"] = part.descendantIndex
            excluded.append(record)
        }
        var evidence: [String: Any] = [:]
        evidence["excluded_scrollbar_parts"] = excluded
        evidence["scrollbar_accounting_truncated"] = accountingTruncated
        evidence["scrollbar_accounting_parent_count"] = parentCount
        evidence["scrollbar_accounting_parents"] = parentEvidence
        evidence["scrollbar_accounting_descendants"] = parts.map { part -> [String: Any] in
            ["parent_scrollbar_index": part.parentIndex, "descendant_index": part.descendantIndex,
             "type": String(describing: part.node.type), "raw_id": part.node.rawID ?? "",
             "label": part.node.label ?? "", "enabled": part.node.enabled ?? false,
             "hittable": part.node.hittable ?? false, "frame": part.node.frame]
        }
        return (actual.enumerated().filter { accounted[$0.offset] == nil }.map(\.element),
                records.enumerated().filter { accounted[$0.offset] == nil }.map(\.element), evidence)
    }
}
