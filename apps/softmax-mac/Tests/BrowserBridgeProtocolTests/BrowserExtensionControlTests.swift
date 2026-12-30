import XCTest
import Foundation
#if canImport(SoftmaxBrowserKit)
import SoftmaxBrowserKit
#endif
#if canImport(SoftmaxBrowser)
import SoftmaxBrowser
#endif

final class BrowserExtensionControlTests: XCTestCase {
    func testNativeRequestsAreClosedAndNeverGuestOperations() throws {
        let id = String(repeating: "a", count: 32), context = BrowserTaskContext(taskID: "setup")
        for operation in BrowserExtensionControl.operations {
            XCTAssertThrowsError(try BrowserOperationPolicy.validateGuest(operation: operation, args: .object([:])))
            let args: BrowserJSON = operation == "extension.enable" ? .object(["user_gesture": .bool(true)]) : .object([:])
            XCTAssertNoThrow(try BrowserEnvelope.encodeRequest(id: id, operation: operation, args: args, context: context))
            for bad in [BrowserJSON.null, .object(["approved": .bool(true)]), .object(["user_gesture": .bool(false)]),
                        .object(["user_gesture": .string("true")]), .object(["user_gesture": .bool(true), "task_id": .string("t")])] {
                XCTAssertThrowsError(try BrowserEnvelope.encodeRequest(id: id, operation: operation, args: bad, context: context))
            }
        }
        XCTAssertThrowsError(try BrowserExtensionControl.validateRequest(operation: "extension.enable", args: .object([:])))
        XCTAssertEqual(BrowserOperationPolicy.outboundOperations.filter(BrowserExtensionControl.allowedWhileDisabled).sorted(),
                       ["extension.enable", "extension.status", "task.end"])
        for op in BrowserOperationPolicy.guestOperations { XCTAssertFalse(BrowserExtensionControl.allowedWhileDisabled(op)) }
        XCTAssertFalse(try BrowserExtensionControl.validateResult(.object(["enabled": .bool(false), "can_enable": .bool(true)])))
        for bad in [BrowserJSON.object([:]), .object(["enabled": .bool(true)]),
                    .object(["enabled": .bool(true), "can_enable": .bool(false)]),
                    .object(["enabled": .int(1), "can_enable": .bool(true)]),
                    .object(["enabled": .bool(true), "can_enable": .bool(true), "page": .string("secret")])] {
            XCTAssertThrowsError(try BrowserExtensionControl.validateResult(bad))
        }
    }

