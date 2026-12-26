import CogletTypes
import Foundation
@testable import SoftmaxRuntime
import XCTest
@testable import Softmax

/// Pins the per-coglet runtime projection of `ConsoleSnapshotBuilder` (node ids,
/// labels, event caps, ioContract) that the empty-runtime snapshot tests cannot reach.
@MainActor
final class ConsoleSnapshotProjectionTests: XCTestCase {
    private func coglet(_ id: String, version: String = "1.0", status: RuntimeState = .running) -> InstalledCoglet {
        InstalledCoglet(id: id, version: version, status: status)
    }

    /// Built from `CBORMapEntry` (CogletTypes) so the test needs no CogletSurface import.
    private func map(_ entries: [(String, CBORValue)]) -> CBORValue {
        .map(entries.map { CBORMapEntry($0.0, $0.1) })
    }

    private func action(owner: String, capability: String = "speech.speak_chunk", id: String = "a",
                        epoch: UInt64 = 1, text: String? = nil, final: Bool = false,
                        observedAt: Date? = nil) -> RuntimeAction {
        var args: [(String, CBORValue)] = [("final", .boolean(final))]
        if let text { args.append(("text", .text(text))) }
        var action = RuntimeAction(action: map([
            ("capability", .text(capability)), ("coglet", .text(owner)), ("id", .text(id)),
            ("args", map(args)), ("deadline", .unsigned(1000)),
        ]), epoch: epoch)
        action.observedAt = observedAt
        return action
    }

    /// 26 December 2026, 16:00 UTC.
    private let now = Date(timeIntervalSince1970: 1_798_300_800)
    private var utc: Calendar {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(secondsFromGMT: 0)!
        calendar.locale = Locale(identifier: "en_GB")
        return calendar
    }

    private func project(_ coglets: [InstalledCoglet], actions: [RuntimeAction] = [],
                         state: RuntimeState = .running, error: String? = nil) -> [[String: Any]] {
        ConsoleSnapshotBuilder.buildRuntimeChildren(coglets: coglets, actions: actions, state: state, errorMessage: error,
                                                    now: now, calendar: utc)
    }

    private func events(_ node: [String: Any]) -> [[String: Any]] {
        ((node["telemetry"] as? [String: Any])?["events"] as? [[String: Any]]) ?? []
    }

    func testEmptyCogletsYieldHostPlaceholderWithErrorSubtitle() {
        let stopped = project([], state: .stopped)
        XCTAssertEqual(stopped.count, 1)
        XCTAssertEqual(stopped[0]["id"] as? String, "coglet.host")
        XCTAssertEqual(stopped[0]["status"] as? String, "stopped")
        XCTAssertEqual(stopped[0]["subtitle"] as? String, "state: stopped")
        XCTAssertNil(stopped[0]["telemetry"])
        let failed = project([], actions: [action(owner: "x")], state: .error, error: "helper exited")
        XCTAssertEqual(failed.count, 1)
        XCTAssertEqual(failed[0]["status"] as? String, "error")
        XCTAssertEqual(failed[0]["subtitle"] as? String, "helper exited")
        XCTAssertEqual(project([], state: .running)[0]["status"] as? String, "running")
    }

