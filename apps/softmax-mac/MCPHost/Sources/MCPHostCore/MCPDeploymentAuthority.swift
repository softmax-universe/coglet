import Foundation

public struct MCPManagedServerSelection: Codable, Equatable, Sendable {
    public let id: String
    public let allowedHosts: [String]
    public init(id: String, allowedHosts: [String]) { self.id = id; self.allowedHosts = allowedHosts }
}

/// Nonsecret, administrator-provisioned deployment policy from the signed app's
/// sealed Resources/mcp-deployment.v1.json. A caller-owned 0600 launch file is
/// configuration, NOT authority to choose a Keychain item or credential sink.
/// Loading/signature verification must happen before authorize() and Keychain IO.
public struct MCPDeploymentAuthority: Codable, Sendable {
    public static let nodeKeychainService = "com.softmax.mcp.node"
    public struct Managed: Codable, Sendable {
        public let selection: MCPManagedServerSelection
        public let pins: [MCPToolPin]
        public init(selection: MCPManagedServerSelection, pins: [MCPToolPin]) { self.selection = selection; self.pins = pins }
    }
    public struct Local: Codable, Sendable {
        public let configuration: LocalServerConfiguration
        public let pins: [MCPToolPin]
        public init(configuration: LocalServerConfiguration, pins: [MCPToolPin]) { self.configuration = configuration; self.pins = pins }
    }
    public let version: Int
    public let leaseEndpoint: URL
    public let keychainAccount: String
    public let managedServers: [Managed]
    public let localSecretServers: [Local]

    public init(version: Int = 1, leaseEndpoint: URL, keychainAccount: String,
                managedServers: [Managed], localSecretServers: [Local] = []) {
        self.version = version; self.leaseEndpoint = leaseEndpoint; self.keychainAccount = keychainAccount
        self.managedServers = managedServers; self.localSecretServers = localSecretServers
    }

    public struct Authorized: Sendable {
        public let pins: [MCPToolPin]
        public let localServers: [LocalServerConfiguration]
        public let keychainService: String
        public let keychainAccount: String
        public let leaseEndpoint: URL
        public let managedServers: [MCPManagedServerSelection]
    }

