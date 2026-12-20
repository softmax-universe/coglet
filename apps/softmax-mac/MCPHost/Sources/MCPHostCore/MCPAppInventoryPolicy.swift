import Foundation

/// Inventory admission for the authenticated, finite-deadline app-control path.
/// The caller still owns peer authentication, approval cutoff and liveness.
public enum MCPAppInventoryPolicy {
    public static func validate(pins: [MCPToolPin], local: [LocalServerConfiguration],
                                secretLocalIDs: [String], managed: [MCPManagedServerSelection],
                                leaseEndpoint: URL?, keychainService: String?, keychainAccount: String?,
                                authorizeManaged: () throws -> Void) throws {
        // App control does not acquire arbitrary local executables or secrets.
        guard local.isEmpty, secretLocalIDs.isEmpty else { throw MCPFailure("permission_denied") }
        if managed.isEmpty {
            guard pins.isEmpty, leaseEndpoint == nil, keychainService == nil, keychainAccount == nil else {
                throw MCPFailure("permission_denied")
            }
        } else {
            let ids = Set(managed.map(\.id))
            guard pins.allSatisfy({ ids.contains($0.server) }) else { throw MCPFailure("permission_denied") }
            // The executable supplies signature/tree validation and full signed
            // deployment authorization. This must complete before credential IO.
            try authorizeManaged()
        }
    }
}