    func testFailedCogletSaysWhyOnOneBoundedLine() throws {
        let fixed = "Installed coglet a (version 1.0)."
        let failed = project([coglet("a", status: .error)], state: .error, error: "helper\n  exited")[0]
        XCTAssertEqual(failed["note"] as? String, "helper exited")
        XCTAssertEqual(failed["description"] as? String, "helper exited · " + fixed)
        XCTAssertEqual(failed["subtitle"] as? String, "v1.0 · error")

        let limit = ConsoleSnapshotBuilder.attentionTextLimit
        let long = "first\n" + String(repeating: "x", count: limit * 2)
        let clipped = try XCTUnwrap(project([coglet("a", status: .error)], state: .error, error: long)[0]["note"] as? String)
        XCTAssertEqual(clipped.count, limit)
        XCTAssertTrue(clipped.hasPrefix("first x"))
        XCTAssertTrue(clipped.hasSuffix("…"))
        XCTAssertEqual(project([], state: .error, error: long)[0]["subtitle"] as? String, clipped)

        let quiet = [
            project([coglet("a")], error: "helper exited")[0],
            project([coglet("a", status: .stopped)], state: .stopped, error: "helper exited")[0],
            project([coglet("a", status: .error)], state: .error)[0],
            project([coglet("a", status: .error)], state: .error, error: " \n ")[0],
        ]
        for node in quiet {
            XCTAssertNil(node["note"])
            XCTAssertEqual(node["description"] as? String, fixed)
        }
    }

    func testDuplicateIdsGetStableNumericSuffixes() {
        let nodes = project([coglet("X"), coglet("X"), coglet("X"), coglet("Y")])
        XCTAssertEqual(nodes.map { $0["id"] as? String }, ["coglet.X", "coglet.X-2", "coglet.X-3", "coglet.Y"])
        XCTAssertEqual(Set(nodes.compactMap { $0["id"] as? String }).count, 4)
    }

    func testBlankOrWhitespaceIdsBecomeUnnamedByIndex() {
        let nodes = project([coglet(""), coglet("ok"), coglet(" \t\n ")])
        XCTAssertEqual(nodes.map { $0["id"] as? String }, ["coglet.unnamed-0", "coglet.ok", "coglet.unnamed-2"])
        XCTAssertEqual(nodes[0]["label"] as? String, "unnamed-0")
        XCTAssertEqual(nodes[0]["description"] as? String, "Installed coglet unnamed-0 (version 1.0).")
    }

    func testWhitespaceTrimmedIdsCollideAndDeduplicate() {
        let nodes = project([coglet("a"), coglet("  a  ")])
        XCTAssertEqual(nodes.map { $0["id"] as? String }, ["coglet.a", "coglet.a-2"])
    }

    func testShortCogletNameTruncatesLongHexIdsToTwelveCharacters() {
        let hex = String(repeating: "abcdef0123456789", count: 4)
        let node = project([coglet("coglet:" + hex)])[0]
        XCTAssertEqual(node["label"] as? String, String(hex.prefix(12)))
        XCTAssertEqual(node["segment"] as? String, String(hex.prefix(12)))
        XCTAssertEqual(node["id"] as? String, "coglet.coglet:" + hex, "node id keeps the full id")
        // Characterization of current behavior (not a requirement): short `coglet:` ids keep
        // the prefix in the label and sanitizeSegment strips ':' from the segment.
        // Boundary: "coglet:" + 12 chars (count 19) is not truncated; 13 chars is.
        let exact = project([coglet("coglet:123456789abc")])[0]
        XCTAssertEqual(exact["label"] as? String, "coglet:123456789abc")
        XCTAssertEqual(exact["segment"] as? String, "coglet123456789abc")
        let over = project([coglet("coglet:123456789abcd")])[0]
        XCTAssertEqual(over["label"] as? String, "123456789abc")
        XCTAssertEqual(project([coglet("plain-name")])[0]["label"] as? String, "plain-name")
    }

    func testSanitizeSegmentStripsPunctuationAndFallsBackToCoglet() {
        XCTAssertEqual(project([coglet("my-coglet.v2")])[0]["segment"] as? String, "mycogletv2")
        XCTAssertEqual(project([coglet("snake_case")])[0]["segment"] as? String, "snake_case")
        XCTAssertEqual(project([coglet("---")])[0]["segment"] as? String, "Coglet")
        XCTAssertEqual(project([coglet("::")])[0]["segment"] as? String, "Coglet")
    }

