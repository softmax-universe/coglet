import Foundation

/// MCP Streamable HTTP client pieces (spec 2025-06-18 transports + lifecycle):
/// initialize negotiation, `notifications/initialized`, `Mcp-Session-Id` capture
/// and replay, `MCP-Protocol-Version`, JSON or bounded SSE responses.
///
/// No listener is created and nothing here retries. Callers decide whether a
/// session-expiry (HTTP 404) may be re-initialized; tool invocations never are.

/// Injectable time source so overall-deadline and lease-expiry behaviour is
/// deterministic under test. `uptime` is monotonic; `wall` bounds the lease.
public struct MCPClock: Sendable {
    public let wall: @Sendable () -> Date
    public let uptime: @Sendable () -> TimeInterval
    public init(wall: @escaping @Sendable () -> Date, uptime: @escaping @Sendable () -> TimeInterval) { self.wall = wall; self.uptime = uptime }
    public static let system = MCPClock(wall: { Date() }, uptime: { ProcessInfo.processInfo.systemUptime })
}

/// Negotiated session. `sessionID` is nil when the server assigned none (stateless).
struct MCPSessionContext: Sendable, Equatable {
    let sessionID: String?
    let protocolVersion: String
}

/// HTTP 404 on a request that carried a session id: the server ended the session.
/// The request did not execute under that session.
struct MCPSessionExpired: Error {}

/// Incremental Server-Sent Events decoder (WHATWG event-stream rules): LF, CRLF and
/// CR line ends, `:` comments, multi-line `data`, `event` type. An event that is not
/// terminated by a blank line when the stream ends is discarded, as the spec says.
struct MCPSSEParser {
    private var line: [UInt8] = []
    private var lastWasCR = false
    private var data: [String] = []
    private var event: String?

    /// Feeds bytes; returns the payloads of events completed by them (`message` type only).
    mutating func feed(_ chunk: Data) -> [Data] {
        var out: [Data] = []
        for byte in chunk {
            if byte == 0x0A {
                if lastWasCR { lastWasCR = false; continue }
                endLine(&out)
            } else if byte == 0x0D {
                lastWasCR = true; endLine(&out)
            } else {
                lastWasCR = false; line.append(byte)
            }
        }
        return out
    }
    private mutating func endLine(_ out: inout [Data]) {
        defer { line.removeAll(keepingCapacity: true) }
        if line.isEmpty {
            if !data.isEmpty, event == nil || event == "message" { out.append(Data(data.joined(separator: "\n").utf8)) }
            data = []; event = nil; return
        }
        if line.first == UInt8(ascii: ":") { return }
        var text = String(decoding: line, as: UTF8.self)
        if text.hasPrefix("\u{FEFF}") { text.removeFirst() }
        let field: String, value: String
        if let colon = text.firstIndex(of: ":") {
            field = String(text[..<colon])
            var rest = text[text.index(after: colon)...]
            if rest.first == " " { rest = rest.dropFirst() }
            value = String(rest)
        } else { field = text; value = "" }
        switch field {
        case "data": data.append(value)
        case "event": event = value
        default: break // id / retry: resumability is not used; we never re-GET.
        }
    }
}

/// Finds the JSON-RPC response for one request id in an SSE stream, ignoring server
/// notifications/requests and unrelated ids. Safe to call from the transport delegate.
final class MCPSSEResponseScanner: @unchecked Sendable {
    private let lock = NSLock()
    private let id: String
    private var parser = MCPSSEParser()
    private var found: Data?
    private var bytesFed = 0
    init(id: String) { self.id = id }
    var response: Data? { lock.lock(); defer { lock.unlock() }; return found }
    var fed: Int { lock.lock(); defer { lock.unlock() }; return bytesFed }
    /// Returns true once the matching response was seen.
    @discardableResult func feed(_ chunk: Data) -> Bool {
        lock.lock(); defer { lock.unlock() }
        bytesFed += chunk.count
        if found != nil { return true }
        for payload in parser.feed(chunk) {
            guard let object = try? JSONSerialization.jsonObject(with: payload) else { continue }
            let candidates = (object as? [Any]) ?? [object]
            for case let message as [String: Any] in candidates {
                if message["id"] as? String == id, message["result"] != nil || message["error"] != nil {
                    found = payload; return true
                }
            }
        }
        return false
    }
}

struct MCPStreamableClient: Sendable {
    /// Versions this client can speak over Streamable HTTP. The first is requested.
    static let supportedVersions = ["2025-06-18", "2025-03-26"]
    static let maxSessionIDBytes = 512
    let transport: any MCPHTTPTransport
    let scrubber: SecretScrubber

    static func envelope(method: String, id: String?, params: Data?) throws -> Data {
        var head: [String: Any] = ["jsonrpc": "2.0", "method": method]
        if let id { head["id"] = id }
        let prefix = try JSONSerialization.data(withJSONObject: head, options: [.sortedKeys])
        guard let params else { return prefix }
        // Splice raw params: never re-serialize argument numbers.
        var body = prefix.dropLast(); body.append(contentsOf: Data(",\"params\":".utf8)); body.append(contentsOf: params); body.append(UInt8(ascii: "}"))
        return Data(body)
    }
    /// Lease headers can carry credentials but may not choose the session or version.
    static func headers(lease: ComposioLease, session: MCPSessionContext?) -> [String: String] {
        var headers = lease.headers.filter { !["mcp-session-id", "mcp-protocol-version"].contains($0.key.lowercased()) }
        if let session {
            headers["MCP-Protocol-Version"] = session.protocolVersion
            if let id = session.sessionID { headers["Mcp-Session-Id"] = id }
        }
        return headers
    }
    static func validSessionID(_ value: String) -> Bool {
        !value.isEmpty && value.utf8.count <= maxSessionIDBytes && value.utf8.allSatisfy { (0x21...0x7E).contains($0) }
    }

