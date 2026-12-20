import XCTest
import Foundation
import CogletTypes
@testable import CogletSurface

final class LedgerDepthTests: XCTestCase {
    private let identity = "surface:" + String(repeating: "a", count: 64)
    private let owner = "coglet:" + String(repeating: "b", count: 64)
    private let id = String(repeating: "1", count: 32)
    private let correlation = String(repeating: "2", count: 32)

    private func nestedMap(_ count: Int) -> CBORValue {
        (0..<count).reduce(CBORValue.unsigned(UInt64.max)) { value, _ in
            .record([("nested", value)])
        }
    }

    private func action() throws -> [UInt8] {
        try SurfaceWire.encode(.message("act", .record([
            ("grant_epoch", .unsigned(1)), ("action", .record([
                ("id", .text(id)), ("coglet", .text(owner)),
                ("capability", .text("expression.set_expression")), ("args", .map([])),
                ("deadline", .unsigned(100)), ("correlation_id", .text(correlation))]))])), from: .runtime)
    }

    private func accept(rejected: Bool = false, depth: Int = 0) -> CBORValue {
        var fields: [(String, CBORValue)] = [
            ("id", .text(id)), ("correlation_id", .text(correlation)), ("accepted", .boolean(!rejected))]
        if rejected {
            fields.append(("error", .record([
                ("code", .text("invalid_argument")), ("message", .text("rejected")),
                ("retryable", .boolean(false)), ("details", nestedMap(depth))])))
        }
        return .record(fields)
    }

    private func outcome(depth: Int = 1) -> CBORValue {
        .record([("id", .text(id)), ("correlation_id", .text(correlation)),
            ("status", .text("succeeded")), ("result", nestedMap(depth))])
    }

    private func event(_ outcome: CBORValue) -> CBORValue {
        .message("event", .record([("source", .text(identity)), ("kind", .text("action.outcome")),
            ("seq", .unsigned(0)), ("logical_time", .unsigned(0)),
            ("payload", outcome), ("correlation_id", .text(correlation))]))
    }

