import XCTest
import Foundation
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif
@testable import MCPHostCore

// MARK: - URLProtocol stub: the REAL BoundedMCPHTTP (URLSession, delegate bounds, redirects,
// task admission/cancellation) runs against a deterministic in-process "server".

struct StubRequest: @unchecked Sendable {
    let method: String, url: URL, headers: [String: String], body: Data
    func header(_ name: String) -> String? { headers.first { $0.key.lowercased() == name.lowercased() }?.value }
    var json: [String: Any] { (try? JSONSerialization.jsonObject(with: body) as? [String: Any]) ?? [:] }
    var rpcMethod: String { json["method"] as? String ?? "?" }
}
struct StubReply: @unchecked Sendable {
    var status = 200
    var headers: [String: String] = ["Content-Type": "application/json"]
    var chunks: [Data] = []
    var chunkDelay: TimeInterval = 0
    /// Never answer at all (no status line): models a stalled server.
    var hangBeforeResponse = false
    /// Send headers/chunks but never finish the body: an SSE stream the server keeps open.
    var keepOpen = false
}
final class StubRouter: @unchecked Sendable {
    private let lock = NSLock()
    private var _handler: (@Sendable (StubRequest) -> StubReply)?
    private var _requests: [StubRequest] = []
    private var _stopped = 0
    var handler: (@Sendable (StubRequest) -> StubReply)? {
        get { lock.lock(); defer { lock.unlock() }; return _handler }
        set { lock.lock(); _handler = newValue; lock.unlock() }
    }
    var requests: [StubRequest] { lock.lock(); defer { lock.unlock() }; return _requests }
    var stopped: Int { lock.lock(); defer { lock.unlock() }; return _stopped }
    func record(_ request: StubRequest) { lock.lock(); _requests.append(request); lock.unlock() }
    func noteStopped() { lock.lock(); _stopped += 1; lock.unlock() }
    func reset() { lock.lock(); _handler = nil; _requests = []; _stopped = 0; lock.unlock() }
    func methods() -> [String] { requests.map(\.rpcMethod) }
}
final class StubURLProtocol: URLProtocol, @unchecked Sendable {
    static let router = StubRouter()
    private let queue = DispatchQueue(label: "stub.urlprotocol")
    private let flag = NSLock()
    private var cancelled = false
    private var isCancelled: Bool { flag.lock(); defer { flag.unlock() }; return cancelled }
    override class func canInit(with request: URLRequest) -> Bool { true }
    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }
    private func bodyData() -> Data {
        if let body = request.httpBody { return body }
        guard let stream = request.httpBodyStream else { return Data() }
        stream.open(); defer { stream.close() }
        var out = Data(); var buffer = [UInt8](repeating: 0, count: 8192)
        while stream.hasBytesAvailable {
            let n = stream.read(&buffer, maxLength: buffer.count)
            if n <= 0 { break }
            out.append(buffer, count: n)
        }
        return out
    }
    override func startLoading() {
        let seen = StubRequest(method: request.httpMethod ?? "GET", url: request.url!, headers: request.allHTTPHeaderFields ?? [:], body: bodyData())
        let router = Self.router
        router.record(seen)
        guard let reply = router.handler?(seen) else { client?.urlProtocol(self, didFailWithError: URLError(.cannotConnectToHost)); return }
        if reply.hangBeforeResponse { return }
        let response = HTTPURLResponse(url: request.url!, statusCode: reply.status, httpVersion: "HTTP/1.1", headerFields: reply.headers)!
        client?.urlProtocol(self, didReceive: response, cacheStoragePolicy: .notAllowed)
        queue.async { [self] in
            for chunk in reply.chunks {
                if reply.chunkDelay > 0 { Thread.sleep(forTimeInterval: reply.chunkDelay) }
                if isCancelled { return }
                client?.urlProtocol(self, didLoad: chunk)
            }
            if !reply.keepOpen, !isCancelled { client?.urlProtocolDidFinishLoading(self) }
        }
    }
    override func stopLoading() {
        flag.lock(); cancelled = true; flag.unlock()
        Self.router.noteStopped()
    }
}

// MARK: - A scripted MCP server

final class Once: @unchecked Sendable {
    private let lock = NSLock(); private var fired = false
    func take() -> Bool { lock.lock(); defer { lock.unlock() }; defer { fired = true }; return !fired }
}
final class FakeMCPServer: @unchecked Sendable {
    private let lock = NSLock()
    private var _initializes = 0
    var version = "2025-06-18"
    var issueSessionID = true
    var sessionPrefix = "sess-"
    /// Per-method override; return nil to fall through to the default behaviour.
    var overrides: [String: @Sendable (StubRequest) -> StubReply?] = [:]
    var initializes: Int { lock.lock(); defer { lock.unlock() }; return _initializes }