    func testNodeFieldsReflectCogletStatusAndVersion() {
        let nodes = project([coglet("a", version: "2.1", status: .stopped), coglet("b", status: .error)])
        XCTAssertEqual(nodes[0]["kind"] as? String, "coglet")
        XCTAssertEqual(nodes[0]["status"] as? String, "stopped")
        XCTAssertEqual(nodes[0]["subtitle"] as? String, "v2.1 · stopped")
        XCTAssertEqual(nodes[1]["status"] as? String, "error")
        XCTAssertNil(nodes[0]["ioContract"], "no actions: no ioContract")
        XCTAssertTrue(events(nodes[0]).isEmpty)
    }

    func testEventsAreCappedAtTwentyNewestFirstWithoutInventedTime() throws {
        let owned = (0..<25).map { action(owner: "w", id: "id\($0)", epoch: UInt64($0)) }
        let foreign = [action(owner: "other", id: "zz", epoch: 99)]
        let node = project([coglet("w")], actions: owned + foreign)[0]
        let evs = events(node)
        XCTAssertEqual(evs.count, 20)
        XCTAssertTrue(evs.allSatisfy { $0["ts"] == nil && $0["ageMin"] == nil }, "no observation time: none invented")
        XCTAssertEqual(evs[0]["payload"] as? String, "id=id24 · final=false")
        XCTAssertEqual(evs[0]["kind"] as? String, "signal")
        XCTAssertEqual(evs[0]["source"] as? String, "Softmax.Runtime.w")
        XCTAssertEqual(evs[0]["type"] as? String, "speech.speak_chunk")
        XCTAssertFalse(evs.contains { ($0["payload"] as? String)?.contains("id=zz") == true })
    }

    func testEventsSayWhenTheyWereDelivered() throws {
        func event(secondsAgo: TimeInterval) throws -> (ts: String, ageMin: Double) {
            let delivered = action(owner: "w", observedAt: now.addingTimeInterval(-secondsAgo))
            let event = try XCTUnwrap(events(project([coglet("w")], actions: [delivered])[0]).first)
            return (try XCTUnwrap(event["ts"] as? String), try XCTUnwrap(event["ageMin"] as? Double))
        }
        let old = try event(secondsAgo: 90 * 60)
        XCTAssertEqual(old.ageMin, 90)
        XCTAssertEqual(old.ts, "14:30")
        XCTAssertEqual(try event(secondsAgo: 0).ageMin, 0)
        XCTAssertEqual(try event(secondsAgo: 0).ts, "16:00")
        XCTAssertEqual(try event(secondsAgo: 59).ageMin, 0, "whole minutes only")
        XCTAssertEqual(try event(secondsAgo: -30).ageMin, 0, "a clock set back gives no negative age")
        let yesterday = try event(secondsAgo: 17 * 60 * 60)
        XCTAssertEqual(yesterday.ageMin, 1020)
        XCTAssertTrue(yesterday.ts.contains("25 Dec 2026"), yesterday.ts)
        XCTAssertTrue(yesterday.ts.contains("23:00"), yesterday.ts)
    }

    func testFailedActionsAreExceptionsWithTheirReasonAndSuccessfulOnesAreUnchanged() {
        func failed(_ code: String, id: String, text: String? = nil) -> RuntimeAction {
            var result = action(owner: "w", id: id, text: text)
            result.errorCode = code
            return result
        }
        // Array order is oldest first; events are newest first.
        let evs = events(project([coglet("w")], actions: [
            action(owner: "w", id: "ok", text: "spoken"),
            failed("unavailable", id: "refused", text: "never spoken"),
            failed("deadline_exceeded", id: "late"),
            failed("/private/path: boom", id: "odd"),
        ])[0])
        XCTAssertEqual(evs.map { $0["kind"] as? String }, ["exception", "exception", "exception", "signal"])
        XCTAssertEqual(evs.map { $0["summary"] as? String }, [
            "Not completed: unknown reason · Observed speech.speak_chunk action",
            "Not completed: deadline passed · Observed speech.speak_chunk action",
            "Not completed: not available · never spoken",
            "spoken",
        ])
        XCTAssertEqual(evs.map { $0["payload"] as? String }, [
            "id=odd · final=false",
            "id=late · final=false · error=deadline_exceeded",
            "id=refused · final=false · error=unavailable",
            "id=ok · final=false",
        ])
    }