    func testDisabledReasonsRequireOptInAndFixedPermissionDeniedPair() throws {
        let id = String(repeating: "a", count: 32)
        func frame(_ code: String, _ message: String, _ reason: BrowserJSON?) throws -> Data {
            var fields: [String: BrowserJSON] = ["code": .string(code), "message": .string(message)]
            fields["reason"] = reason
            return try BrowserJSON.object(["id": .string(id), "error": .object(fields)]).serialized()
        }
        var context = BrowserTaskContext(taskID: "t")
        XCTAssertNil(context.json()["disabled_reasons"])
        context.disabledReasons = true
        XCTAssertEqual(context.json()["disabled_reasons"], .bool(true))
        for reason in BrowserDisabledReason.allCases {
            let data = try frame("permission_denied", reason.message, .string(reason.rawValue))
            XCTAssertThrowsError(try BrowserEnvelope.decodeInbound(data))
            XCTAssertEqual(try BrowserEnvelope.decodeInbound(data, disabledReasons: true),
                           .failure(id: id, error: .permissionDenied(reason.message)))
            XCTAssertThrowsError(try BrowserEnvelope.decodeInbound(frame("unavailable", reason.message, .string(reason.rawValue)), disabledReasons: true))
            XCTAssertThrowsError(try BrowserEnvelope.decodeInbound(frame("permission_denied", "page text", .string(reason.rawValue)), disabledReasons: true))
            XCTAssertNoThrow(try BrowserEnvelope.decodeInbound(frame("permission_denied", reason.message, nil)))
        }
        for reason in [BrowserJSON.string("page text"), .bool(true), .null] {
            XCTAssertThrowsError(try BrowserEnvelope.decodeInbound(frame("permission_denied", "Softmax is turned off in the extension", reason), disabledReasons: true))
        }
        XCTAssertThrowsError(try BrowserEnvelope.decodeInbound(Data(#"{"type":"extension.enable"}"#.utf8)))
    }

    private final class Peer: BrowserBridgeTransport, @unchecked Sendable {
        let lock = NSLock()
        var deliver: (@Sendable (Data) async -> Void)?
        var enabled = false
        var unsupported = false
        var operations: [String] = []
        func send(_ data: Data) throws {
            let message = try BrowserJSON.parse(data, maxBytes: 4096)
            guard let id = message["id"], let op = message["operation"]?.stringValue else { return }
            let reply: BrowserJSON = lock.withLock {
                operations.append(op)
                if unsupported { return .object(["id": id, "error": .object(["code": .string("unsupported"), "message": .string("unknown browser operation")])]) }
                if op == "extension.enable" { enabled = true }
                let result: BrowserJSON = BrowserExtensionControl.operations.contains(op)
                    ? .object(["enabled": .bool(enabled), "can_enable": .bool(true)]) : .object([:])
                if !enabled && !BrowserExtensionControl.allowedWhileDisabled(op) {
                    return .object(["id": id, "error": .object(["code": .string("permission_denied"),
                        "message": .string(BrowserDisabledReason.extensionOff.message), "reason": .string("extension_off")])])
                }
                return .object(["id": id, "result": result])
            }
            let body = try reply.serialized()
            Task { await deliver?(body) }
        }
        func close() {}
        var log: [String] { lock.withLock { operations } }
    }
    private struct Person: BrowserConsentPresenting {
        let answer: @Sendable () async -> Bool
        func requestConsent(_ request: BrowserConsentRequest) async -> Bool { await answer() }
        func cancelAll() async {}
    }
    private func rig(_ answer: @escaping @Sendable () async -> Bool) async -> (BrowserBridgeAdapter, Peer) {
        let peer = Peer()
        let adapter = BrowserBridgeAdapter(policy: { BrowserPolicySnapshot() }, consent: Person(answer: answer))
        let generation = await adapter.attach(peer)
        peer.deliver = { await adapter.receive($0, generation: generation) }
        return (adapter, peer)
    }
    func testDisabledStateEnableNeedsConsentAndDoesNotStartOrResumeTask() async throws {
        let (adapter, peer) = await rig { true }
        let off = try await adapter.extensionStatus()
        XCTAssertFalse(off)
        do { try await adapter.beginTask(cogletID: "owner", label: nil, taskID: "old"); XCTFail("disabled") }
        catch { XCTAssertEqual((error as? BrowserBridgeError)?.code, "permission_denied") }
        await adapter.kill(reason: "user_toolbar_stop", notifyExtension: false)
        try await adapter.enableExtensionFromPersonClick()
        XCTAssertEqual(peer.log, ["extension.status", "task.begin", "extension.status", "extension.enable"])
        let ended = await adapter.endTask(cogletID: "owner", taskID: "old")
        XCTAssertTrue(ended)
        // Enabling only changes the switch. A new task and new approvals are still required.
        XCTAssertEqual(peer.log.last, "task.end")
        await adapter.shutdown()
    }
    func testDeclineUnsupportedAndStopDuringConsentNeverEnable() async throws {
        let (declined, first) = await rig { false }
        do { try await declined.enableExtensionFromPersonClick(); XCTFail("declined") } catch {}
        XCTAssertEqual(first.log, ["extension.status"])
        let (old, second) = await rig { XCTFail("unsupported must not ask"); return true }
        second.unsupported = true
        do { try await old.enableExtensionFromPersonClick(); XCTFail("unsupported") }
        catch { XCTAssertEqual((error as? BrowserBridgeError)?.code, "unsupported") }
        XCTAssertEqual(second.log, ["extension.status"])
        let gate = Gate()
        let (stopped, third) = await rig { await gate.ask() }
        let enable = Task { try await stopped.enableExtensionFromPersonClick() }
        while !gate.waiting { await Task.yield() }
        await stopped.kill(reason: "user_toolbar_stop", notifyExtension: false)
        gate.finish()
        do { try await enable.value; XCTFail("Stop must win") }
        catch { XCTAssertEqual((error as? BrowserBridgeError)?.code, "cancelled") }
        XCTAssertEqual(third.log, ["extension.status"])
        await declined.shutdown(); await old.shutdown(); await stopped.shutdown()
    }
    private final class Gate: @unchecked Sendable {
        let lock = NSLock()
        var continuation: CheckedContinuation<Bool, Never>?
        var waiting: Bool { lock.withLock { continuation != nil } }
        func ask() async -> Bool { await withCheckedContinuation { c in lock.withLock { continuation = c } } }
        func finish() { let c = lock.withLock { let c = continuation; continuation = nil; return c }; c?.resume(returning: true) }
    }
}
