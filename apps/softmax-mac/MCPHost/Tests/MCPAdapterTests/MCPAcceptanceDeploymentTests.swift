#if os(macOS)
import Foundation
import XCTest
@testable import MCPHostCore

/// These pins use the production Darwin Foundation canonical bytes, not a
/// Python JSON digest or the portable Foundation implementation's spelling.
final class MCPAcceptanceDeploymentTests: MCPHostTestCase {
    func testNoNotificationWritePlanMustUseLiveSchemaStringNotBoolean() throws {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        let data = try Data(contentsOf: root.appendingPathComponent("deployments/adr0049-acceptance/mcp-deployment.v1.json"))
        let deployment = try JSONDecoder().decode(MCPDeploymentAuthority.self, from: data)
        let pins = try XCTUnwrap(deployment.managedServers.first).pins
        let policy = try MCPPolicy(pins: pins, scrubber: SecretScrubber())
        _ = try policy.refresh(server: "googlecalendar", tools: pins.map { MCPDiscoveredTool(name: $0.tool, schemaJSON: $0.schemaJSON) })
        var args: [String: Any] = ["calendar_id": "acceptance-calendar-test", "attendees": [],
            "send_updates": "none", "create_meeting_room": false, "exclude_organizer": true,
            "summary": "Attended acceptance test", "start_datetime": "2026-12-10T12:00:00Z",
            "event_duration_minutes": 5]
        func authorize() throws {
            let json = String(decoding: try JSONSerialization.data(withJSONObject: args), as: UTF8.self)
            _ = try policy.authorize(operation: "mcp.write_call", server: "googlecalendar",
                tool: "GOOGLECALENDAR_CREATE_EVENT", account: "acceptance",
                accounts: [MCPAccount(id: "acceptance", label: "Coglet Acceptance")], argsJSON: json,
                summary: "Create one test-calendar event without notifications", permittedOperations: ["mcp.write_call"])
        }
        XCTAssertNoThrow(try authorize())
        args["send_updates"] = false
        XCTAssertThrowsError(try authorize())
    }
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
