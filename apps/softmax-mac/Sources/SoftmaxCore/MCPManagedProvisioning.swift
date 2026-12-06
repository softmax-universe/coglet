import Foundation
import MCPHostCore

/// A native review selects only entries in the administrator-installed signed
/// deployment. This carries no provider key, lease, or caller-selected URL.
public struct MCPManagedReview: Sendable {
    public let authorized: MCPDeploymentAuthority.Authorized
    public let operations: MCPAppOperationSelection

    public init(deployment: MCPDeploymentAuthority, serverIDs: [String], allowWrites: Bool) throws {
        guard !serverIDs.isEmpty, Set(serverIDs).count == serverIDs.count,
              serverIDs.allSatisfy({ id in deployment.managedServers.contains { $0.selection.id == id } }) else {
            throw MCPProvisioningError.unsafeConfiguration
        }
        let selected = deployment.managedServers.filter { serverIDs.contains($0.selection.id) }
        authorized = try deployment.authorize(leaseEndpoint: deployment.leaseEndpoint,
            keychainService: MCPDeploymentAuthority.nodeKeychainService, keychainAccount: deployment.keychainAccount,
            managed: selected.map(\.selection), local: [], secretLocalIDs: [], pins: selected.flatMap(\.pins))
        operations = try MCPAppOperationSelection(allowWrites: allowWrites)
    }

    public var summary: String {
        let servers = authorized.managedServers.map { "\($0.id): \($0.allowedHosts.joined(separator: ", "))" }
        let tools = authorized.pins.map { "\($0.server)/\($0.tool) — \($0.effect.rawValue), schema \($0.schemaSHA256)" }
        return (["Hub lease endpoint: \(authorized.leaseEndpoint.absoluteString)",
                 "Node Keychain account: \(authorized.keychainAccount)",
                 "Servers and gateway hosts:"] + servers + ["Pinned tools:"] + tools +
                ["Writes require separate confirmation for every invocation."]).joined(separator: "\n")
    }
}

#if os(macOS)
import Darwin

extension MCPSignedBundle {
    /// Re-run full signature/tree verification before loading sealed deployment
    /// bytes. The helper independently verifies the same resource before Keychain
    /// access. No user-writable deployment import or credential entry is exposed.
    public static func managedDeployment() throws -> Data? {
        let verified = try verify()
        let url = verified.helper.deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Resources/mcp-deployment.v1.json")
        var info = stat()
        if lstat(url.path, &info) != 0 {
            guard errno == ENOENT else { throw MCPProvisioningError.unsafeFilesystem }
            return nil
        }
        guard info.st_mode & S_IFMT == S_IFREG, info.st_size > 0, info.st_size <= 65_536 else {
            throw MCPProvisioningError.unsafeConfiguration
        }
        let bytes = try Data(contentsOf: url)
        guard bytes.count <= 65_536 else { throw MCPProvisioningError.unsafeConfiguration }
        let deployment = try JSONDecoder().decode(MCPDeploymentAuthority.self, from: bytes)
        // Validate the whole signed inventory even before choosing a subset.
        _ = try deployment.authorize(leaseEndpoint: deployment.leaseEndpoint,
            keychainService: MCPDeploymentAuthority.nodeKeychainService, keychainAccount: deployment.keychainAccount,
            managed: [], local: [], secretLocalIDs: [], pins: [])
        return bytes
    }
}
#endif
