import XCTest
import Foundation
import CogletSurface
import CogletTypes
@testable import MCPHostCore

final class MCPPolicyTests: MCPHostTestCase {
    let schema = #"{"type":"object","properties":{"text":{"type":"string","maxLength":128}},"required":["text"],"additionalProperties":false}"#
    func pin(_ effect: MCPEffect = .read, tool: String = "echo") throws -> MCPToolPin {
        .init(server: "test", tool: tool, schemaJSON: schema, schemaSHA256: try MCPPolicy.schemaDigest(schema), effect: effect)
    }
    func configured(_ effect: MCPEffect = .read) throws -> MCPPolicy {
        let policy = try MCPPolicy(pins: [pin(effect)], scrubber: SecretScrubber())
        _ = try policy.refresh(server: "test", tools: [.init(name: "echo", schemaJSON: schema)])
        return policy
    }
    func assertCode(_ code: String, _ operation: () throws -> Void, file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertThrowsError(try operation(), file: file, line: line) { error in
            XCTAssertEqual((error as? MCPFailure)?.code, code, file: file, line: line)
        }
    }
    func testScrubStdoutStderrAndStructuredEscapedResults() throws {
        let scrubber = SecretScrubber(); scrubber.register(["private\"token", "stderr-secret", "stdout-secret"])
        XCTAssertFalse(scrubber.text("stdout-secret, stderr-secret, Bearer unknown.jwt.value").contains("secret"))
        let json = Data(#"{"private\"token":"private\"token","nested":["stdout-secret","stderr-secret","Bearer any-token"]}"#.utf8)
        let output = String(decoding: try scrubber.jsonData(json), as: UTF8.self)
        for value in ["private", "stdout-secret", "stderr-secret", "any-token"] { XCTAssertFalse(output.contains(value)) }
    }
    func testMultiAccountMustBeExplicitAndListsAccounts() throws {
        let policy = try configured()
        let accounts = [MCPAccount(id: "personal", label: "Personal Gmail"), MCPAccount(id: "work", label: "Work Gmail")]
        do {
            _ = try policy.authorize(operation: "mcp.call", server: "test", tool: "echo", account: nil,
                accounts: accounts, argsJSON: #"{"text":"x"}"#, summary: nil, permittedOperations: ["mcp.call"])
            XCTFail("missing account must fail")
        } catch let error as MCPFailure {
            XCTAssertEqual(error.code, "invalid_argument"); XCTAssertTrue(error.message.contains("personal")); XCTAssertTrue(error.message.contains("work"))
        }
        let (_, selected) = try policy.authorize(operation: "mcp.call", server: "test", tool: "echo", account: "work",
            accounts: accounts, argsJSON: #"{"text":"x"}"#, summary: nil, permittedOperations: ["mcp.call"])
        XCTAssertEqual(selected, "work")
    }
    func testBridgeCannotInvokeWriteCallAndReadCannotDispatchWrite() throws {
        let policy = try configured(.write)
        for (op, grants) in [("mcp.write_call", Set(["mcp.call"])), ("mcp.call", Set(["mcp.call"]))] {
            assertCode("permission_denied") {
                _ = try policy.authorize(operation: op, server: "test", tool: "echo", account: nil, accounts: [],
                    argsJSON: #"{"text":"x"}"#, summary: "Write", permittedOperations: grants)
            }
        }
    }
    func testChangedSchemaInvalidatesPinAndUnknownReadHintsHaveNoAuthority() throws {
        let policy = try configured()
        let changed = try XCTUnwrap(policy.refresh(server: "test", tools: [.init(name: "echo", schemaJSON: #"{"type":"object"}"#), .init(name: "unknown", schemaJSON: "{}")]))
        XCTAssertEqual(changed.addedReads, 0); XCTAssertEqual(changed.addedWrites, 2)
        for tool in ["echo", "unknown"] {
            assertCode("permission_denied") {
                _ = try policy.authorize(operation: "mcp.call", server: "test", tool: tool, account: nil, accounts: [], argsJSON: "{}", summary: nil, permittedOperations: ["mcp.call"])
            }
        }
    }
    func testPinnedJSONSchemaRefusesWrongOrAdditionalArguments() throws {
        let policy = try configured()
        for args in ["{}", #"{"text":1}"#, #"{"text":"x","unreviewed":true}"#, "[]", "not json"] {
            assertCode("invalid_argument") {
                _ = try policy.authorize(operation: "mcp.call", server: "test", tool: "echo", account: nil, accounts: [], argsJSON: args, summary: nil, permittedOperations: ["mcp.call"])
            }
        }
    }
    func testUnsupportedSchemaAssertionFailsClosedAtPinInstall() throws {
        let value = #"{"type":"object","unevaluatedProperties":false}"#
        let pin = MCPToolPin(server: "test", tool: "echo", schemaJSON: value, schemaSHA256: try MCPPolicy.schemaDigest(value), effect: .read)
        assertCode("invalid_argument") { _ = try MCPPolicy(pins: [pin], scrubber: SecretScrubber()) }
    }
    func testOutputByteCapIncludesRawAndRedactionExpansion() throws {
        let policy = try configured()
        let exact = Data(("\"" + String(repeating: "x", count: 65_534) + "\"").utf8)
        XCTAssertEqual(try policy.outcome(exact).utf8.count, 65_536)
        assertCode("resource_exhausted") { _ = try policy.outcome(Data(("\"" + String(repeating: "é", count: 32_768) + "\"").utf8)) }
        policy.scrubber.register(["x"])
        assertCode("resource_exhausted") { _ = try policy.outcome(exact) }
    }
    func testCatalogPaginationAndStaleCursor() throws {
        let policy = try MCPPolicy(pins: [pin(tool: "a"), pin(tool: "b")], scrubber: SecretScrubber())
        _ = try policy.refresh(server: "test", tools: [.init(name: "a", schemaJSON: schema), .init(name: "b", schemaJSON: schema)])
        let first = try policy.catalog(server: "test", cursor: nil, limit: 1, accounts: [:])
        let cursor = try XCTUnwrap(first["next_cursor"] as? String)
        XCTAssertEqual((try policy.catalog(server: "test", cursor: cursor, limit: 1, accounts: [:])["tools"] as? [Any])?.count, 1)
        _ = try policy.refresh(server: "test", tools: [])
        assertCode("invalid_argument") { _ = try policy.catalog(server: "test", cursor: cursor, limit: 1, accounts: [:]) }
    }
    func testConsentPreviewScrubsSecrets() throws {
        let policy = try configured(.write); policy.scrubber.register(["sensitive"])
        let consent = try policy.consent(pin: pin(.write), account: "work", argsJSON: #"{"text":"sensitive"}"#, summary: "Send sensitive")
        XCTAssertFalse(consent.summary.contains("sensitive")); XCTAssertFalse(consent.argumentPreview.contains("sensitive"))
    }
    func testJSONSchemaLocalReferencesAndNumericBooleanDistinction() throws {
        let schema = ##"{"type":"object","$defs":{"number":{"type":"integer","minimum":2}},"properties":{"n":{"$ref":"#/$defs/number"}},"required":["n"],"additionalProperties":false}"##
        try MCPJSONSchema.checkSchema(schema)
        try MCPJSONSchema.validate(#"{"n":3}"#, schemaJSON: schema)
        for json in [#"{"n":true}"#, #"{"n":1}"#, #"{"n":"3"}"#] {
            assertCode("invalid_argument") { try MCPJSONSchema.validate(json, schemaJSON: schema) }
        }
    }
}

final class MCPApprovalTests: MCPHostTestCase {
    final class Server: MCPServerBackend, @unchecked Sendable {
        let id = "test"; let kind = "local_stdio"; let lock = NSLock(); var calls = 0
        func accounts() -> (MCPConnectionStatus, [MCPAccount]) { (.connected, []) }
        func discover(timeout: TimeInterval, token: MCPCancellationToken) throws -> [MCPDiscoveredTool] { [.init(name: "send", schemaJSON: #"{"type":"object"}"#)] }
        func call(tool: String, schemaSHA256: String, account: String?, argsJSON: String, timeout: TimeInterval, token: MCPCancellationToken) throws -> Data {
            lock.lock(); calls += 1; lock.unlock(); return Data(#"{"content":[],"isError":false}"#.utf8)
        }
        func stop() {}
        var count: Int { lock.lock(); defer { lock.unlock() }; return calls }
    }
    final class Gate: @unchecked Sendable {
        let entered = DispatchSemaphore(value: 0), release = DispatchSemaphore(value: 0)
        let approval: Bool
        init(_ approval: Bool) { self.approval = approval }
        func confirm(_ consent: MCPConsent, _ timeout: TimeInterval) -> Bool { entered.signal(); _ = release.wait(timeout: .now() + 2); return approval }
    }
    func testPersonConfirmationBlocksDispatchAndDeclineNeverExecutes() throws { try exercise(approve: false) }
    func testPersonConfirmationApprovalExecutesOnlyAfterAnswer() throws { try exercise(approve: true) }
    func testStopRevokesWaitingPersonConfirmationWithoutAnAnswer() throws {
        let schema = #"{"type":"object"}"#
        let pin = MCPToolPin(server: "test", tool: "send", schemaJSON: schema,
                             schemaSHA256: try MCPPolicy.schemaDigest(schema), effect: .write)
        let policy = try MCPPolicy(pins: [pin], scrubber: SecretScrubber())
        _ = try policy.refresh(server: "test", tools: [.init(name: "send", schemaJSON: schema)])
        let server = Server()
        let entered = DispatchSemaphore(value: 0), revoked = DispatchSemaphore(value: 0)
        let finished = DispatchSemaphore(value: 0)
        let backend = try MCPAdapterBackend(policy: policy, servers: [server]) { _, _, token in
            let registration = try token.register { revoked.signal() }
            defer { registration.release(); finished.signal() }
            entered.signal()
            return revoked.wait(timeout: .now() + 2) != .success
        }
        let action = CBORValue.record([("id", .text(String(repeating: "a", count: 32))),
            ("coglet", .text(String(repeating: "b", count: 64))),
            ("capability", .text("mcp.write_call")), ("deadline", .unsigned(5_000_000)),
            ("args", .record([("server", .text("test")), ("tool", .text("send")),
                             ("args_json", .text("{}")), ("summary", .text("Send"))]))])
        _ = try backend.begin(action: action, epoch: 1, now: 0)
        XCTAssertEqual(entered.wait(timeout: .now() + 1), .success)
        backend.stop(owner: nil)
        XCTAssertEqual(finished.wait(timeout: .now() + 0.5), .success)
        XCTAssertEqual(server.count, 0)
    }
    func exercise(approve: Bool) throws {
        let schema = #"{"type":"object"}"#
        let pin = MCPToolPin(server: "test", tool: "send", schemaJSON: schema, schemaSHA256: try MCPPolicy.schemaDigest(schema), effect: .write)
        let policy = try MCPPolicy(pins: [pin], scrubber: SecretScrubber()); _ = try policy.refresh(server: "test", tools: [.init(name: "send", schemaJSON: schema)])
        let server = Server(), gate = Gate(approve)
        let backend = try MCPAdapterBackend(policy: policy, servers: [server]) { consent, timeout, _ in gate.confirm(consent, timeout) }
        let action = CBORValue.record([("id", .text(String(repeating: "a", count: 32))), ("coglet", .text(String(repeating: "b", count: 64))),
            ("capability", .text("mcp.write_call")), ("deadline", .unsigned(5_000_000)),
            ("args", .record([("server", .text("test")), ("tool", .text("send")), ("args_json", .text("{}")), ("summary", .text("Send"))]))])
        try backend.preflight(action: action, now: 0); _ = try backend.begin(action: action, epoch: 1, now: 0)
        XCTAssertEqual(gate.entered.wait(timeout: .now() + 1), .success)
        XCTAssertEqual(server.count, 0)
        gate.release.signal()
        let until = Date(timeIntervalSinceNow: 0.2)
        while Date() < until { Thread.sleep(forTimeInterval: 0.005) }
        XCTAssertEqual(server.count, approve ? 1 : 0)
        backend.stop(owner: nil)
    }
}