    static func rpc(id: Any, result: Any) -> Data {
        try! JSONSerialization.data(withJSONObject: ["jsonrpc": "2.0", "id": id, "result": result])
    }
    static func json(_ data: Data, headers: [String: String] = [:]) -> StubReply {
        StubReply(headers: ["Content-Type": "application/json"].merging(headers) { _, new in new }, chunks: [data])
    }
    static func sse(_ events: [String], keepOpen: Bool = false) -> StubReply {
        StubReply(headers: ["Content-Type": "text/event-stream"], chunks: events.map { Data($0.utf8) }, keepOpen: keepOpen)
    }
    func handle(_ request: StubRequest) -> StubReply {
        let method = request.rpcMethod, id = request.json["id"] ?? NSNull()
        if let custom = overrides[method], let reply = custom(request) { return reply }
        switch method {
        case "initialize":
            lock.lock(); _initializes += 1; let n = _initializes; lock.unlock()
            let result: [String: Any] = ["protocolVersion": version, "capabilities": ["tools": [String: Any]()], "serverInfo": ["name": "fake", "version": "1"]]
            return Self.json(Self.rpc(id: id, result: result), headers: issueSessionID ? ["Mcp-Session-Id": "\(sessionPrefix)\(n)"] : [:])
        case "notifications/initialized":
            return StubReply(status: 202, headers: [:], chunks: [])
        case "tools/list":
            let names = request.url.query == nil ? ["read"] : ["read", "send"]
            return Self.json(Self.rpc(id: id, result: ["tools": names.map { ["name": $0, "inputSchema": ["type": "object"]] }]))
        case "tools/call":
            return Self.json(Self.rpc(id: id, result: ["content": [["type": "text", "text": "done"]]]))
        default:
            return StubReply(status: 400, headers: [:], chunks: [])
        }
    }
}

final class LeaseSource: ComposioLeaseProvider, @unchecked Sendable {
    private let lock = NSLock()
    private var _leases = 0
    var headers: [String: String] = ["Authorization": "Bearer leased-secret"]
    var ttl: UInt64 = 300
    var selectedAccountOverride: String?
    let wall: @Sendable () -> Date
    init(wall: @escaping @Sendable () -> Date = { Date() }) { self.wall = wall }
    var leases: Int { lock.lock(); defer { lock.unlock() }; return _leases }
    func lease(server: String, account: String?, timeout: TimeInterval, token: MCPCancellationToken) throws -> ComposioLease? {
        lock.lock(); _leases += 1; lock.unlock()
        return ComposioLease(endpoint: URL(string: account == nil ? "https://mcp.composio.test/session" : "https://mcp.composio.test/session?selected=1")!, headers: headers,
                             expiresUnixSeconds: UInt64(wall().timeIntervalSince1970) + ttl,
                             accounts: [.init(id: "work", label: "Work")], secrets: ["leased-secret"], selectedAccount: selectedAccountOverride ?? account)
    }
}

final class FakeClock: @unchecked Sendable {
    private let lock = NSLock()
    private var wallNow = Date(timeIntervalSince1970: 1_800_000_000), up: TimeInterval = 1000
    func advance(_ seconds: TimeInterval) { lock.lock(); wallNow += seconds; up += seconds; lock.unlock() }
    var clock: MCPClock {
        MCPClock(wall: { [self] in lock.lock(); defer { lock.unlock() }; return wallNow },
                 uptime: { [self] in lock.lock(); defer { lock.unlock() }; return up })
    }
}

/// In-process exchange transport that records the budget each stage was given.
final class ScriptedTransport: MCPHTTPTransport, @unchecked Sendable {
    private let lock = NSLock()
    private var _timeouts: [(method: String, timeout: TimeInterval)] = []
    let server: FakeMCPServer
    /// Runs when a request for `method` arrives (e.g. to advance a fake clock).
    var onMethod: [String: @Sendable () -> Void] = [:]
    init(server: FakeMCPServer) { self.server = server }
    var timeouts: [(method: String, timeout: TimeInterval)] { lock.lock(); defer { lock.unlock() }; return _timeouts }
    func post(url: URL, headers: [String: String], body: Data, timeout: TimeInterval, maxBytes: Int, token: MCPCancellationToken) throws -> Data { throw MCPFailure("unavailable") }
    func exchange(url: URL, headers: [String: String], body: Data, timeout: TimeInterval, maxBytes: Int, token: MCPCancellationToken,
                  onData: (@Sendable (Data) -> Bool)?) throws -> MCPHTTPResponse {
        let request = StubRequest(method: "POST", url: url, headers: headers, body: body)
        try token.check()
        lock.lock(); _timeouts.append((request.rpcMethod, timeout)); lock.unlock()
        onMethod[request.rpcMethod]?()
        let reply = server.handle(request)
        let data = reply.chunks.reduce(into: Data()) { $0.append($1) }
        _ = onData?(data)
        var kept: [String: String] = [:]
        for (key, value) in reply.headers { kept[key.lowercased()] = value }
        return MCPHTTPResponse(status: reply.status, headers: kept, body: data)
    }
    func cancel() {}
}

final class StreamableHTTPTests: MCPHostTestCase {
    var server = FakeMCPServer()
    var leases = LeaseSource()
    let router = StubURLProtocol.router

