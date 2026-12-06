import Foundation
import XCTest
@testable import MCPHostCore

final class MCPAppInventoryPolicyTests: MCPHostTestCase {
    let endpoint = URL(string: "https://hub.example.test/v1/mcp/lease")!
    let selected = MCPManagedServerSelection(id: "test-calendar", allowedHosts: ["hub.example.test"])
    func pin(_ server: String = "test-calendar") throws -> MCPToolPin {
        let schema = #"{"type":"object","properties":{},"additionalProperties":false}"#
        return .init(server: server, tool: "draft", schemaJSON: schema,
                     schemaSHA256: try MCPPolicy.schemaDigest(schema), effect: .write)
    }
    func check(endpoint: URL? = nil, account: String = "node-test", pins: [MCPToolPin]? = nil,
               secretIDs: [String] = [], authorize: (() throws -> Void)? = nil) throws {
        let pins = try pins ?? [pin()]
        let requested = endpoint ?? self.endpoint
        try MCPAppInventoryPolicy.validate(pins: pins, local: [], secretLocalIDs: secretIDs,
            managed: [selected], leaseEndpoint: requested,
            keychainService: MCPDeploymentAuthority.nodeKeychainService, keychainAccount: account,
            authorizeManaged: authorize ?? {
                let deployment = MCPDeploymentAuthority(leaseEndpoint: self.endpoint, keychainAccount: "node-test",
                    managedServers: [.init(selection: self.selected, pins: [try self.pin()])])
                _ = try deployment.authorize(leaseEndpoint: requested,
                    keychainService: MCPDeploymentAuthority.nodeKeychainService, keychainAccount: account,
                    managed: [self.selected], local: [], secretLocalIDs: [], pins: pins)
            })
    }
    func testReviewedManagedInventoryPassesActualAppGatePolicy() throws {
        XCTAssertNoThrow(try check())
    }
    func testEmptyAppInventoryDoesNotAttemptDeploymentAccess() throws {
        try MCPAppInventoryPolicy.validate(pins: [], local: [], secretLocalIDs: [], managed: [],
            leaseEndpoint: nil, keychainService: nil, keychainAccount: nil,
            authorizeManaged: { XCTFail("empty inventory must remain usable without deployment") })
    }
    func testManagedAppGatePropagatesMissingSealAndSelectionRefusals() throws {
        XCTAssertThrowsError(try check(authorize: { throw MCPFailure("permission_denied") }))
        XCTAssertThrowsError(try check(endpoint: URL(string: "https://attacker.example/lease")!))
        XCTAssertThrowsError(try check(account: "other-node"))
        XCTAssertThrowsError(try check(pins: []))
    }
    func testAppGateRejectsLocalSecretsAndUnselectedPinsBeforeAuthorization() throws {
        XCTAssertThrowsError(try check(secretIDs: ["local"], authorize: { XCTFail("local secret must refuse") }))
        XCTAssertThrowsError(try check(pins: [pin("foreign")], authorize: { XCTFail("unselected pin must refuse") }))
    }
    func testEmptyInventoryCannotSmuggleCredentialSelectors() throws {
        XCTAssertThrowsError(try MCPAppInventoryPolicy.validate(pins: [], local: [], secretLocalIDs: [], managed: [],
            leaseEndpoint: endpoint, keychainService: nil, keychainAccount: nil, authorizeManaged: {}))
    }
}
