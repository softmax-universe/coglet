import Foundation

public struct MCPFailure: Error, Equatable, Sendable {
    public let code: String
    public let message: String
    public init(_ code: String, _ message: String = "") { self.code = code; self.message = message }
}

/// Process-lifetime redaction registry. Retire credentials for use, not for redaction:
/// late provider responses must not disclose an already expired/revoked lease.
public final class SecretScrubber: @unchecked Sendable {
    private let lock = NSLock()
    private var values: Set<String> = []
    public init() {}
    public func register(_ secrets: [String]) {
        lock.lock(); defer { lock.unlock() }
        for value in secrets where !value.isEmpty { values.insert(value) }
    }
    public func text(_ input: String) -> String {
        lock.lock(); let secrets = values.sorted { $0.count > $1.count }; lock.unlock()
        var output = input
        // Redact bearer syntax even when a provider returned an unregistered token.
        let pattern = #"(?i)\bBearer\s+[A-Za-z0-9._~+/=-]+"#
        output = output.replacingOccurrences(of: pattern, with: "Bearer [REDACTED]", options: .regularExpression)
        for value in secrets { output = output.replacingOccurrences(of: value, with: "[REDACTED]") }
        return output
    }
    public func json(_ value: Any) -> Any {
        if let object = value as? [String: Any] {
            var result: [String: Any] = [:]
            for (key, item) in object { result[text(key)] = json(item) }
            return result
        }
        if let array = value as? [Any] { return array.map(json) }
        if let string = value as? String { return text(string) }
        return value
    }
    public func jsonData(_ data: Data) throws -> Data {
        let value = try JSONSerialization.jsonObject(with: data, options: [.fragmentsAllowed])
        return try JSONSerialization.data(withJSONObject: json(value), options: [.fragmentsAllowed, .sortedKeys])
    }
}

public struct MCPAccount: Codable, Equatable, Sendable {
    public let id: String
    public let label: String
    public init(id: String, label: String) { self.id = id; self.label = label }
}
public enum MCPConnectionStatus: String, Codable, Sendable { case connected, unreachable, unconfigured }
public enum MCPEffect: String, Codable, Sendable { case read, write }
public struct MCPToolPin: Codable, Equatable, Sendable {
    public let server: String
    public let tool: String
    public let schemaJSON: String
    public let schemaSHA256: String
    public let effect: MCPEffect
    public var approval: String { effect == .write ? "person" : "none" }
    public init(server: String, tool: String, schemaJSON: String, schemaSHA256: String, effect: MCPEffect) {
        self.server = server; self.tool = tool; self.schemaJSON = schemaJSON
        self.schemaSHA256 = schemaSHA256; self.effect = effect
    }
}
public struct MCPDiscoveredTool: Sendable, Equatable {
    public let name: String
    public let schemaJSON: String
    public init(name: String, schemaJSON: String) { self.name = name; self.schemaJSON = schemaJSON }
}
public struct MCPConsent: Sendable {
    public let server: String
    public let account: String?
    public let tool: String
    public let summary: String
    public let argumentPreview: String
}
public struct MCPCatalogChange: Sendable, Equatable {
    public let server: String
    public let revision: UInt64
    public let addedReads: Int
    public let addedWrites: Int
}

