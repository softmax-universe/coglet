import XCTest
@testable import Softmax

/// Pins `ConsoleOperatorBridge.annotate` address derivation to the page's
/// `surfaces/observability-ui/model.mjs` (via `ConsoleInspectionBridge.nodeSegment`).
final class ConsoleOperatorAnnotateTests: XCTestCase {
    private func authority(_ address: String,
                           events: Set<String> = ["b.evt", "a.evt"],
                           sessions: Set<String> = ["s2", "s1"]) -> ConsoleOperatorAuthority {
        ConsoleOperatorAuthority(nodes: [address: .init(eventTypes: events, sessionIDs: sessions)])
    }

    private func tree(_ child: [String: Any]) -> [String: Any] {
        ["id": "root", "label": "Softmax", "children": [child]]
    }

    private func firstChild(_ node: [String: Any]) -> [String: Any] {
        ((node["children"] as? [[String: Any]]) ?? []).first ?? [:]
    }

    private func requestNames(_ node: [String: Any]) -> [String] {
        let io = node["ioContract"] as? [String: Any]
        return ((io?["requests"] as? [[String: Any]]) ?? []).compactMap { $0["name"] as? String }
    }

    func testGrantAttachesWithSortedRequestsAndSessions() {
        let out = ConsoleOperatorBridge.annotate(
            root: tree(["id": "h", "label": "Host Runtime"]),
            authority: authority("Softmax.HostRuntime"))
        let child = firstChild(out)
        let io = child["ioContract"] as? [String: Any]
        let requests = io?["requests"] as? [[String: String]]
        XCTAssertEqual(requests, [
            ["name": "a.evt", "from": "Softmax.Operator", "schema": "JSON"],
            ["name": "b.evt", "from": "Softmax.Operator", "schema": "JSON"],
        ])
        XCTAssertEqual(child["sessions"] as? [[String: String]], [["id": "s1"], ["id": "s2"]])
    }

    func testSpacedAddressDoesNotMatch() {
        let out = ConsoleOperatorBridge.annotate(
            root: tree(["id": "h", "label": "Host Runtime"]),
            authority: authority("Softmax.Host Runtime"))
        XCTAssertNil(firstChild(out)["ioContract"])
    }

    func testTabNBSPAndNewlineLabelsAttachToJSDerivedAddress() {
        for label in ["Host\tRuntime", "Host\u{00A0}Runtime", "Host\nRuntime", "  Host Runtime \n"] {
            let out = ConsoleOperatorBridge.annotate(
                root: tree(["id": "h", "label": label]),
                authority: authority("Softmax.HostRuntime"))
            let child = firstChild(out)
            XCTAssertEqual(requestNames(child), ["a.evt", "b.evt"], "label \(label.debugDescription)")
            XCTAssertNotNil(child["sessions"], "label \(label.debugDescription)")
        }
    }

    func testBlankLabelFallsBackToID() {
        let out = ConsoleOperatorBridge.annotate(
            root: tree(["id": "node-1", "label": "   "]),
            authority: authority("Softmax.node-1"))
        XCTAssertEqual(requestNames(firstChild(out)), ["a.evt", "b.evt"])
    }

    func testExplicitSegmentIsTrimmedAndWins() {
        let out = ConsoleOperatorBridge.annotate(
            root: tree(["id": "h", "label": "Ignored Label", "segment": "  Seg\t"]),
            authority: authority("Softmax.Seg"))
        XCTAssertEqual(requestNames(firstChild(out)), ["a.evt", "b.evt"])
    }

    func testExistingRequestsAreNotDuplicatedAndUnrelatedArePreserved() {
        let existing: [[String: Any]] = [
            ["name": "a.evt", "from": "Other", "schema": "X"],
            ["name": "keep.me", "from": "Other", "schema": "Y"],
        ]
        let out = ConsoleOperatorBridge.annotate(
            root: tree(["id": "h", "label": "Host", "ioContract": ["requests": existing, "other": 1]]),
            authority: authority("Softmax.Host"))
        let child = firstChild(out)
        XCTAssertEqual(requestNames(child), ["a.evt", "keep.me", "b.evt"])
        let io = child["ioContract"] as? [String: Any]
        XCTAssertEqual(io?["other"] as? Int, 1)
        let first = (io?["requests"] as? [[String: Any]])?.first
        XCTAssertEqual(first?["from"] as? String, "Other")
    }

    func testNodesWithoutGrantAreUnchanged() {
        let out = ConsoleOperatorBridge.annotate(
            root: tree(["id": "h", "label": "Host"]),
            authority: authority("Softmax.Elsewhere"))
        let child = firstChild(out)
        XCTAssertNil(child["ioContract"])
        XCTAssertNil(child["sessions"])
        XCTAssertNil(out["ioContract"])
    }

    func testRecursionBuildsDottedAddressesThroughChildren() {
        let root: [String: Any] = [
            "id": "r", "label": "Softmax",
            "children": [[
                "id": "a", "label": "Mid Layer",
                "children": [["id": "c", "label": "Leaf\tNode"]],
            ] as [String: Any]],
        ]
        let out = ConsoleOperatorBridge.annotate(
            root: root, authority: authority("Softmax.MidLayer.LeafNode"))
        let mid = firstChild(out)
        XCTAssertNil(mid["ioContract"])
        XCTAssertEqual(requestNames(firstChild(mid)), ["a.evt", "b.evt"])
    }

    func testEmptySessionIDsNeitherWritesNorRemovesSessions() {
        let none = ConsoleOperatorBridge.annotate(
            root: tree(["id": "h", "label": "Host"]),
            authority: authority("Softmax.Host", sessions: []))
        XCTAssertNil(firstChild(none)["sessions"])
        XCTAssertEqual(requestNames(firstChild(none)), ["a.evt", "b.evt"])

        let kept = ConsoleOperatorBridge.annotate(
            root: tree(["id": "h", "label": "Host", "sessions": [["id": "old"]]]),
            authority: authority("Softmax.Host", sessions: []))
        XCTAssertEqual(firstChild(kept)["sessions"] as? [[String: String]], [["id": "old"]])
    }
}
