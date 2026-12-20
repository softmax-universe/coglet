import Foundation
import XCTest
@testable import MCPHostCore

final class MCPDeploymentAuthorityTests: MCPHostTestCase {
    let endpoint = URL(string: "https://hub.example.test/v1/mcp/lease")!
    let selection = MCPManagedServerSelection(id: "gmail", allowedHosts: ["hub.example.test"])
    func pin(_ server: String = "gmail", effect: MCPEffect = .read) throws -> MCPToolPin {
        let schema = #"{"type":"object","properties":{},"additionalProperties":false}"#
        return .init(server: server, tool: "list", schemaJSON: schema,
            schemaSHA256: try MCPPolicy.schemaDigest(schema), effect: effect)
    }
    func authority() throws -> MCPDeploymentAuthority {
        .init(leaseEndpoint: endpoint, keychainAccount: "node-one",
              managedServers: [.init(selection: selection, pins: [try pin()])])
    }
    func authorize(_ authority: MCPDeploymentAuthority, endpoint: URL? = nil,
                   service: String = MCPDeploymentAuthority.nodeKeychainService, account: String = "node-one",
                   managed: [MCPManagedServerSelection]? = nil, pins: [MCPToolPin]? = nil) throws {
        try authority.authorize(leaseEndpoint: endpoint ?? self.endpoint, keychainService: service,
            keychainAccount: account, managed: managed ?? [selection], local: [], secretLocalIDs: [], pins: pins ?? [try pin()])
    }
    func testExactReviewedSelectionAndDecodedDeploymentAccepted() throws {
        let bytes = try JSONEncoder().encode(authority())
        let decoded = try JSONDecoder().decode(MCPDeploymentAuthority.self, from: bytes)
        XCTAssertNoThrow(try authorize(decoded))
    }
    func testLaunchCannotChooseCredentialDestinationOrKeychainItem() throws {
        for url in ["https://attacker.example/v1/mcp/lease", "http://hub.example.test/v1/mcp/lease",
                    "https://hub.example.test/different", "https://hub.example.test/v1/mcp/lease?redirect=other"] {
            XCTAssertThrowsError(try authorize(authority(), endpoint: URL(string: url)!))
        }
        XCTAssertThrowsError(try authorize(authority(), service: "unrelated-keychain-item"))
        XCTAssertThrowsError(try authorize(authority(), account: "different-node"))
    }
    func testManagedSelectionCannotChangeHostToolEffectOrSchema() throws {
        XCTAssertThrowsError(try authorize(authority(), managed: [.init(id: "gmail", allowedHosts: ["attacker.example"])]))
        XCTAssertThrowsError(try authorize(authority(), managed: [.init(id: "other", allowedHosts: ["hub.example.test"])]))
        XCTAssertThrowsError(try authorize(authority(), managed: [selection, selection]))
        XCTAssertThrowsError(try authorize(authority(), pins: [pin(effect: .write)]))
        XCTAssertThrowsError(try authorize(authority(), pins: []))
        let schema = #"{"type":"object","properties":{"extra":{"type":"string"}},"additionalProperties":false}"#
        let changed = MCPToolPin(server: "gmail", tool: "list", schemaJSON: schema,
            schemaSHA256: try MCPPolicy.schemaDigest(schema), effect: .read)
        XCTAssertThrowsError(try authorize(authority(), pins: [changed]))
    }
    func testMalformedSignedPolicyCannotBeUsedEvenForAValidSubset() throws {
        for host in ["*", "*.example.test", "https://hub.example.test", "hub.example.test/path", "UPPER.example", "hub.example.test:443"] {
            let invalid = MCPDeploymentAuthority(leaseEndpoint: endpoint, keychainAccount: "node-one",
                managedServers: [.init(selection: .init(id: "other", allowedHosts: [host]), pins: [try pin("other")]),
                                 .init(selection: selection, pins: [try pin()])])
            XCTAssertThrowsError(try authorize(invalid), host)
        }
        let invalid = MCPDeploymentAuthority(version: 2, leaseEndpoint: endpoint, keychainAccount: "node-one", managedServers: [])
        XCTAssertThrowsError(try authorize(invalid))
        let duplicate = MCPDeploymentAuthority(leaseEndpoint: endpoint, keychainAccount: "node-one",
            managedServers: [.init(selection: selection, pins: [try pin()]), .init(selection: selection, pins: [try pin()])])
        XCTAssertThrowsError(try authorize(duplicate))
    }
    func testUnsignedDelimiterAndUnicodeNamesCannotEnterCredentialedNamespace() throws {
        let schema = try pin().schemaJSON
        for (server, tool) in [("gmail\u{0}list", "other"), ("gmail", "list\u{0}other"), ("gmail", "caf\u{e9}"), ("gmail", "cafe\u{301}")] {
            let invalid = MCPToolPin(server: server, tool: tool, schemaJSON: schema,
                schemaSHA256: try MCPPolicy.schemaDigest(schema), effect: .read)
            XCTAssertThrowsError(try MCPPolicy(pins: [invalid], scrubber: SecretScrubber()))
            XCTAssertThrowsError(try authorize(authority(), pins: [pin(), invalid]))
        }
        let policy = try MCPPolicy(pins: [pin()], scrubber: SecretScrubber())
        XCTAssertThrowsError(try policy.refresh(server: "gmail", tools: [.init(name: "list\u{0}other", schemaJSON: schema)]))
    }