/// Trusted host configuration installs pins. Catalog discovery controls visibility
/// and revocation. Backends independently verify the approved schema at dispatch.
public final class MCPPolicy: @unchecked Sendable {
    private let lock = NSLock()
    private struct ToolKey: Hashable { let server: String; let tool: String }
    private var pins: [ToolKey: MCPToolPin] = [:]
    private var discovered: [String: [String: String]] = [:]
    // Call authority follows a particular observed tool schema. Restoring an old
    // schema creates fresh authority; it cannot revive an earlier consent/call.
    private var authorities: [ToolKey: MCPCancellationToken] = [:]
    public func authority(for pin: MCPToolPin) throws -> MCPCancellationToken {
        lock.lock(); defer { lock.unlock() }
        let key = Self.key(pin.server, pin.tool)
        guard pins[key] == pin, discovered[pin.server]?[pin.tool] == pin.schemaSHA256,
              let authority = authorities[key] else { throw MCPFailure("permission_denied", "tool policy changed") }
        return authority
    }
    private var revision: UInt64 = 1
    public let scrubber: SecretScrubber
    public init(pins: [MCPToolPin], scrubber: SecretScrubber) throws {
        self.scrubber = scrubber
        for pin in pins {
            guard Self.validName(pin.server, max: 64), Self.validName(pin.tool, max: 128),
                  pin.schemaJSON.utf8.count <= 65_536,
                  try Self.schemaDigest(pin.schemaJSON) == pin.schemaSHA256 else {
                throw MCPFailure("invalid_argument", "invalid host tool pin")
            }
            try MCPJSONSchema.checkSchema(pin.schemaJSON)
            let key = Self.key(pin.server, pin.tool)
            guard self.pins[key] == nil else { throw MCPFailure("invalid_argument", "duplicate host tool pin") }
            self.pins[key] = pin
        }
    }
    private static func validName(_ name: String, max: Int) -> Bool {
        !name.isEmpty && name.utf8.count <= max && name.utf8.allSatisfy { (0x21...0x7e).contains($0) }
    }
    private static func key(_ server: String, _ tool: String) -> ToolKey { .init(server: server, tool: tool) }
    public static func schemaDigest(_ json: String) throws -> String {
        let object = try JSONSerialization.jsonObject(with: Data(json.utf8), options: [.fragmentsAllowed])
        let bytes = try JSONSerialization.data(withJSONObject: object, options: [.sortedKeys, .fragmentsAllowed, .withoutEscapingSlashes])
        return LocalStdioHash.sha256Hex(bytes)
    }
    /// Unknown tools count as writes, not reads. Digest changes invalidate even
    /// previously reviewed read tools. No server-supplied annotation is consulted.
    public func refresh(server: String, tools: [MCPDiscoveredTool]) throws -> MCPCatalogChange? {
        guard Self.validName(server, max: 64) else { throw MCPFailure("invalid_argument") }
        guard tools.count <= 4096 else { throw MCPFailure("resource_exhausted") }
        var next: [String: String] = [:]
        for tool in tools {
            guard Self.validName(tool.name, max: 128), next[tool.name] == nil,
                  tool.schemaJSON.utf8.count <= 65_536 else { throw MCPFailure("invalid_argument") }
            next[tool.name] = try Self.schemaDigest(tool.schemaJSON)
        }
        lock.lock(); defer { lock.unlock() }
        let prior = discovered[server]
        guard prior != next else { return nil }
        guard revision < UInt64.max else { throw MCPFailure("resource_exhausted") }
        // Revocation reaches the concrete backend admission boundary, including
        // calls waiting in lease IO or a stdio slot after their last authorize().
        for tool in Set((prior ?? [:]).keys).union(next.keys) where prior?[tool] != next[tool] {
            let key = Self.key(server, tool)
            authorities.removeValue(forKey: key)?.revoke()
            if next[tool] != nil { authorities[key] = MCPCancellationToken() }
        }
        discovered[server] = next
        var reads = 0, writes = 0
        for (tool, digest) in next where prior?[tool] != digest {
            if let pin = pins[Self.key(server, tool)], pin.schemaSHA256 == digest, pin.effect == .read { reads += 1 }
            else { writes += 1 }
        }
        guard revision < UInt64.max else { throw MCPFailure("resource_exhausted") }
        revision += 1
        return .init(server: server, revision: revision, addedReads: reads, addedWrites: writes)
    }
    public func catalog(server: String?, cursor: String?, limit: Int, accounts: [String: [MCPAccount]]) throws -> [String: Any] {
        guard (1...64).contains(limit) else { throw MCPFailure("invalid_argument") }
        lock.lock(); defer { lock.unlock() }
        let offset: Int
        if let cursor {
            let parts = cursor.split(separator: ":", omittingEmptySubsequences: false)
            guard parts.count == 3, String(parts[0]) == String(revision),
                  String(parts[1]) == (server ?? "*"), let parsed = Int(parts[2]), parsed >= 0 else {
                throw MCPFailure("invalid_argument", "stale or invalid catalog cursor")
            }
            offset = parsed
        } else { offset = 0 }
        let available = pins.values.filter { pin in
            (server == nil || pin.server == server) && discovered[pin.server]?[pin.tool] == pin.schemaSHA256
        }.sorted { ($0.server, $0.tool) < ($1.server, $1.tool) }
        guard offset <= available.count else { throw MCPFailure("invalid_argument") }
        let page = available.dropFirst(offset).prefix(limit)
        var result: [String: Any] = ["revision": revision, "tools": page.map { pin -> [String: Any] in
            ["server": pin.server, "tool": pin.tool, "effect": pin.effect.rawValue, "approval": pin.approval,
             "accounts": (accounts[pin.server] ?? []).map(\.id), "schema_sha256": pin.schemaSHA256]
        }]
        if offset + page.count < available.count { result["next_cursor"] = "\(revision):\(server ?? "*"):\(offset + page.count)" }
        return scrubber.json(result) as! [String: Any]
    }
    public func authorize(operation: String, server: String, tool: String, account: String?,
                          accounts: [MCPAccount], argsJSON: String, summary: String?,
                          permittedOperations: Set<String>) throws -> (MCPToolPin, String?) {
        let (pin, selected, _) = try authorizeCall(operation: operation, server: server, tool: tool, account: account,
            accounts: accounts, argsJSON: argsJSON, summary: summary, permittedOperations: permittedOperations)
        return (pin, selected)
    }
    func authorizeCall(operation: String, server: String, tool: String, account: String?,
                       accounts: [MCPAccount], argsJSON: String, summary: String?,
                       permittedOperations: Set<String>) throws -> (MCPToolPin, String?, MCPCancellationToken) {
        guard permittedOperations.contains(operation), ["mcp.call", "mcp.write_call"].contains(operation) else {
            throw MCPFailure("permission_denied")
        }
        guard Self.validName(server, max: 64), Self.validName(tool, max: 128) else { throw MCPFailure("invalid_argument") }
        guard argsJSON.utf8.count <= 65_536 else { throw MCPFailure("resource_exhausted") }
        guard argsJSON.utf8.count >= 2 else { throw MCPFailure("invalid_argument") }
        lock.lock()
        let key = Self.key(server, tool)
        let pin = pins[key]
        let authority = authorities[key]
        let digest = discovered[server]?[tool]
        lock.unlock()
        guard let pin, let authority, digest == pin.schemaSHA256,
              (operation == "mcp.call" ? pin.effect == .read : pin.effect == .write) else {
            throw MCPFailure("permission_denied", "unknown, changed, or wrong-effect tool")
        }
        let selected: String?
        if let account {
            guard let approved = accounts.first(where: { Array($0.id.utf8) == Array(account.utf8) }) else { throw MCPFailure("invalid_argument", "unknown account") }
            selected = approved.id
        } else if accounts.count > 1 {
            let list = accounts.map { "\($0.id) (\($0.label))" }.joined(separator: ", ")
            throw MCPFailure("invalid_argument", scrubber.text("account required; available: " + list))
        } else { selected = accounts.first?.id }
        if pin.effect == .write {
            guard let summary, !summary.isEmpty, summary.utf8.count <= 256 else { throw MCPFailure("invalid_argument") }
        }
        try MCPJSONSchema.validate(argsJSON, schemaJSON: pin.schemaJSON)
        return (pin, selected, authority)
    }
    public func consent(pin: MCPToolPin, account: String?, argsJSON: String, summary: String) throws -> MCPConsent {
        let clean = try scrubber.jsonData(Data(argsJSON.utf8))
        return .init(server: scrubber.text(pin.server), account: account.map(scrubber.text), tool: scrubber.text(pin.tool),
                     summary: scrubber.text(summary), argumentPreview: String(decoding: clean, as: UTF8.self))
    }
    public func outcome(_ data: Data) throws -> String {
        // Check raw AND scrubbed sizes: never make an oversized response appear
        // successful merely because credential removal shortened it.
        guard data.count <= 65_536 else { throw MCPFailure("resource_exhausted") }
        let clean = try scrubber.jsonData(data)
        guard clean.count <= 65_536 else { throw MCPFailure("resource_exhausted") }
        return String(decoding: clean, as: UTF8.self)
    }
}