    override func setUp() {
        super.setUp()
        router.reset(); server = FakeMCPServer(); leases = LeaseSource()
        let server = server
        router.handler = { server.handle($0) }
    }
    func backend(scrubber: SecretScrubber = SecretScrubber()) -> ComposioMCPBackend {
        ComposioMCPBackend(id: "gmail", allowedHosts: ["mcp.composio.test"], provider: leases,
                           transport: BoundedMCPHTTP(protocolClasses: [StubURLProtocol.self]), scrubber: scrubber)
    }
    func failureCode(_ body: () throws -> Void) -> String? {
        do { try body(); return nil } catch { return (error as? MCPFailure)?.code ?? "\(error)" }
    }
    func send(_ http: ComposioMCPBackend, timeout: TimeInterval = 5, token: MCPCancellationToken = MCPCancellationToken()) throws {
        _ = try http.call(tool: "send", schemaSHA256: MCPPolicy.schemaDigest(#"{"type":"object"}"#), account: "work", argsJSON: "{}", timeout: timeout, token: token)
    }

    func testAccountLeaseAndCacheRequireExactBytes() throws {
        let http = backend()
        let composed = "caf\u{e9}", decomposed = "cafe\u{301}"
        _ = try http.call(tool: "read", schemaSHA256: MCPPolicy.schemaDigest(#"{"type":"object"}"#), account: composed, argsJSON: "{}", timeout: 5, token: MCPCancellationToken())
        _ = try http.call(tool: "read", schemaSHA256: MCPPolicy.schemaDigest(#"{"type":"object"}"#), account: composed, argsJSON: "{}", timeout: 5, token: MCPCancellationToken())
        XCTAssertEqual(leases.leases, 1, "exact account reuses its lease")
        let requests = router.requests.count
        leases.selectedAccountOverride = composed
        XCTAssertEqual(failureCode {
            _ = try http.call(tool: "read", schemaSHA256: MCPPolicy.schemaDigest(#"{"type":"object"}"#), account: decomposed, argsJSON: "{}", timeout: 5, token: MCPCancellationToken())
        }, "permission_denied")
        XCTAssertEqual(leases.leases, 2, "Unicode alias must not reuse the prior lease")
        XCTAssertEqual(router.requests.count, requests, "wrong-account lease must never reach MCP")
        http.stop()
        let fresh = backend()
        XCTAssertEqual(failureCode {
            _ = try fresh.call(tool: "read", schemaSHA256: MCPPolicy.schemaDigest(#"{"type":"object"}"#), account: decomposed, argsJSON: "{}", timeout: 5, token: MCPCancellationToken())
        }, "permission_denied")
        XCTAssertEqual(router.requests.count, requests)
    }

    // MARK: lifecycle, session id and protocol version

    func testInitializeThenInitializedThenRequestsReplaySessionAndVersion() throws {
        let http = backend()
        let tools = try http.discover(timeout: 5, token: MCPCancellationToken())
        XCTAssertEqual(tools.map(\.name), ["read"])
        let result = try http.call(tool: "read", schemaSHA256: MCPPolicy.schemaDigest(#"{"type":"object"}"#), account: "work", argsJSON: "{\"n\":1.10}", timeout: 5, token: MCPCancellationToken())
        XCTAssertTrue(String(decoding: result, as: UTF8.self).contains("done"))
        // Calling for a different account is a new lease and therefore a new session.
        XCTAssertEqual(router.methods(), ["initialize", "notifications/initialized", "tools/list",
                                          "initialize", "notifications/initialized", "tools/list", "tools/call"])
        let requests = router.requests
        let initialize = requests[0]
        XCTAssertNil(initialize.header("Mcp-Session-Id"), "initialize must not carry a session id")
        let params = initialize.json["params"] as! [String: Any]
        XCTAssertEqual(params["protocolVersion"] as? String, "2025-06-18")
        XCTAssertNotNil(params["capabilities"] as? [String: Any])
        XCTAssertEqual((params["clientInfo"] as? [String: Any])?["name"] as? String, "SoftmaxMCPHost")
        XCTAssertNil(params["_meta"], "account selection is a lease property, never an invented field")
        XCTAssertTrue(initialize.header("Accept")!.contains("application/json") && initialize.header("Accept")!.contains("text/event-stream"))
        XCTAssertEqual(initialize.method, "POST")
        let initialized = requests[1]
        XCTAssertNil(initialized.json["id"], "notifications have no id")
        XCTAssertNil(initialized.json["params"])
        XCTAssertEqual(initialized.header("Mcp-Session-Id"), "sess-1")
        XCTAssertEqual(initialized.header("MCP-Protocol-Version"), "2025-06-18")
        let list = requests[2]
        XCTAssertEqual(list.header("Mcp-Session-Id"), "sess-1"); XCTAssertEqual(list.header("MCP-Protocol-Version"), "2025-06-18")
        XCTAssertEqual(list.header("Authorization"), "Bearer leased-secret")
        let selectedList = requests[5], call = requests[6]
        XCTAssertEqual(selectedList.header("Mcp-Session-Id"), "sess-2")
        XCTAssertEqual(selectedList.url, call.url)
        XCTAssertEqual(call.header("Mcp-Session-Id"), "sess-2"); XCTAssertEqual(call.header("MCP-Protocol-Version"), "2025-06-18")
        XCTAssertTrue(String(decoding: call.body, as: UTF8.self).contains("\"arguments\":{\"n\":1.10}"), "argument bytes are spliced, not re-serialized")
        XCTAssertEqual(leases.leases, 2)
    }
    func testSelectedSessionWithChangedSchemaNeverReceivesToolCall() throws {
        let http = backend()
        server.overrides["tools/list"] = { request in
            guard request.header("Mcp-Session-Id") == "sess-2" else { return nil }
            let tool: [String: Any] = ["name": "read", "inputSchema": ["type": "object", "required": ["changed"]]]
            return FakeMCPServer.json(FakeMCPServer.rpc(id: request.json["id"]!, result: ["tools": [tool]]))
        }
        let schema = #"{"type":"object"}"#
        let digest = try MCPPolicy.schemaDigest(schema)
        let pin = MCPToolPin(server: "gmail", tool: "read", schemaJSON: schema, schemaSHA256: digest, effect: .read)
        let policy = try MCPPolicy(pins: [pin], scrubber: SecretScrubber())
        let tools = try http.discover(timeout: 5, token: MCPCancellationToken())
        _ = try policy.refresh(server: "gmail", tools: tools)
        let (approved, account, authority) = try policy.authorizeCall(operation: "mcp.call", server: "gmail", tool: "read",
            account: nil, accounts: http.accounts().1, argsJSON: "{}", summary: nil, permittedOperations: ["mcp.call"])
        XCTAssertEqual(account, "work")
        XCTAssertEqual(failureCode {
            _ = try http.call(tool: approved.tool, schemaSHA256: approved.schemaSHA256, account: account,
                              argsJSON: "{}", timeout: 5, token: authority)
        }, "permission_denied")
        XCTAssertEqual(router.methods(), ["initialize", "notifications/initialized", "tools/list",
                                          "initialize", "notifications/initialized", "tools/list"])
        XCTAssertEqual(router.requests.last?.header("Mcp-Session-Id"), "sess-2")
        XCTAssertEqual(router.requests.last?.url.query, "selected=1")
    }

    func testAccountReplacementBetweenVerificationAndResumeRevokesOldCall() throws {
        final class PausedTransport: MCPHTTPTransport, @unchecked Sendable {
            let transport = BoundedMCPHTTP(protocolClasses: [StubURLProtocol.self])
            let ready = DispatchSemaphore(value: 0), proceed = DispatchSemaphore(value: 0)
            let once = Once()

            func post(url: URL, headers: [String: String], body: Data, timeout: TimeInterval, maxBytes: Int,
                      token: MCPCancellationToken) throws -> Data {
                throw MCPFailure("unavailable")
            }

            func exchange(url: URL, headers: [String: String], body: Data, timeout: TimeInterval, maxBytes: Int,
                          token: MCPCancellationToken, onData: (@Sendable (Data) -> Bool)?) throws -> MCPHTTPResponse {
                let request = StubRequest(method: "POST", url: url, headers: headers, body: body)
                if request.rpcMethod == "tools/call", once.take() {
                    ready.signal()
                    guard proceed.wait(timeout: .now() + 10) == .success else { throw MCPFailure("deadline_exceeded") }
                }
                return try transport.exchange(url: url, headers: headers, body: body, timeout: timeout,
                                              maxBytes: maxBytes, token: token, onData: onData)
            }

            func cancel() { transport.cancel() }
        }

        let transport = PausedTransport()
        let http = ComposioMCPBackend(id: "gmail", allowedHosts: ["mcp.composio.test"], provider: leases,
                                     transport: transport, scrubber: SecretScrubber())
        let digest = try MCPPolicy.schemaDigest(#"{"type":"object"}"#)
        let outcome = Latch<String?>(nil), finished = DispatchSemaphore(value: 0)
        DispatchQueue.global().async {
            defer { finished.signal() }
            do {
                _ = try http.call(tool: "read", schemaSHA256: digest, account: "work", argsJSON: "{}",
                                  timeout: 15, token: MCPCancellationToken())
            } catch { outcome.value = (error as? MCPFailure)?.code }
        }
        defer { transport.proceed.signal() }
        XCTAssertEqual(transport.ready.wait(timeout: .now() + 5), .success)
        XCTAssertEqual(router.requests.last?.rpcMethod, "tools/list")
        XCTAssertEqual(router.requests.last?.header("Mcp-Session-Id"), "sess-1")
        _ = try http.call(tool: "read", schemaSHA256: digest, account: "other", argsJSON: "{}",
                          timeout: 5, token: MCPCancellationToken())
        transport.proceed.signal()
        XCTAssertEqual(finished.wait(timeout: .now() + 5), .success)
        XCTAssertEqual(outcome.value, "cancelled")
        let calls = router.requests.filter { $0.rpcMethod == "tools/call" }
        XCTAssertEqual(calls.count, 1)
        XCTAssertEqual(calls.first?.header("Mcp-Session-Id"), "sess-2")
    }

    func testExpiredSessionDuringVerificationDoesNotRetryOrSendCall() throws {
        server.overrides["tools/list"] = { _ in StubReply(status: 404, headers: [:], chunks: []) }
        XCTAssertEqual(failureCode { try send(backend()) }, "unavailable")
        XCTAssertEqual(router.methods(), ["initialize", "notifications/initialized", "tools/list"])
    }

    func testVerificationResponseWithDifferentSessionIDDoesNotDispatch() throws {
        server.overrides["tools/list"] = { request in
            let tool = ["name": "send", "inputSchema": ["type": "object"]] as [String: Any]
            return FakeMCPServer.json(FakeMCPServer.rpc(id: request.json["id"]!, result: ["tools": [tool]]),
                                      headers: ["Mcp-Session-Id": "unexpected-session"])
        }
        XCTAssertEqual(failureCode { try send(backend()) }, "unavailable")
        XCTAssertEqual(router.methods(), ["initialize", "notifications/initialized", "tools/list"])
    }

    func testSessionIsInitializedOncePerLeaseAndReusedAcrossRequests() throws {
        let http = backend()
        _ = try http.discover(timeout: 5, token: MCPCancellationToken())
        _ = try http.discover(timeout: 5, token: MCPCancellationToken())
        XCTAssertEqual(server.initializes, 1)
        XCTAssertEqual(router.methods(), ["initialize", "notifications/initialized", "tools/list", "tools/list"])
    }
    func testNegotiatedOlderVersionIsUsedOnLaterRequests() throws {
        server.version = "2025-03-26"
        _ = try backend().discover(timeout: 5, token: MCPCancellationToken())
        XCTAssertEqual(router.requests.last?.header("MCP-Protocol-Version"), "2025-03-26")
        XCTAssertEqual(router.requests[1].header("MCP-Protocol-Version"), "2025-03-26")
    }
    func testUnsupportedServerVersionStopsBeforeInitializedOrAnyTool() throws {
        server.version = "2024-11-05"
        XCTAssertNotNil(failureCode { try send(backend()) })
        XCTAssertEqual(router.methods(), ["initialize"])
    }
    func testStatelessServerGetsVersionHeaderButNoSessionHeader() throws {
        server.issueSessionID = false
        _ = try backend().discover(timeout: 5, token: MCPCancellationToken())
        XCTAssertNil(router.requests.last?.header("Mcp-Session-Id"))
        XCTAssertEqual(router.requests.last?.header("MCP-Protocol-Version"), "2025-06-18")
    }
    func testLeaseHeadersCannotChooseSessionOrVersion() throws {
        leases.headers = ["Authorization": "Bearer leased-secret", "mcp-session-id": "attacker", "MCP-PROTOCOL-VERSION": "1999-01-01"]
        _ = try backend().discover(timeout: 5, token: MCPCancellationToken())
        for request in router.requests.dropFirst() {
            XCTAssertEqual(request.header("Mcp-Session-Id"), "sess-1"); XCTAssertEqual(request.header("MCP-Protocol-Version"), "2025-06-18")
        }
        XCTAssertNil(router.requests[0].header("Mcp-Session-Id"))
    }
    func testInvalidSessionIDIsRefusedAndNothingElseIsSent() throws {
        for bad in ["has space", "tab\tid", String(repeating: "a", count: 513)] {
            router.reset(); let stub = FakeMCPServer(); stub.sessionPrefix = bad
            router.handler = { stub.handle($0) }
            XCTAssertNotNil(failureCode { _ = try backend().discover(timeout: 5, token: MCPCancellationToken()) }, bad)
            XCTAssertEqual(router.methods(), ["initialize"], bad)
        }
    }
    func testSessionIDIsRegisteredForRedaction() throws {
        let scrubber = SecretScrubber()
        _ = try backend(scrubber: scrubber).discover(timeout: 5, token: MCPCancellationToken())
        XCTAssertFalse(scrubber.text("echo sess-1 echo").contains("sess-1"))
    }
    func testInitializedNotificationRefusalFailsInsteadOfUsingHalfOpenSession() throws {
        server.overrides["notifications/initialized"] = { _ in StubReply(status: 400, headers: [:], chunks: []) }
        XCTAssertNotNil(failureCode { _ = try backend().discover(timeout: 5, token: MCPCancellationToken()) })
        XCTAssertEqual(router.methods(), ["initialize", "notifications/initialized"])
    }

    // MARK: responses: JSON and bounded SSE

    func testSSEResponseIgnoresServerMessagesAndEndsWithoutWaitingForStreamClose() throws {
        server.overrides["tools/list"] = { request in
            let id = String(decoding: try! JSONSerialization.data(withJSONObject: request.json["id"]!, options: [.fragmentsAllowed]), as: UTF8.self)
            let tool = "{\"jsonrpc\":\"2.0\",\"id\":\(id),\"result\":{\"tools\":[{\"name\":\"read\",\"inputSchema\":{\"type\":\"object\"}}]}}"
            // Comment, a server notification, an unrelated response id, CRLF line ends, a split chunk,
            // then the answer. The server never closes the stream afterwards.
            return FakeMCPServer.sse([
                ": keep-alive\r\n\r\n",
                "event: message\r\ndata: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/message\",\"params\":{}}\r\n\r\n",
                "data: {\"jsonrpc\":\"2.0\",\"id\":\"other\",\"result\":{}}\n\n",
                "id: 7\nevent: message\ndata: " + String(tool.prefix(30)),
                String(tool.dropFirst(30)) + "\n\n"
            ], keepOpen: true)
        }
        let started = Date()
        let tools = try backend().discover(timeout: 8, token: MCPCancellationToken())
        XCTAssertEqual(tools.map(\.name), ["read"])
        XCTAssertLessThan(Date().timeIntervalSince(started), 4, "must finish when the response event arrives, not at the deadline")
        XCTAssertGreaterThanOrEqual(router.stopped, 1, "the open stream task was cancelled")
        XCTAssertEqual(router.methods().filter { $0 == "tools/list" }.count, 1, "no retry")
    }
    func testSSEStreamClosedWithoutCompleteMatchingEventFails() throws {
        server.overrides["tools/call"] = { request in
            let id = request.json["id"] as! String
            // The matching response lacks its terminating blank line: not a complete event.
            return FakeMCPServer.sse(["data: {\"jsonrpc\":\"2.0\",\"id\":\"\(id)\",\"result\":{}}\n"])
        }
        XCTAssertEqual(failureCode { try send(backend()) }, "unavailable")
        XCTAssertEqual(router.methods().filter { $0 == "tools/call" }.count, 1)
    }
    func testSSEOverMaxBytesIsResourceExhaustedBeforeUnboundedBuffering() throws {
        server.overrides["tools/call"] = { _ in
            StubReply(headers: ["Content-Type": "text/event-stream"], chunks: (0..<4).map { _ in Data(repeating: UInt8(ascii: " "), count: 60_000) }, keepOpen: true)
        }
        XCTAssertEqual(failureCode { try send(backend()) }, "resource_exhausted")
    }
    func testJSONErrorAndUnsupportedContentTypeAreRefused() throws {
        server.overrides["tools/call"] = { request in
            FakeMCPServer.json(try! JSONSerialization.data(withJSONObject: ["jsonrpc": "2.0", "id": request.json["id"]!, "error": ["code": -32000, "message": "boom"]]))
        }
        XCTAssertEqual(failureCode { try send(backend()) }, "unavailable")
        server.overrides["tools/call"] = { _ in StubReply(headers: ["Content-Type": "text/html"], chunks: [Data("<html>".utf8)]) }
        XCTAssertEqual(failureCode { try send(backend()) }, "unavailable")
    }
    func testResponseWithWrongIDIsRejected() throws {
        server.overrides["tools/call"] = { _ in FakeMCPServer.json(FakeMCPServer.rpc(id: "not-mine", result: [String: Any]())) }
        XCTAssertEqual(failureCode { try send(backend()) }, "unavailable")
    }

    // MARK: no automatic mutation retry

    func testToolCallHTTPFailureIsSentExactlyOnce() throws {
        server.overrides["tools/call"] = { _ in StubReply(status: 500, headers: [:], chunks: [Data("secret-ish body".utf8)]) }
        XCTAssertEqual(failureCode { try send(backend()) }, "unavailable")
        XCTAssertEqual(router.methods().filter { $0 == "tools/call" }.count, 1)
        XCTAssertEqual(server.initializes, 1)
    }
    func testExpiredSessionOnToolCallIsNotReplayedAndNextCallStartsFreshSession() throws {
        let once = Once()
        server.overrides["tools/call"] = { _ in once.take() ? StubReply(status: 404, headers: [:], chunks: []) : nil }
        let http = backend()
        XCTAssertEqual(failureCode { try send(http) }, "unavailable")
        XCTAssertEqual(router.methods().filter { $0 == "tools/call" }.count, 1, "a tool call is never automatically replayed")
        XCTAssertNotEqual(http.accounts().0, .unreachable, "an ended session is not an outage")
        try send(http)
        XCTAssertEqual(server.initializes, 2, "explicit second call re-initializes")
        XCTAssertEqual(router.requests.last?.header("Mcp-Session-Id"), "sess-2")
    }
    func testExpiredSessionOnDiscoveryReinitializesOnceAndReplaysNewSession() throws {
        let once = Once()
        server.overrides["tools/list"] = { _ in once.take() ? StubReply(status: 404, headers: [:], chunks: []) : nil }
        XCTAssertEqual(try backend().discover(timeout: 5, token: MCPCancellationToken()).count, 1)
        XCTAssertEqual(router.methods(), ["initialize", "notifications/initialized", "tools/list",
                                          "initialize", "notifications/initialized", "tools/list"])
        XCTAssertEqual(router.requests.last?.header("Mcp-Session-Id"), "sess-2")
        XCTAssertNil(router.requests[3].header("Mcp-Session-Id"), "a fresh initialize carries no session id")
    }
    func testDiscoveryReinitializationIsBoundedToOneAttempt() throws {
        server.overrides["tools/list"] = { _ in StubReply(status: 404, headers: [:], chunks: []) }
        XCTAssertEqual(failureCode { _ = try backend().discover(timeout: 5, token: MCPCancellationToken()) }, "unavailable")
        XCTAssertEqual(router.methods().filter { $0 == "tools/list" }.count, 2)
    }
    func testRedirectIsNotFollowed() throws {
        server.overrides["tools/call"] = { _ in StubReply(status: 307, headers: ["Location": "https://evil.test/x"], chunks: []) }
        XCTAssertEqual(failureCode { try send(backend()) }, "unavailable")
        XCTAssertTrue(router.requests.allSatisfy { $0.url.host == "mcp.composio.test" })
    }

    // MARK: deadline and cancellation on the real transport

    func testStalledServerHitsOverallDeadlineWithSingleToolRequest() throws {
        server.overrides["tools/call"] = { _ in StubReply(hangBeforeResponse: true) }
        let started = Date()
        XCTAssertEqual(failureCode { try send(backend(), timeout: 1.5) }, "deadline_exceeded")
        XCTAssertLessThan(Date().timeIntervalSince(started), 5)
        XCTAssertEqual(router.methods().filter { $0 == "tools/call" }.count, 1)
    }
    func testRevokingCallerTokenCancelsStalledToolRequestPromptly() throws {
        server.overrides["tools/call"] = { _ in StubReply(hangBeforeResponse: true) }
        let token = MCPCancellationToken(), http = backend()
        _ = try http.discover(timeout: 5, token: MCPCancellationToken())
        DispatchQueue.global().asyncAfter(deadline: .now() + 0.6) { token.revoke() }
        let started = Date()
        XCTAssertEqual(failureCode { try send(http, timeout: 30, token: token) }, "cancelled")
        XCTAssertLessThan(Date().timeIntervalSince(started), 8)
        XCTAssertEqual(http.accounts().0, .connected, "cancellation is not unreachability")
    }
    func testStandaloneStopDuringStalledRequestCancelsItAndNextGenerationReinitializes() throws {
        server.overrides["tools/call"] = { _ in StubReply(hangBeforeResponse: true) }
        final class Box: @unchecked Sendable { var code: String? }
        let http = backend(), done = DispatchSemaphore(value: 0), box = Box(), caller = MCPCancellationToken()
        DispatchQueue.global().async {
            do { _ = try http.call(tool: "send", schemaSHA256: MCPPolicy.schemaDigest(#"{"type":"object"}"#), account: "work", argsJSON: "{}", timeout: 30, token: caller) } catch { box.code = (error as? MCPFailure)?.code }
            done.signal()
        }
        let waited = Date()
        while !router.methods().contains("tools/call"), Date().timeIntervalSince(waited) < 10 { Thread.sleep(forTimeInterval: 0.01) }
        http.stop()
        XCTAssertEqual(done.wait(timeout: .now() + 8), .success)
        XCTAssertEqual(box.code, "cancelled"); XCTAssertFalse(caller.isRevoked)
        server.overrides["tools/call"] = nil
        try send(http)
        XCTAssertEqual(server.initializes, 2, "stop dropped the MCP session with the lease")
        XCTAssertEqual(router.requests.last?.header("Mcp-Session-Id"), "sess-2")
    }
    func testRevokedTokenSendsNothingAtAll() throws {
        let token = MCPCancellationToken(); token.revoke()
        XCTAssertEqual(failureCode { try send(backend(), token: token) }, "cancelled")
        XCTAssertTrue(router.requests.isEmpty); XCTAssertEqual(leases.leases, 0)
    }
    func testHubPostStaysStrictAndCompatible() throws {
        let transport = BoundedMCPHTTP(protocolClasses: [StubURLProtocol.self])
        router.handler = { request in
            request.rpcMethod == "ok" ? StubReply(chunks: [Data("{\"fine\":1}".utf8)]) : StubReply(status: 503, headers: [:], chunks: [Data("no".utf8)])
        }
        let url = URL(string: "https://hub.test/lease")!
        let ok = try transport.post(url: url, headers: ["Authorization": "Bearer t"], body: Data("{\"method\":\"ok\"}".utf8), timeout: 5, maxBytes: 100, token: MCPCancellationToken())
        XCTAssertEqual(String(decoding: ok, as: UTF8.self), "{\"fine\":1}")
        XCTAssertThrowsError(try transport.post(url: url, headers: [:], body: Data("{\"method\":\"bad\"}".utf8), timeout: 5, maxBytes: 100, token: MCPCancellationToken())) {
            XCTAssertEqual(($0 as? MCPFailure)?.code, "unavailable")
        }
        XCTAssertThrowsError(try transport.post(url: url, headers: [:], body: Data("{\"method\":\"ok\"}".utf8), timeout: 5, maxBytes: 4, token: MCPCancellationToken())) {
            XCTAssertEqual(($0 as? MCPFailure)?.code, "resource_exhausted")
        }
        // exchange() sees the same refusal as a status instead of an error, and reads no body.
        let refused = try transport.exchange(url: url, headers: [:], body: Data("{\"method\":\"bad\"}".utf8), timeout: 5, maxBytes: 100, token: MCPCancellationToken(), onData: nil)
        XCTAssertEqual(refused.status, 503); XCTAssertTrue(refused.body.isEmpty)
    }

    // MARK: overall deadline and lease expiry (deterministic clock)

    func scripted(_ fake: FakeClock, ttl: UInt64 = 300, server custom: FakeMCPServer? = nil) -> (ComposioMCPBackend, ScriptedTransport, LeaseSource) {
        let transport = ScriptedTransport(server: custom ?? server)
        let source = LeaseSource(wall: { fake.clock.wall() }); source.ttl = ttl
        return (ComposioMCPBackend(id: "gmail", allowedHosts: ["mcp.composio.test"], provider: source, transport: transport,
                                   scrubber: SecretScrubber(), clock: fake.clock), transport, source)
    }
    func testOneDeadlineIsSharedByInitializeNotificationAndRequest() throws {
        let fake = FakeClock(); let (http, transport, _) = scripted(fake)
        transport.onMethod["initialize"] = { fake.advance(2) }
        transport.onMethod["notifications/initialized"] = { fake.advance(1.5) }
        transport.onMethod["tools/list"] = { fake.advance(1) }
        try send(http, timeout: 10)
        let seen = transport.timeouts
        XCTAssertEqual(seen.map(\.method), ["initialize", "notifications/initialized", "tools/list", "tools/call"])
        XCTAssertEqual(seen[0].timeout, 10, accuracy: 0.001)
        XCTAssertEqual(seen[1].timeout, 8, accuracy: 0.001)
        XCTAssertEqual(seen[2].timeout, 6.5, accuracy: 0.001)
        XCTAssertEqual(seen[3].timeout, 5.5, accuracy: 0.001, "call only gets what is left after verification")

    }
    func testDeadlineExhaustedDuringInitializeSendsNoToolRequest() throws {
        let fake = FakeClock(); let (http, transport, _) = scripted(fake)
        transport.onMethod["notifications/initialized"] = { fake.advance(6) }
        XCTAssertEqual(failureCode { try send(http, timeout: 5) }, "deadline_exceeded")
        XCTAssertEqual(transport.timeouts.map(\.method), ["initialize", "notifications/initialized"])
    }
    func testLeaseExpiryBoundsRequestBudget() throws {
        let fake = FakeClock(); let (http, transport, _) = scripted(fake, ttl: 30)
        try send(http, timeout: 100)
        XCTAssertEqual(transport.timeouts.last!.timeout, 30, accuracy: 0.001, "timeout may not outlive the lease")
    }
    func testLeaseExpiringDuringInitializeNeverSendsToolRequest() throws {
        let fake = FakeClock(); let (http, transport, _) = scripted(fake, ttl: 30)
        transport.onMethod["notifications/initialized"] = { fake.advance(31) }
        XCTAssertEqual(failureCode { try send(http, timeout: 100) }, "unavailable")
        XCTAssertEqual(transport.timeouts.map(\.method), ["initialize", "notifications/initialized"])
    }
    func testExpiredLeaseCausesFreshLeaseAndFreshSession() throws {
        let fake = FakeClock(); let (http, transport, source) = scripted(fake, ttl: 60)
        _ = try http.discover(timeout: 5, token: MCPCancellationToken())
        fake.advance(70)
        _ = try http.discover(timeout: 5, token: MCPCancellationToken())
        XCTAssertEqual(source.leases, 2); XCTAssertEqual(server.initializes, 2)
        XCTAssertEqual(transport.timeouts.map(\.method), ["initialize", "notifications/initialized", "tools/list", "initialize", "notifications/initialized", "tools/list"])
    }

    // MARK: SSE parser

    func testSSEParserRulesAcrossArbitraryByteChunking() throws {
        let stream = "\u{FEFF}: comment\r\nevent: message\r\ndata: one\r\ndata:two\r\n\r\nevent: custom\ndata: skipped\n\n" +
                     "data:  spaced\rdata\r\r:late\nid: 9\nretry: 5\ndata: tail\n\ndata: unterminated\n"
        for step in [1, 2, 3, 5, 1000] {
            var parser = MCPSSEParser(), events: [String] = []
            let bytes = Array(stream.utf8)
            var index = 0
            while index < bytes.count {
                let end = min(index + step, bytes.count)
                events += parser.feed(Data(bytes[index..<end])).map { String(decoding: $0, as: UTF8.self) }
                index = end
            }
            XCTAssertEqual(events, ["one\ntwo", " spaced\n", "tail"], "chunk size \(step)")
        }
    }
    func testScannerFindsOnlyMatchingResponseInBatchAndStream() throws {
        let scanner = MCPSSEResponseScanner(id: "A")
        XCTAssertFalse(scanner.feed(Data("data: {\"jsonrpc\":\"2.0\",\"id\":\"B\",\"result\":{}}\n\n".utf8)))
        XCTAssertFalse(scanner.feed(Data("data: {\"jsonrpc\":\"2.0\",\"id\":\"A\",\"method\":\"sampling/createMessage\"}\n\n".utf8)), "a server REQUEST with our id is not our response")
        XCTAssertTrue(scanner.feed(Data("data: [{\"jsonrpc\":\"2.0\",\"id\":\"A\",\"result\":{\"x\":1}}]\n\n".utf8)))
        XCTAssertNotNil(scanner.response)
    }
}