    func testEventSummaryUsesTextOrObservedFallback() {
        let node = project([coglet("w")], actions: [
            action(owner: "w", id: "1", epoch: 1, text: "hello"),
            action(owner: "w", capability: "overlay.render", id: "2", epoch: 2, final: true),
        ])[0]
        let evs = events(node)
        XCTAssertEqual(evs[0]["summary"] as? String, "Observed overlay.render action")
        XCTAssertEqual(evs[0]["payload"] as? String, "id=2 · final=true")
        XCTAssertEqual(evs[1]["summary"] as? String, "hello")
    }

    func testIoContractResponsesAreSortedUniqueObservedCapabilities() throws {
        let node = project([coglet("w"), coglet("idle")], actions: [
            action(owner: "w", capability: "speech.speak_chunk", id: "1"),
            action(owner: "w", capability: "overlay.render", id: "2"),
            action(owner: "w", capability: "speech.speak_chunk", id: "3"),
        ])
        let contract = try XCTUnwrap(node[0]["ioContract"] as? [String: Any])
        XCTAssertEqual(contract["envelope"] as? String, "Surface 0.2 CBOR · observed actions")
        XCTAssertEqual((contract["requests"] as? [Any])?.count, 0)
        XCTAssertEqual((contract["alarms"] as? [Any])?.count, 0)
        let responses = try XCTUnwrap(contract["responses"] as? [[String: Any]])
        XCTAssertEqual(responses.map { $0["name"] as? String }, ["overlay.render", "speech.speak_chunk"])
        XCTAssertEqual(responses[0]["to"] as? String, "Softmax.Surfaces")
        XCTAssertEqual(responses[0]["schema"] as? String, "{ capability: \"overlay.render\", epoch: u64 }")
        XCTAssertNil(node[1]["ioContract"], "a coglet that owns no actions has no ioContract")
    }

    func testProjectionIsStableUnderSortedKeysJSON() throws {
        let coglets = [coglet("coglet:" + String(repeating: "ab", count: 32)), coglet(""), coglet("w"), coglet("w")]
        let acts = (0..<3).map { action(owner: "w", id: "i\($0)", epoch: UInt64($0)) }
        func encode() throws -> Data {
            let nodes = project(coglets, actions: acts)
            XCTAssertTrue(JSONSerialization.isValidJSONObject(nodes))
            return try JSONSerialization.data(withJSONObject: nodes, options: [.sortedKeys])
        }
        let first = try encode()
        for _ in 0..<5 { XCTAssertEqual(try encode(), first) }
    }

    // MARK: Whole-snapshot edge invariants