    /// initialize, version negotiation, session id capture, then `notifications/initialized`.
    /// `budget` yields the remaining overall seconds before each HTTP exchange (and throws
    /// when the deadline or lease is exhausted); `timeout` is never reused per stage.
    func initialize(lease: ComposioLease, budget: () throws -> TimeInterval, token: MCPCancellationToken) throws -> MCPSessionContext {
        let id = UUID().uuidString
        let params = try JSONSerialization.data(withJSONObject: [
            "protocolVersion": Self.supportedVersions[0], "capabilities": [String: Any](),
            "clientInfo": ["name": "SoftmaxMCPHost", "version": "1"]])
        let body = try Self.envelope(method: "initialize", id: id, params: params)
        let scanner = MCPSSEResponseScanner(id: id)
        let response = try transport.exchange(url: lease.endpoint, headers: Self.headers(lease: lease, session: nil), body: body,
                                              timeout: try budget(), maxBytes: 65_536, token: token, onData: { scanner.feed($0) })
        guard (200...299).contains(response.status) else { throw MCPFailure("unavailable", "MCP initialize refused") }
        let result = try Self.result(of: response, id: id, scanner: scanner)
        guard let object = try JSONSerialization.jsonObject(with: result) as? [String: Any],
              let version = object["protocolVersion"] as? String, Self.supportedVersions.contains(version) else {
            throw MCPFailure("unavailable", "unsupported MCP protocol version")
        }
        var sessionID: String?
        if let value = response.headers["mcp-session-id"] {
            guard Self.validSessionID(value) else { throw MCPFailure("unavailable", "invalid MCP session id") }
            scrubber.register([value]); sessionID = value
        }
        let context = MCPSessionContext(sessionID: sessionID, protocolVersion: version)
        let notification = try Self.envelope(method: "notifications/initialized", id: nil, params: nil)
        let ack = try transport.exchange(url: lease.endpoint, headers: Self.headers(lease: lease, session: context), body: notification,
                                         timeout: try budget(), maxBytes: 4_096, token: token, onData: nil)
        if ack.status == 404, sessionID != nil { throw MCPSessionExpired() }
        guard ack.status == 202 || ack.status == 200 else { throw MCPFailure("unavailable", "MCP initialized notification refused") }
        return context
    }

    /// One JSON-RPC request on an established session. Never retries.
    func request(lease: ComposioLease, session: MCPSessionContext, method: String, params: Data, timeout: TimeInterval,
                 maxBytes: Int, token: MCPCancellationToken) throws -> Data {
        let id = UUID().uuidString
        let body = try Self.envelope(method: method, id: id, params: params)
        let scanner = MCPSSEResponseScanner(id: id)
        let response = try transport.exchange(url: lease.endpoint, headers: Self.headers(lease: lease, session: session), body: body,
                                              timeout: timeout, maxBytes: maxBytes, token: token, onData: { scanner.feed($0) })
        if response.status == 404, session.sessionID != nil { throw MCPSessionExpired() }
        guard (200...299).contains(response.status) else { throw MCPFailure("unavailable", "MCP HTTP refused") }
        if let returnedID = response.headers["mcp-session-id"] {
            guard Self.validSessionID(returnedID) else { throw MCPFailure("unavailable", "invalid MCP session id") }
            scrubber.register([returnedID])
            guard returnedID == session.sessionID else { throw MCPSessionExpired() }
        }
        return try Self.result(of: response, id: id, scanner: scanner)
    }

    /// Extracts the JSON-RPC `result` (re-serialized, sorted) for `id` from a JSON or SSE body.
    static func result(of response: MCPHTTPResponse, id: String, scanner: MCPSSEResponseScanner) throws -> Data {
        let type = (response.headers["content-type"] ?? "").lowercased()
        let sniffedSSE = type.isEmpty && ["data:", "event:", "id:", ":", "retry:"].contains { response.body.starts(with: Data($0.utf8)) }
        var envelope: Data
        if type.hasPrefix("text/event-stream") || sniffedSSE {
            if scanner.fed == 0 { scanner.feed(response.body) }
            guard let found = scanner.response else { throw MCPFailure("unavailable", "MCP stream ended without a response") }
            envelope = found
        } else if type.isEmpty || type.hasPrefix("application/json") {
            envelope = response.body
        } else {
            throw MCPFailure("unavailable", "unsupported MCP response type")
        }
        guard let parsed = try? JSONSerialization.jsonObject(with: envelope) else { throw MCPFailure("unavailable", "invalid MCP response") }
        var message = parsed as? [String: Any]
        if message == nil, let batch = parsed as? [Any] { message = batch.compactMap { $0 as? [String: Any] }.first { $0["id"] as? String == id } }
        guard let object = message, object["id"] as? String == id, object["jsonrpc"] as? String == "2.0" else {
            throw MCPFailure("unavailable", "invalid MCP response")
        }
        guard object["error"] == nil, let result = object["result"] else { throw MCPFailure("unavailable", "MCP request refused") }
        return try JSONSerialization.data(withJSONObject: result, options: [.fragmentsAllowed, .sortedKeys, .withoutEscapingSlashes])
    }
}
