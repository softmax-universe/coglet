#if os(macOS)
import Foundation
import XCTest
@testable import MCPHostCore

/// These pins use the production Darwin Foundation canonical bytes, not a
/// Python JSON digest or the portable Foundation implementation's spelling.
final class MCPAcceptanceDeploymentTests: MCPHostTestCase {
    func testReviewedAcceptanceResourceAdmittedByNativeAuthority() throws {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        let data = try Data(contentsOf: root.appendingPathComponent("deployments/adr0049-acceptance/mcp-deployment.v1.json"))
        XCTAssertLessThanOrEqual(data.count, 65_536)
        let deployment = try JSONDecoder().decode(MCPDeploymentAuthority.self, from: data)
        XCTAssertEqual(deployment.leaseEndpoint.absoluteString, "https://hermes-hub.tail0f4a29.ts.net:8445/v1/mcp/lease")
        XCTAssertEqual(deployment.keychainAccount, "adr0049-acceptance-mini-v1")
        XCTAssertTrue(deployment.localSecretServers.isEmpty)
        XCTAssertEqual(deployment.managedServers.count, 1)
        let server = try XCTUnwrap(deployment.managedServers.first)
        XCTAssertEqual(server.selection.id, "googlecalendar")
        XCTAssertEqual(server.selection.allowedHosts, ["hermes-hub.tail0f4a29.ts.net"])
        let approved = try deployment.authorize(leaseEndpoint: deployment.leaseEndpoint,
            keychainService: MCPDeploymentAuthority.nodeKeychainService, keychainAccount: deployment.keychainAccount,
            managed: [server.selection], local: [], secretLocalIDs: [], pins: server.pins)
        XCTAssertEqual(Set(approved.pins.map(\.tool)), Set(["GOOGLECALENDAR_FIND_EVENT", "GOOGLECALENDAR_CREATE_EVENT"]))
        XCTAssertEqual(approved.pins.filter { $0.effect == .write }.map(\.tool), ["GOOGLECALENDAR_CREATE_EVENT"])
        for pin in approved.pins {
            XCTAssertEqual(try MCPPolicy.schemaDigest(pin.schemaJSON), pin.schemaSHA256)
        }
        var changed = server.pins
        changed[0] = MCPToolPin(server: "googlecalendar", tool: "GOOGLECALENDAR_CREATE_EVENT",
            schemaJSON: #"{"type":"object"}"#, schemaSHA256: String(repeating: "0", count: 64), effect: .read)
        XCTAssertThrowsError(try deployment.authorize(leaseEndpoint: deployment.leaseEndpoint,
            keychainService: MCPDeploymentAuthority.nodeKeychainService, keychainAccount: deployment.keychainAccount,
            managed: [server.selection], local: [], secretLocalIDs: [], pins: changed))
    }
}
#endif
