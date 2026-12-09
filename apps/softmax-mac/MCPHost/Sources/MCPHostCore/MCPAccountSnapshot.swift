import Foundation

/// Read-only, last-observed metadata on the authenticated app/helper lifeline.
/// This is not grant authority or proof of an account-specific tool call.
public struct MCPAccountSnapshot: Codable, Sendable, Equatable {
    public struct Account: Codable, Sendable, Equatable {
        public let id: String
        public let label: String
    }
    public struct Server: Codable, Sendable, Equatable {
        public let server: String
        public let kind: String
        public let status: MCPConnectionStatus
        public let accounts: [Account]
    }
    public let servers: [Server]
    public static let maximumBytes = 32_768

    public func validate() throws {
        guard servers.count <= 64, Set(servers.map(\.server)).count == servers.count else { throw MCPFailure("invalid_argument") }
        for server in servers {
            guard !server.server.isEmpty, server.server.utf8.count <= 128,
                  ["local_stdio", "composio"].contains(server.kind), server.accounts.count <= 64,
                  Set(server.accounts.map(\.id)).count == server.accounts.count,
                  server.accounts.allSatisfy({ !$0.id.isEmpty && $0.id.utf8.count <= 256 && $0.label.utf8.count <= 256 }) else {
                throw MCPFailure("invalid_argument")
            }
        }
    }

    public func frame() throws -> [UInt8] {
        try validate()
        let bytes = Array(try JSONEncoder().encode(self))
        guard !bytes.isEmpty, bytes.count <= Self.maximumBytes else { throw MCPFailure("resource_exhausted") }
        let n = UInt32(bytes.count)
        return [UInt8(n >> 24), UInt8((n >> 16) & 255), UInt8((n >> 8) & 255), UInt8(n & 255)] + bytes
    }
}

/// Incremental bounded decoder. Neither a fragmented header/body nor multiple
/// frames in one nonblocking read changes the per-frame memory bound.
public struct MCPAccountSnapshotDecoder: Sendable {
    private var bytes: [UInt8] = []
    public init() {}
    public mutating func append(_ chunk: [UInt8]) throws -> [MCPAccountSnapshot] {
        guard chunk.count <= 4096 else { throw MCPFailure("resource_exhausted") }
        var result: [MCPAccountSnapshot] = []
        for byte in chunk {
            bytes.append(byte)
            guard bytes.count >= 4 else { continue }
            let length = bytes.prefix(4).reduce(0) { ($0 << 8) | Int($1) }
            guard (1...MCPAccountSnapshot.maximumBytes).contains(length) else { throw MCPFailure("invalid_argument") }
            if bytes.count == length + 4 {
                let value = try JSONDecoder().decode(MCPAccountSnapshot.self, from: Data(bytes.dropFirst(4)))
                try value.validate()
                result.append(value)
                bytes.removeAll(keepingCapacity: true)
            }
        }
        return result
    }
}