    private func fixture(_ body: (URL, FileSurfaceLedger) throws -> Void) throws {
        let parent = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: parent, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: parent) }
        let directory = parent.appendingPathComponent("identity")
        try body(directory, FileSurfaceLedger(directory: directory, newIdentity: true))
    }

    private func opaque(_ value: CBORValue) throws -> CBORValue {
        .text(Data(try CBORCodec.encodeProfile(value)).base64EncodedString())
    }

    private func snapshot(accept: CBORValue, outcome: CBORValue, key: String? = nil) throws -> [UInt8] {
        try CBORCodec.encodeProfile(.record([
            ("identity", .text(identity)), ("epoch", .unsigned(7)), ("sequence", .unsigned(9)),
            ("killed", .boolean(false)), ("running", .boolean(false)),
            ("records", .record([(key ?? owner + "/" + id, .record([
                ("envelope", .text(Data(try action()).base64EncodedString())),
                ("accept", accept), ("outcome", outcome)]))]))]))
    }

    func testLegacyReceiptsLoadAndMigrateWithoutChangingDeterministicValues() throws {
        for rejected in [false, true] {
            for terminal in rejected ? [false] : [false, true] {
                try fixture { directory, store in
                    let admission = accept(rejected: rejected, depth: 2)
                    let result = outcome(depth: 2)
                    try store.save(snapshot(accept: admission, outcome: .array(terminal ? [result] : [])))
                    let ledger = try SurfaceLedger(store: store, identity: identity)
                    XCTAssertEqual(ledger.epoch, 7)
                    XCTAssertEqual(ledger.sequence, 9)
                    XCTAssertFalse(ledger.killed)
                    let record = try XCTUnwrap(ledger.records[owner + "/" + id])
                    XCTAssertEqual(try CBORCodec.encodeProfile(record.accept), try CBORCodec.encodeProfile(admission))
                    XCTAssertEqual(try record.outcome.map(CBORCodec.encodeProfile), try terminal ? CBORCodec.encodeProfile(result) : nil)
                    try ledger.save()
                    let root = try CBORCodec.decodeProfile(store.load())
                    XCTAssertEqual(root["records"]?[owner + "/" + id]?["accept"], try opaque(admission))
                    let reopened = try SurfaceLedger(store: FileSurfaceLedger(directory: directory), identity: identity)
                    XCTAssertEqual(reopened.records[owner + "/" + id]?.accept, record.accept)
                    XCTAssertEqual(reopened.records[owner + "/" + id]?.outcome, record.outcome)
                }
            }
        }
    }

    func testMalformedOpaqueAndMixedFormatsFailClosedWithoutRewriting() throws {
        let goodAccept = try opaque(accept()), goodOutcome = try opaque(outcome())
        let badBytes: [[UInt8]] = [[], [0xff], [0xa0, 0xa0], [0x18, 0x00], [0x40], [0xc0, 0xa0],
            [0xa2, 0x61, 0x61, 0x00, 0x61, 0x61, 0x00]]
        var cases: [(CBORValue, CBORValue)] = [
            (.text("not base64!"), .null), (goodAccept, .text("!")),
            (accept(), .null), (goodAccept, .array([])), (accept(), goodOutcome),
            (accept(), .array([outcome(), outcome()])), (.null, .null)]
        for bytes in badBytes {
            let malformed = CBORValue.text(Data(bytes).base64EncodedString())
            cases.append((malformed, .null))
            cases.append((goodAccept, malformed))
        }
        for (admission, terminal) in cases {
            try fixture { _, store in
                let original = try snapshot(accept: admission, outcome: terminal)
                try store.save(original)
                XCTAssertThrowsError(try SurfaceLedger(store: store, identity: identity))
                XCTAssertEqual(try store.load(), original)
            }
        }
    }

    private func replacing(_ value: CBORValue, _ key: String, _ replacement: CBORValue) -> CBORValue {
        guard case .map(let entries) = value else { return value }
        return .map(entries.map { CBORMapEntry($0.key, $0.key == key ? replacement : $0.value) })
    }

    func testOpaqueReceiptsStillRequireSchemaAndMatchingIDs() throws {
        let other = CBORValue.text(String(repeating: "3", count: 32))
        var cases: [(CBORValue, CBORValue?, String?)] = [
            (accept(), outcome(), owner + "/wrong"),
            (accept(rejected: true), outcome(), nil),
            (replacing(accept(), "accepted", .text("true")), nil, nil),
            (accept(), replacing(outcome(), "status", .text("unknown")), nil),
            (.map([]), nil, nil), (accept(), .map([]), nil)]
        for field in ["id", "correlation_id"] {
            cases.append((replacing(accept(), field, other), nil, nil))
            cases.append((accept(), replacing(outcome(), field, other), nil))
        }
        for (admission, terminal, key) in cases {
            for legacy in [false, true] {
                try fixture { _, store in
                    let savedAccept = try legacy ? admission : opaque(admission)
                    let savedOutcome = try legacy ? CBORValue.array(terminal.map { [$0] } ?? []) : terminal.map(opaque) ?? .null
                    let original = try snapshot(accept: savedAccept, outcome: savedOutcome, key: key)
                    try store.save(original)
                    XCTAssertThrowsError(try SurfaceLedger(store: store, identity: identity))
                    XCTAssertEqual(try store.load(), original)
                }
            }
        }
    }

    func testMaximumDepthWireOutcomeSavesAndReopensExactly() throws {
        // event -> body -> payload -> 61 result maps -> scalar at depth 64.
        let terminal = try CBORCodec.decodeProfile(CBORCodec.encodeProfile(outcome(depth: 61)))
        let wire = try SurfaceWire.encode(event(terminal), from: .surface)
        XCTAssertEqual(try SurfaceWire.encode(SurfaceWire.decode(wire, from: .surface), from: .surface), wire)
        XCTAssertThrowsError(try SurfaceWire.encode(event(outcome(depth: 62)), from: .surface))
        try fixture { directory, store in
            let ledger = try SurfaceLedger(store: store, identity: identity)
            let envelope = try action(), admitted = try CBORCodec.decodeProfile(CBORCodec.encodeProfile(accept()))
            ledger.records[owner + "/" + id] = .init(envelope: envelope, accept: admitted, outcome: terminal)
            try ledger.save()
            let reopened = try SurfaceLedger(store: FileSurfaceLedger(directory: directory), identity: identity)
            let record = try XCTUnwrap(reopened.records[owner + "/" + id])
            XCTAssertEqual(record.envelope, envelope)
            XCTAssertEqual(record.accept, admitted)
            XCTAssertEqual(record.outcome, terminal)
            XCTAssertEqual(try SurfaceWire.encode(event(try XCTUnwrap(record.outcome)), from: .surface), wire)
        }
    }

    func testMaximumDepthWireRejectionSavesAndReopensExactly() throws {
        let rejected = try CBORCodec.decodeProfile(CBORCodec.encodeProfile(accept(rejected: true, depth: 61)))
        let wire = try SurfaceWire.encode(.message("accept", rejected), from: .surface)
        XCTAssertThrowsError(try SurfaceWire.encode(.message("accept", accept(rejected: true, depth: 62)), from: .surface))
        try fixture { directory, store in
            let ledger = try SurfaceLedger(store: store, identity: identity)
            ledger.records[owner + "/" + id] = .init(envelope: try action(), accept: rejected)
            try ledger.save()
            let reopened = try SurfaceLedger(store: FileSurfaceLedger(directory: directory), identity: identity)
            let record = try XCTUnwrap(reopened.records[owner + "/" + id])
            XCTAssertNil(record.outcome)
            XCTAssertEqual(record.accept, rejected)
            XCTAssertEqual(try SurfaceWire.encode(.message("accept", record.accept), from: .surface), wire)
        }
    }
}
