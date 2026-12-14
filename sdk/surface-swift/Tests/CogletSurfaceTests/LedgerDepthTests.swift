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