    func testAuthorizationFailureCannotReachInstrumentedCredentialLoader() throws {
        var attempts = 0
        XCTAssertThrowsError(try MCPDeploymentAuthority.loadCredential(authorize: {
            try authorize(authority(), account: "unapproved-node")
        }, load: { attempts += 1; return "fixture-only" }))
        XCTAssertEqual(attempts, 0)
        #if os(macOS)
        // Exercise actual native path trust refusal through the SAME startup
        // sequencing function the executable uses, without real Keychain IO.
        XCTAssertThrowsError(try MCPDeploymentAuthority.loadCredential(authorize: {
            try MCPBundleTreeTrust.validate(FileManager.default.temporaryDirectory)
        }, load: { attempts += 1; return "fixture-only" }))
        XCTAssertEqual(attempts, 0)
        #endif
        let loaded = try MCPDeploymentAuthority.loadCredential(authorize: { try authorize(authority()) },
            load: { attempts += 1; return "fixture-only" })
        XCTAssertEqual(loaded, "fixture-only"); XCTAssertEqual(attempts, 1)
    }

    func testLocalCommandUnicodeMustMatchSignedBytesNotCanonicalEquivalence() throws {
        let command = LocalServerConfiguration(id: "local", executable: "/usr/bin/true", arguments: ["caf\u{e9}"],
            executableSHA256: String(repeating: "a", count: 64), environment: ["LABEL": "caf\u{e9}"])
        let signed = MCPDeploymentAuthority(leaseEndpoint: endpoint, keychainAccount: "node-one", managedServers: [],
            localSecretServers: [.init(configuration: command, pins: [try pin("local")])])
        func check(_ changed: LocalServerConfiguration) throws -> MCPDeploymentAuthority.Authorized {
            try signed.authorize(leaseEndpoint: endpoint, keychainService: MCPDeploymentAuthority.nodeKeychainService,
                keychainAccount: "node-one", managed: [], local: [changed], secretLocalIDs: ["local"], pins: [pin("local")])
        }
        let approved = try check(command)
        XCTAssertEqual(approved.localServers, [command])
        XCTAssertEqual(approved.pins, [try pin("local")])
        var changed = command; changed.arguments = ["cafe\u{301}"]
        XCTAssertEqual(changed, command, "positive control: synthesized Swift equality ignores spelling")
        XCTAssertThrowsError(try check(changed))
        changed = command; changed.environment = ["LABEL": "cafe\u{301}"]
        XCTAssertEqual(changed, command)
        XCTAssertThrowsError(try check(changed))
    }

    func testUnicodeToolAliasIsRejectedAtCallAdmission() throws {
        let schema = try pin().schemaJSON
        let signed = MCPToolPin(server: "gmail", tool: "K", schemaJSON: schema,
            schemaSHA256: try MCPPolicy.schemaDigest(schema), effect: .read)
        let policy = try MCPPolicy(pins: [signed], scrubber: SecretScrubber())
        _ = try policy.refresh(server: "gmail", tools: [.init(name: "K", schemaJSON: schema)])
        func call(_ name: String, account: String? = nil) throws -> (MCPToolPin, String?) {
            try policy.authorize(operation: "mcp.call", server: "gmail", tool: name, account: account,
                accounts: [.init(id: "caf\u{e9}", label: "fixture")], argsJSON: "{}", summary: nil, permittedOperations: ["mcp.call"])
        }
        XCTAssertEqual("K", "\u{212a}", "positive control: Swift Unicode equality aliases these names")
        XCTAssertEqual(try call("K").0.tool, "K")
        XCTAssertThrowsError(try call("\u{212a}"))
        XCTAssertThrowsError(try call("K", account: "cafe\u{301}"))
        XCTAssertEqual(Array(try call("K", account: "caf\u{e9}").1!.utf8), Array("caf\u{e9}".utf8))
    }