    private func snapshot(_ model: ShellModel) throws -> [String: Any] {
        let text = try XCTUnwrap(ConsoleSnapshotBuilder.jsonString(model: model))
        return try XCTUnwrap(JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any])
    }

    private func ids(in node: [String: Any]) -> [String] {
        let own = (node["id"] as? String).map { [$0] } ?? []
        return own + ((node["children"] as? [[String: Any]]) ?? []).flatMap { ids(in: $0) }
    }

    func testStoppedRuntimeShowsRootAndRuntimeGroupAsStopped() throws {
        let model = ShellModel(testing: true)
        XCTAssertEqual(model.runtime.state, .stopped)
        XCTAssertNil(model.attentionMessage)
        let root = try XCTUnwrap(try snapshot(model)["root"] as? [String: Any])
        XCTAssertEqual(root["status"] as? String, "stopped")
        let groups = try XCTUnwrap(root["children"] as? [[String: Any]])
        let runtime = try XCTUnwrap(groups.first { $0["id"] as? String == "softmax.runtime" })
        XCTAssertEqual(runtime["status"] as? String, "stopped")
    }

    func testExceptionsEdgeAppearsOnlyOnRuntimeErrorOrAttention() throws {
        let model = ShellModel(testing: true)
        func edgeIDs() throws -> [String] {
            (try snapshot(model)["edges"] as? [[String: Any]] ?? []).compactMap { $0["id"] as? String }
        }
        XCTAssertEqual(model.runtime.state, .stopped)
        XCTAssertNil(model.attentionMessage)
        XCTAssertFalse(try edgeIDs().contains("e.rt.exc"))
        model.message = "Test attention"
        XCTAssertNotNil(model.attentionMessage)
        let attention = try snapshot(model)
        XCTAssertTrue((attention["edges"] as? [[String: Any]] ?? []).contains { $0["id"] as? String == "e.rt.exc" })
        model.message = nil
        XCTAssertFalse(try edgeIDs().contains("e.rt.exc"))
    }

    func testRootSaysWhyItNeedsAttention() throws {
        let model = ShellModel(testing: true)
        let fixed = "Local Softmax macOS companion Cogent runtime and surface adapters."
        func root() throws -> [String: Any] {
            try XCTUnwrap(try snapshot(model)["root"] as? [String: Any])
        }
        func assertQuiet() throws {
            let quiet = try root()
            XCTAssertNil(quiet["note"])
            XCTAssertEqual(quiet["description"] as? String, fixed)
        }
        try assertQuiet()

        model.message = "Launch at login: not permitted"
        let said = try root()
        XCTAssertEqual(said["status"] as? String, "attention")
        XCTAssertEqual(said["note"] as? String, "Launch at login: not permitted")
        XCTAssertEqual(said["description"] as? String, "Launch at login: not permitted · " + fixed)

        let limit = ConsoleSnapshotBuilder.attentionTextLimit
        model.message = "first\n\n" + String(repeating: "x", count: limit * 2)
        let clipped = try XCTUnwrap(try root()["note"] as? String)
        XCTAssertEqual(clipped.count, limit)
        XCTAssertTrue(clipped.hasPrefix("first x"))
        XCTAssertTrue(clipped.hasSuffix("…"))
        XCTAssertEqual(try root()["description"] as? String, clipped + " · " + fixed)

        model.message = nil
        try assertQuiet()
    }

    func testEveryEdgeEndpointResolvesToAKnownNodeOrGroup() throws {
        let model = ShellModel(testing: true)
        model.message = "Test attention" // include the conditional exceptions edge
        let obj = try snapshot(model)
        let root = try XCTUnwrap(obj["root"] as? [String: Any])
        var known = Set(ids(in: root))
        for key in ["externals", "substrates"] {
            known.formUnion((obj[key] as? [[String: Any]] ?? []).compactMap { $0["id"] as? String })
        }
        XCTAssertTrue(known.isSuperset(of: ["softmax.runtime", "softmax.surfaces"]))
        let edges = try XCTUnwrap(obj["edges"] as? [[String: Any]])
        XCTAssertFalse(edges.isEmpty)
        XCTAssertEqual(Set(edges.compactMap { $0["id"] as? String }).count, edges.count, "edge ids are unique")
        for edge in edges {
            let id = edge["id"] as? String ?? "?"
            XCTAssertTrue(known.contains(edge["source"] as? String ?? ""), "edge \(id) source unresolved")
            XCTAssertTrue(known.contains(edge["target"] as? String ?? ""), "edge \(id) target unresolved")
        }
    }

    func testSnapshotJSONIsStableUnderSortedKeys() throws {
        let model = ShellModel(testing: true)
        let first = try XCTUnwrap(ConsoleSnapshotBuilder.jsonString(model: model))
        for _ in 0..<5 { XCTAssertEqual(ConsoleSnapshotBuilder.jsonString(model: model), first) }
    }
}