    @discardableResult
    public func authorize(leaseEndpoint requestedEndpoint: URL?, keychainService: String?, keychainAccount: String?,
                          managed: [MCPManagedServerSelection], local: [LocalServerConfiguration],
                          secretLocalIDs: [String], pins: [MCPToolPin]) throws -> Authorized {
        _ = try MCPPolicy(pins: pins, scrubber: SecretScrubber())
        guard version == 1, leaseEndpoint.scheme == "https", let host = leaseEndpoint.host, !host.isEmpty,
              leaseEndpoint.user == nil, leaseEndpoint.password == nil,
              leaseEndpoint.query == nil, leaseEndpoint.fragment == nil,
              !self.keychainAccount.isEmpty, self.keychainAccount.utf8.count <= 256,
              !self.keychainAccount.unicodeScalars.contains(where: { $0.value < 0x20 || $0.value == 0x7f }),
              requestedEndpoint == leaseEndpoint, keychainService == Self.nodeKeychainService,
              keychainAccount.map({ Array($0.utf8) }) == Array(self.keychainAccount.utf8),
              managedServers.count + localSecretServers.count <= 128,
              Set(managed.map(\.id)).count == managed.count,
              Set(local.map(\.id)).count == local.count,
              Set(secretLocalIDs).count == secretLocalIDs.count,
              Set(managed.map(\.id)).isDisjoint(with: Set(local.map(\.id))) else { throw denied() }
        let managedIDs = managedServers.map { $0.selection.id }
        let localIDs = localSecretServers.map { $0.configuration.id }
        guard Set(managedIDs + localIDs).count == managedIDs.count + localIDs.count else { throw denied() }
        // Validate the WHOLE signed policy even when a caller selects a subset.
        for entry in managedServers {
            guard identifier(entry.selection.id), !entry.selection.allowedHosts.isEmpty,
                  entry.selection.allowedHosts.count <= 16,
                  Set(entry.selection.allowedHosts).count == entry.selection.allowedHosts.count,
                  entry.selection.allowedHosts.allSatisfy(Self.validHost) else { throw denied() }
            try validatePins(entry.pins, server: entry.selection.id)
        }
        for entry in localSecretServers {
            guard identifier(entry.configuration.id) else { throw denied() }
            try validatePins(entry.pins, server: entry.configuration.id)
        }
        for requested in managed {
            guard identifier(requested.id), requested.allowedHosts.allSatisfy(Self.validHost),
                  let approved = managedServers.first(where: { $0.selection.id == requested.id }),
                  requested.allowedHosts.count == Set(requested.allowedHosts).count,
                  Set(requested.allowedHosts) == Set(approved.selection.allowedHosts),
                  samePins(pins.filter { $0.server == requested.id }, approved.pins) else { throw denied() }
        }
        for id in secretLocalIDs {
            guard let approved = localSecretServers.first(where: { $0.configuration.id == id }),
                  let configuration = local.first(where: { $0.id == id }),
                  try Self.byteEqual(configuration, approved.configuration),
                  samePins(pins.filter { $0.server == id }, approved.pins) else { throw denied() }
        }
        let credentialIDs = Set(managed.map(\.id) + secretLocalIDs)
        let trustedPins = managed.flatMap { selected in
            managedServers.first { $0.selection.id == selected.id }!.pins
        } + secretLocalIDs.flatMap { id in localSecretServers.first { $0.configuration.id == id }!.pins }
        // After comparison, use signed values, not the caller's config objects.
        return Authorized(pins: pins.filter { !credentialIDs.contains($0.server) } + trustedPins,
            localServers: local.map { configuration in
                guard secretLocalIDs.contains(configuration.id) else { return configuration }
                return localSecretServers.first { $0.configuration.id == configuration.id }!.configuration
            }, keychainService: Self.nodeKeychainService, keychainAccount: self.keychainAccount, leaseEndpoint: self.leaseEndpoint,
              managedServers: managed.map { selected in managedServers.first { $0.selection.id == selected.id }!.selection })
    }

    private func validatePins(_ pins: [MCPToolPin], server: String) throws {
        guard !pins.isEmpty, pins.count <= 128, pins.allSatisfy({ $0.server == server }) else { throw denied() }
        _ = try MCPPolicy(pins: pins, scrubber: SecretScrubber())
    }
    private func samePins(_ lhs: [MCPToolPin], _ rhs: [MCPToolPin]) -> Bool {
        (try? Self.byteEqual(lhs.sorted { $0.tool < $1.tool }, rhs.sorted { $0.tool < $1.tool })) == true
    }
    private static func byteEqual<T: Encodable>(_ lhs: T, _ rhs: T) throws -> Bool {
        let encoder = JSONEncoder(); encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        return try encoder.encode(lhs) == encoder.encode(rhs)
    }

    /// Shared by the executable and startup-order proofs. Credential IO cannot
    /// happen when signed deployment verification/authorization throws.
    public static func loadCredential<T>(authorize: () throws -> Void, load: () throws -> T) rethrows -> T {
        try authorize()
        return try load()
    }
    private func identifier(_ s: String) -> Bool {
        s.range(of: #"^[A-Za-z0-9_-][A-Za-z0-9._-]{0,63}$"#, options: .regularExpression) != nil && s != "." && s != ".."
    }
    private static func validHost(_ s: String) -> Bool {
        guard s.utf8.allSatisfy({ $0 < 0x80 }), s == s.lowercased(),
              !s.contains("*"), let url = URL(string: "https://" + s),
              url.host == s, url.user == nil, url.password == nil,
              url.port == nil, url.path.isEmpty, url.query == nil, url.fragment == nil else { return false }
        return !s.isEmpty && s.utf8.count <= 253
    }
    private func denied() -> MCPFailure { MCPFailure("permission_denied", "MCP deployment policy does not authorize this configuration") }
}
