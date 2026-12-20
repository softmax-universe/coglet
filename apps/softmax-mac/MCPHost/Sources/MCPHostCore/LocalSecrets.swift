import Foundation

public struct LocalSecretLease: Codable, Sendable {
    public let environment: [String: String]
    public let expiresUnixSeconds: UInt64
    public init(environment: [String: String], expiresUnixSeconds: UInt64) { self.environment = environment; self.expiresUnixSeconds = expiresUnixSeconds }
}
public protocol LocalSecretLeaseProvider: Sendable {
    func lease(server: String, timeout: TimeInterval, token: MCPCancellationToken) throws -> LocalSecretLease
}
public struct HubLocalSecretLeaseProvider: LocalSecretLeaseProvider, Sendable {
    public let endpoint: URL
    public let transport: any MCPHTTPTransport
    public let scrubber: SecretScrubber
    public let authentication: @Sendable () throws -> String
    public init(endpoint: URL, transport: any MCPHTTPTransport, scrubber: SecretScrubber, authentication: @escaping @Sendable () throws -> String) {
        self.endpoint = endpoint; self.transport = transport; self.scrubber = scrubber; self.authentication = authentication
    }
    public func lease(server: String, timeout: TimeInterval, token cancellation: MCPCancellationToken) throws -> LocalSecretLease {
        let token = try admitAuthentication(authentication, token: cancellation, scrubber: scrubber)
        let body = try JSONSerialization.data(withJSONObject: ["adapter": "SoftmaxMCPHost", "server": server, "kind": "local_stdio"])
        let data = try transport.post(url: endpoint, headers: ["Authorization": "Bearer " + token], body: body, timeout: timeout, maxBytes: 65_536, token: cancellation)
        guard let lease = try? JSONDecoder().decode(LocalSecretLease.self, from: data) else { throw MCPFailure("unavailable", "invalid local lease response") }
        scrubber.register(Array(lease.environment.values))
        return lease
    }
}

/// Authentication is an effect (keychain read, credential material enters the process),
/// so it is admitted atomically under the generation's token: once `revoke()` returns,
/// `authentication` is never invoked again, and `revoke()` cannot interleave with one in
/// progress. The closure must be short and non-blocking. The credential is registered
/// with the scrubber before it is used.
func admitAuthentication(_ authentication: @Sendable () throws -> String, token: MCPCancellationToken, scrubber: SecretScrubber) throws -> String {
    let admitted = try token.admit { () throws -> (value: String, cancel: @Sendable () -> Void) in
        let credential = try authentication()
        return (credential, {})
    }
    admitted.registration.release()
    scrubber.register([admitted.value])
    return admitted.value
}
