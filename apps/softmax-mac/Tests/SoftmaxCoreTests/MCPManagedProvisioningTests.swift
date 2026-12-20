import XCTest
import Foundation
@testable import SoftmaxCore
import MCPHostCore

final class MCPManagedProvisioningTests: XCTestCase {
    // Mirrors the executable's private decoding contract, including typed
    // managedServers (not strings). The production helper still reauthorizes.
    struct HostPayload: Decodable {
        struct Grant: Decodable { let operations: [String]; let expires: UInt64 }
        let identity: String, owner: String, ledgerDirectory: String
        let newIdentity: Bool
        let approvalDeadlineNS: UInt64
        let grants: Grant
        let pins: [MCPToolPin]
        let localServers: [LocalServerConfiguration]
        let localSecretServers: [String]
        let managedServers: [MCPManagedServerSelection]
        let leaseEndpoint: URL
        let keychainService: String, keychainAccount: String
    }
    static func deployment(endpoint: String = "https://hub.test/mcp/lease") throws -> MCPDeploymentAuthority {
        let schema = #"{"type":"object"}"#
        let pin = MCPToolPin(server: "gmail", tool: "read", schemaJSON: schema,
            schemaSHA256: try MCPPolicy.schemaDigest(schema), effect: .read)
        return MCPDeploymentAuthority(leaseEndpoint: URL(string: endpoint)!, keychainAccount: "installed-node",
            managedServers: [.init(selection: .init(id: "gmail", allowedHosts: ["gateway.test"]), pins: [pin])])
    }
    func testReviewSelectsOnlySignedEntriesAndFiniteOperations() throws {
        let deployment = try Self.deployment()
        for ids in [[], ["gmail", "gmail"], ["foreign"]] {
            XCTAssertThrowsError(try MCPManagedReview(deployment: deployment, serverIDs: ids, allowWrites: true))
        }
        let read = try MCPManagedReview(deployment: deployment, serverIDs: ["gmail"], allowWrites: false)
        XCTAssertFalse(read.operations.operations.contains("mcp.write_call"))
        XCTAssertEqual(read.operations.expires, 300_000_000)
        XCTAssertEqual(read.authorized.pins, deployment.managedServers[0].pins)
        XCTAssertTrue(read.summary.contains("gateway.test"))
        XCTAssertTrue(read.summary.contains(read.authorized.pins[0].schemaSHA256))
        XCTAssertTrue(try MCPManagedReview(deployment: deployment, serverIDs: ["gmail"], allowWrites: true)
            .operations.operations.contains("mcp.write_call"))
    }
    func testUnsafeLeaseEndpointAndMalformedSignedInventoryFailClosed() throws {
        for endpoint in ["http://hub.test/lease", "https://secret@hub.test/lease", "https://hub.test/lease?api_key=secret"] {
            XCTAssertThrowsError(try MCPManagedReview(deployment: Self.deployment(endpoint: endpoint), serverIDs: ["gmail"], allowWrites: false))
        }
        let valid = try Self.deployment()
        let malformed = MCPDeploymentAuthority(leaseEndpoint: valid.leaseEndpoint, keychainAccount: valid.keychainAccount,
            managedServers: valid.managedServers + [.init(selection: .init(id: "bad", allowedHosts: ["*.test"]), pins: [])])
        XCTAssertThrowsError(try MCPManagedReview(deployment: malformed, serverIDs: ["gmail"], allowWrites: false))
    }

    final class Gateway: MCPHTTPTransport, @unchecked Sendable {
        let lock = NSLock()
        private var recorded: [String] = []
        var methods: [String] { lock.lock(); defer { lock.unlock() }; return recorded }
        func post(url: URL, headers: [String: String], body: Data, timeout: TimeInterval, maxBytes: Int,
                  token: MCPCancellationToken) throws -> Data {
            try token.check()
            let request = try JSONSerialization.jsonObject(with: body) as! [String: Any]
            if url.host == "hub.test" {
                guard headers["Authorization"] == "Bearer node-fixture", request["server"] as? String == "gmail",
                      request["adapter"] as? String == "SoftmaxMCPHost" else { throw MCPFailure("permission_denied") }
                lock.lock(); recorded.append("lease"); lock.unlock()
                let expiry = UInt64(Date().timeIntervalSince1970) + 60
                var lease: [String: Any] = ["endpoint": "https://gateway.test/mcp/bounded",
                    "headers": ["Authorization": "Bearer bounded-fixture"], "expiresUnixSeconds": expiry,
                    "accounts": [["id": "work", "label": "Work"]], "secrets": ["bounded-fixture"]]
                if let account = request["account"] as? String { lease["selectedAccount"] = account }
                return try JSONSerialization.data(withJSONObject: lease)
            }
            guard url.host == "gateway.test", headers["Authorization"] == "Bearer bounded-fixture" else {
                throw MCPFailure("permission_denied")
            }
            let method = request["method"] as! String
            lock.lock(); recorded.append(method); lock.unlock()
            if method == "notifications/initialized" { return Data() }
            let result: [String: Any]
            if method == "initialize" {
                result = ["protocolVersion": "2025-06-18", "capabilities": [:], "serverInfo": ["name": "fixture", "version": "1"]]
            } else if method == "tools/call" {
                result = ["content": [["type": "text", "text": "fixture result"]]]
            } else {
                result = ["tools": [["name": "read", "inputSchema": ["type": "object"]]]]
            }
            return try JSONSerialization.data(withJSONObject: ["jsonrpc": "2.0", "id": request["id"]!, "result": result])
        }
        func cancel() {}
    }
    func testReviewedDeploymentDrivesConcreteHubLeaseAndManagedAdapterDiscovery() throws {
        let review = try MCPManagedReview(deployment: Self.deployment(), serverIDs: ["gmail"], allowWrites: false)
        let gateway = Gateway(), scrubber = SecretScrubber()
        let provider = HubComposioLeaseProvider(endpoint: review.authorized.leaseEndpoint, transport: gateway,
            scrubber: scrubber, authentication: { "node-fixture" })
        let server = try XCTUnwrap(review.authorized.managedServers.first)
        let backend = ComposioMCPBackend(id: server.id, allowedHosts: Set(server.allowedHosts), provider: provider,
            transport: gateway, scrubber: scrubber)
        XCTAssertEqual(backend.accounts().0, .unconfigured)
        let authority = MCPCancellationToken()
        let tools = try backend.discover(timeout: 2, token: authority)
        XCTAssertEqual(tools.count, 1)
        XCTAssertEqual(backend.accounts().0, .connected)
        XCTAssertEqual(gateway.methods, ["lease", "initialize", "notifications/initialized", "tools/list"])
        let pin = try XCTUnwrap(review.authorized.pins.first)
        _ = try backend.call(tool: pin.tool, schemaSHA256: pin.schemaSHA256, account: "work", argsJSON: "{}",
            timeout: 2, token: authority)
        XCTAssertEqual(gateway.methods, ["lease", "initialize", "notifications/initialized", "tools/list",
            "lease", "initialize", "notifications/initialized", "tools/list", "tools/call"])
        authority.revoke()
        XCTAssertThrowsError(try backend.discover(timeout: 2, token: authority))
        XCTAssertEqual(gateway.methods.count, 9, "revocation must prevent further lease or HTTP admission")
        backend.stop()
    }
}
