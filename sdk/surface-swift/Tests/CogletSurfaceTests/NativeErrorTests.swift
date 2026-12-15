import XCTest
import CogletTypes
@testable import CogletSurface

private final class ErrorLedger: SurfaceLedgerStore {
    var bytes: [UInt8] = [0xa0]
    func load() throws -> [UInt8] { bytes }
    func save(_ bytes: [UInt8]) throws { self.bytes = bytes }
}

private final class ErrorBackend: SurfaceNativeBackend {
    enum Phase: CaseIterable { case preflight, begin, read, completion }
    let phase: Phase
    var begins = 0
    init(_ phase: Phase) { self.phase = phase }
    func preflight(action: CBORValue, now: UInt64) throws {
        if phase == .preflight { throw NativeSurfaceError("unavailable", message: "") }
    }
    func begin(action: CBORValue, epoch: UInt64, now: UInt64) throws -> NativeSurfaceResult? {
        begins += 1
        if phase == .begin { throw NativeSurfaceError("unavailable", message: "") }
        return nil
    }
    func read(operation: String, args: CBORValue, owner: String, now: UInt64) throws -> CBORValue {
        throw NativeSurfaceError("unavailable", message: "")
    }
    func stop(owner: String?) {}
}

final class NativeErrorTests: XCTestCase {
    func testEmptyBackendDiagnosticsProduceFailureReceiptsWithoutDisconnect() throws {
        let identity = "surface:" + String(repeating: "a", count: 64)
        let owner = "coglet:" + String(repeating: "b", count: 64)
        let id = String(repeating: "1", count: 32)
        for phase in ErrorBackend.Phase.allCases {
            let backend = ErrorBackend(phase)
            let session = try SurfaceSession(identity: identity, boundCoglets: [owner],
                operations: SurfaceOperation.builtins.filter { $0.entry == "expression.control" },
                store: ErrorLedger(), backend: backend,
                initialGrants: [.init(coglet: owner,
                    operations: ["expression.set_expression", "expression.state"],
                    resources: ["display.face"], expires: 10_000_000)],
                clock: { 0 }, correlation: { id })
            try session.start(); _ = session.drain()
            try session.receive(SurfaceWire.encode(.message("hello_reply", .record([
                ("selection", .record([("version", .text("0.1"))])),
                ("correlation_id", .text(id))])), from: .runtime))
            _ = session.drain()
            let request: CBORValue
            if phase == .read {
                request = .message("read", .record([
                    ("coglet", .text(owner)), ("capability", .text("expression.state")),
                    ("args", .map([])), ("deadline", .unsigned(1_000_000)),
                    ("grant_epoch", .unsigned(session.grantEpoch)), ("correlation_id", .text(id))]))
            } else {
                request = .message("act", .record([
                    ("grant_epoch", .unsigned(session.grantEpoch)), ("action", .record([
                        ("id", .text(id)), ("coglet", .text(owner)),
                        ("capability", .text("expression.set_expression")),
                        ("args", .record([("expression", .text("listening")),
                            ("intensity", .unsigned(500)), ("duration_ms", .unsigned(1000))])),
                        ("deadline", .unsigned(1_000_000)), ("correlation_id", .text(id))]))]))
            }
            let bytes = try SurfaceWire.encode(request, from: .runtime)
            try session.receive(bytes)
            if phase == .completion {
                try session.complete(owner: owner, id: id, epoch: session.grantEpoch,
                    result: .failed(NativeSurfaceError("unavailable", message: "")))
            }
            let replies = try session.drain().map { try SurfaceWire.decode($0, from: .surface) }
            let receipt = try XCTUnwrap(replies.last)
            let result = try XCTUnwrap(phase == .begin || phase == .completion
                ? receipt["body"]?["payload"] : receipt["body"])
            XCTAssertEqual(result["error"]?["code"], .text("unavailable"))
            XCTAssertEqual(result["error"]?["message"], .text("unavailable"))
            if phase == .preflight { XCTAssertEqual(result["accepted"], .boolean(false)) }
            if phase == .read { XCTAssertEqual(result["ok"], .boolean(false)) }
            if phase == .begin || phase == .completion { XCTAssertEqual(result["status"], .text("failed")) }
            // An identical historical retry returns the same failure, without
            // reexecuting the backend. Ordinary failure must not retire the link.
            if phase != .read {
                let begins = backend.begins
                try session.receive(bytes)
                let retried = try session.drain().map { try SurfaceWire.decode($0, from: .surface) }
                if phase == .preflight {
                    XCTAssertEqual(retried.last, receipt)
                } else {
                    XCTAssertEqual(retried.last?["body"]?["payload"], result)
                }
                XCTAssertEqual(backend.begins, begins)
            }
            try session.tick()
            try session.close()
        }
    }
    func testExplicitEmptyMessageRemainsAValidError() throws {
        let error = NativeSurfaceError("unavailable", message: "")
        try CBORCodec.validate("common::error", error.value)
        XCTAssertEqual(error.value["message"], .text("unavailable"))
    }

    func testDefaultAndNonemptyMessagesArePreserved() throws {
        for message: String? in [nil, "backend stopped", " ", "é"] {
            let error = NativeSurfaceError("cancelled", message: message)
            try CBORCodec.validate("common::error", error.value)
            XCTAssertEqual(error.value["message"], .text(message ?? "cancelled"))
        }
        let error = NativeSurfaceError("internal", message: String(repeating: "é", count: 2048))
        try CBORCodec.validate("common::error", error.value)
        XCTAssertEqual(error.value["message"], .text(String(repeating: "é", count: 1024)))
    }
}
