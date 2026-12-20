import XCTest
import Foundation
import CogletTypes
@testable import MCPHostCore

final class MCPPolicyAuthorityTests: MCPHostTestCase {
    let schema = #"{"type":"object"}"#
    func setupPolicy() throws -> (MCPPolicy, MCPToolPin) {
        let pin = MCPToolPin(server: "test", tool: "echo", schemaJSON: schema,
                             schemaSHA256: try MCPPolicy.schemaDigest(schema), effect: .read)
        let policy = try MCPPolicy(pins: [pin], scrubber: SecretScrubber())
        _ = try policy.refresh(server: "test", tools: [.init(name: "echo", schemaJSON: schema)])
        return (policy, pin)
    }
    func testConcreteComposioLeaseInvalidationPreventsHTTPAdmission() throws {
        let pin = MCPToolPin(server: "gmail", tool: "read", schemaJSON: schema,
                             schemaSHA256: try MCPPolicy.schemaDigest(schema), effect: .read)
        let policy = try MCPPolicy(pins: [pin], scrubber: SecretScrubber())
        _ = try policy.refresh(server: "gmail", tools: [.init(name: "read", schemaJSON: schema)])
        let provider = ComposioSessionTests.Provider(), http = ComposioSessionTests.HTTP()
        let backend = ComposioMCPBackend(id: "gmail", allowedHosts: ["mcp.composio.test"],
                                        provider: provider, transport: http, scrubber: policy.scrubber)
        let scope = try MCPLinkedCancellation([MCPCancellationToken(), policy.authority(for: pin)])
        defer { scope.close() }
        provider.onLease = { _ = try? policy.refresh(server: "gmail", tools: []) }
        XCTAssertThrowsError(try backend.call(tool: "read", schemaSHA256: pin.schemaSHA256, account: "work", argsJSON: "{}", timeout: 1, token: scope.token)) {
            XCTAssertEqual(($0 as? MCPFailure)?.code, "cancelled")
        }
        XCTAssertTrue(http.calls.isEmpty, "invalidation during lease must prevent initialize and tool HTTP effects")
    }
    func testConcreteLocalLeaseInvalidationPreventsStdioSpawn() throws {
        struct Provider: LocalSecretLeaseProvider {
            let policy: MCPPolicy
            func lease(server: String, timeout: TimeInterval, token: MCPCancellationToken) throws -> LocalSecretLease {
                _ = try policy.refresh(server: server, tools: [])
                return .init(environment: [:], expiresUnixSeconds: UInt64(Date().timeIntervalSince1970) + 60)
            }
        }
        let (policy, pin) = try setupPolicy()
        let supervisor = LocalStdioSupervisor(unconfinedForTesting: true); defer { supervisor.stopAll() }
        let config = LocalServerConfiguration(id: "test", executable: "/bin/sh", arguments: [],
                                             executableSHA256: try LocalStdioHash.sha256Hex(ofFileAt: "/bin/sh"))
        let backend = LocalMCPBackend(configuration: config, supervisor: supervisor, secrets: Provider(policy: policy))
        let scope = try MCPLinkedCancellation([MCPCancellationToken(), policy.authority(for: pin)])
        defer { scope.close() }
        XCTAssertThrowsError(try backend.call(tool: "echo", schemaSHA256: pin.schemaSHA256, account: nil, argsJSON: "{}", timeout: 1, token: scope.token)) {
            XCTAssertTrue(isCancellation($0))
        }
        XCTAssertTrue(supervisor.runningServerIDs.isEmpty)
    }
    func testChangedSchemaRevokesPendingAuthorityAndRestorationDoesNotReviveIt() throws {
        let (policy, pin) = try setupPolicy()
        let old = try policy.authority(for: pin)
        _ = try policy.refresh(server: "test", tools: [.init(name: "echo", schemaJSON: #"{"type":"object","required":["x"]}"#)])
        XCTAssertTrue(old.isRevoked)
        XCTAssertThrowsError(try policy.authority(for: pin))
        _ = try policy.refresh(server: "test", tools: [.init(name: "echo", schemaJSON: schema)])
        let fresh = try policy.authority(for: pin)
        XCTAssertFalse(fresh === old); XCTAssertFalse(fresh.isRevoked)
        XCTAssertThrowsError(try old.admit { ((), {}) })
    }
    func testUnrelatedCatalogChangeDoesNotCancelUnchangedTool() throws {
        let (policy, pin) = try setupPolicy()
        let old = try policy.authority(for: pin)
        _ = try policy.refresh(server: "test", tools: [.init(name: "echo", schemaJSON: schema), .init(name: "new", schemaJSON: schema)])
        XCTAssertTrue(try policy.authority(for: pin) === old)
        XCTAssertFalse(old.isRevoked)
        _ = try policy.refresh(server: "test", tools: [])
        XCTAssertTrue(old.isRevoked)
    }
    func testRefreshAfterAdapterChecksStillRefusesBackendConcreteAdmission() throws {
        let (policy, _) = try setupPolicy()
        let server = MCPAdapterStopAdmissionTests.Server()
        let adapter = try MCPAdapterBackend(policy: policy, servers: [server]) { _, _, _ in true }
        let action = CBORValue.record([
            ("id", .text(String(repeating: "a", count: 32))), ("coglet", .text(String(repeating: "b", count: 64))),
            ("capability", .text("mcp.call")), ("deadline", .unsigned(60_000_000)),
            ("args", .record([("server", .text("test")), ("tool", .text("echo")), ("args_json", .text("{}"))]))])
        _ = try adapter.begin(action: action, epoch: 1, now: 0)
        XCTAssertEqual(server.reachedBoundary.wait(timeout: .now() + 5), .success)
        _ = try policy.refresh(server: "test", tools: [])
        server.proceed.signal()
        XCTAssertEqual(server.finished.wait(timeout: .now() + 5), .success)
        XCTAssertEqual(server.effects.value, 0)
        XCTAssertEqual(server.outcome.value, "cancelled")
    }
    func testPolicyChangeCancelsVisibleConsentAndRequiresFreshInvocation() throws {
        let pin = MCPToolPin(server: "test", tool: "echo", schemaJSON: schema,
                            schemaSHA256: try MCPPolicy.schemaDigest(schema), effect: .write)
        let policy = try MCPPolicy(pins: [pin], scrubber: SecretScrubber())
        _ = try policy.refresh(server: "test", tools: [.init(name: "echo", schemaJSON: schema)])
        let server = MCPAdapterStopAdmissionTests.Server()
        let shown = DispatchSemaphore(value: 0), dismissed = DispatchSemaphore(value: 0), finished = DispatchSemaphore(value: 0)
        let adapter = try MCPAdapterBackend(policy: policy, servers: [server]) { _, _, token in
            defer { finished.signal() }
            let hook = try token.register { dismissed.signal() }; defer { hook.release() }
            shown.signal()
            _ = dismissed.wait(timeout: .now() + 5)
            return !token.isRevoked
        }
        let action = CBORValue.record([
            ("id", .text(String(repeating: "a", count: 32))), ("coglet", .text(String(repeating: "b", count: 64))),
            ("capability", .text("mcp.write_call")), ("deadline", .unsigned(60_000_000)),
            ("args", .record([("server", .text("test")), ("tool", .text("echo")), ("args_json", .text("{}")), ("summary", .text("Send"))]))])
        _ = try adapter.begin(action: action, epoch: 1, now: 0)
        XCTAssertEqual(shown.wait(timeout: .now() + 5), .success)
        _ = try policy.refresh(server: "test", tools: [])
        _ = try policy.refresh(server: "test", tools: [.init(name: "echo", schemaJSON: schema)])
        XCTAssertEqual(finished.wait(timeout: .now() + 5), .success)
        XCTAssertEqual(server.effects.value, 0)
    }
}