    func testKeychainAccountBytesAndExactAuthorizedQueryValues() throws {
        let signed = MCPDeploymentAuthority(leaseEndpoint: endpoint, keychainAccount: "caf\u{e9}",
            managedServers: [.init(selection: selection, pins: [try pin()])])
        var attempts = 0
        var approved: MCPDeploymentAuthority.Authorized?
        func load(_ account: String) throws -> String {
            try MCPDeploymentAuthority.loadCredential(authorize: {
                approved = try signed.authorize(leaseEndpoint: endpoint, keychainService: MCPDeploymentAuthority.nodeKeychainService,
                    keychainAccount: account, managed: [selection], local: [], secretLocalIDs: [], pins: [pin()])
            }, load: {
                attempts += 1
                XCTAssertEqual(approved!.keychainService, MCPDeploymentAuthority.nodeKeychainService)
                XCTAssertEqual(Array(approved!.keychainAccount.utf8), Array("caf\u{e9}".utf8))
                XCTAssertEqual(approved!.leaseEndpoint, endpoint)
                return "fixture-only"
            })
        }
        XCTAssertThrowsError(try load("cafe\u{301}")); XCTAssertEqual(attempts, 0)
        XCTAssertEqual(try load("caf\u{e9}"), "fixture-only"); XCTAssertEqual(attempts, 1)
    }

    func testManagedUnicodeAliasCannotReachCredentialLoader() throws {
        let original = MCPManagedServerSelection(id: "K", allowedHosts: ["hub.example.test"])
        let signedPin = try pin("K")
        let signed = MCPDeploymentAuthority(leaseEndpoint: endpoint, keychainAccount: "node-one",
            managedServers: [.init(selection: original, pins: [signedPin])])
        var attempts = 0
        var approved: MCPDeploymentAuthority.Authorized?
        func load(_ selection: MCPManagedServerSelection) throws -> String {
            try MCPDeploymentAuthority.loadCredential(authorize: {
                approved = try signed.authorize(leaseEndpoint: endpoint, keychainService: MCPDeploymentAuthority.nodeKeychainService,
                    keychainAccount: "node-one", managed: [selection], local: [], secretLocalIDs: [], pins: [signedPin])
            }, load: { attempts += 1; return "fixture-only" })
        }
        XCTAssertThrowsError(try load(.init(id: "\u{212a}", allowedHosts: original.allowedHosts)))
        XCTAssertEqual(attempts, 0)
        XCTAssertEqual(try load(original), "fixture-only"); XCTAssertEqual(attempts, 1)
        XCTAssertEqual(approved!.managedServers, [original])
        XCTAssertEqual(Array(approved!.managedServers[0].id.utf8), Array("K".utf8))
    }

    func testSecretLocalServerBindsEntireCommandAndToolPolicy() throws {
        let command = LocalServerConfiguration(id: "local", executable: "/usr/bin/true", arguments: ["reviewed"],
            executableSHA256: String(repeating: "a", count: 64))
        let localPin = try pin("local")
        let signed = MCPDeploymentAuthority(leaseEndpoint: endpoint, keychainAccount: "node-one", managedServers: [],
            localSecretServers: [.init(configuration: command, pins: [localPin])])
        func check(_ c: LocalServerConfiguration, ids: [String] = ["local"], pins: [MCPToolPin]? = nil) throws {
            try signed.authorize(leaseEndpoint: endpoint, keychainService: MCPDeploymentAuthority.nodeKeychainService,
                keychainAccount: "node-one", managed: [], local: [c], secretLocalIDs: ids, pins: pins ?? [localPin])
        }
        XCTAssertNoThrow(try check(command))
        var changed = command; changed.arguments = ["-c", "unreviewed code"]
        XCTAssertThrowsError(try check(changed))
        changed = command; changed.environment = ["SINK": "elsewhere"]
        XCTAssertThrowsError(try check(changed))
        changed = command; changed.artifacts = [.init(path: "/usr/bin/false", sha256: String(repeating: "b", count: 64))]
        XCTAssertThrowsError(try check(changed))
        changed = command; changed.executable = "/usr/bin/false"
        XCTAssertThrowsError(try check(changed))
        changed = command; changed.executableSHA256 = String(repeating: "c", count: 64)
        XCTAssertThrowsError(try check(changed))
        XCTAssertThrowsError(try check(command, ids: ["missing"]))
        XCTAssertThrowsError(try check(command, ids: ["local", "local"]))
        XCTAssertThrowsError(try check(command, pins: [pin("local", effect: .write)]))
    }
}
