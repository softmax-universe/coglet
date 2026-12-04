import Foundation
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif

public protocol MCPServerBackend: AnyObject, Sendable {
    var id: String { get }
    var kind: String { get }
    func accounts() -> (MCPConnectionStatus, [MCPAccount])
    /// `token` is the calling generation's revocable authority. Implementations MUST
    /// honour it at the concrete effect boundary (process spawn, request write,
    /// network resume) atomically with `stop`, not merely at entry.
    func discover(timeout: TimeInterval, token: MCPCancellationToken) throws -> [MCPDiscoveredTool]
    func call(tool: String, account: String?, argsJSON: String, timeout: TimeInterval, token: MCPCancellationToken) throws -> Data
    /// Must not block on IO or process reaping.
    func stop()
}

public final class LocalMCPBackend: MCPServerBackend, @unchecked Sendable {
    public let configuration: LocalServerConfiguration
    private let supervisor: LocalStdioSupervisor
    private let secrets: (any LocalSecretLeaseProvider)?
    private let scrubber: SecretScrubber
    private let lock = NSLock()
    private var status: MCPConnectionStatus = .unconfigured
    private var generation = MCPCancellationToken()
    public var id: String { configuration.id }
    public var kind: String { "local_stdio" }
    public init(configuration: LocalServerConfiguration, supervisor: LocalStdioSupervisor,
                secrets: (any LocalSecretLeaseProvider)? = nil, scrubber: SecretScrubber = SecretScrubber()) {
        self.configuration = configuration; self.supervisor = supervisor; self.secrets = secrets; self.scrubber = scrubber
    }
    private func request(method: String, params: Data, timeout: TimeInterval, token caller: MCPCancellationToken) throws -> Data {
        lock.lock(); let authority = generation; lock.unlock()
        let scope = try MCPLinkedCancellation([caller, authority])
        defer { scope.close() }
        let token = scope.token
        var config = configuration
        var allowed = timeout
        try token.check()
        if let secrets {
            let started = ProcessInfo.processInfo.systemUptime
            let lease = try secrets.lease(server: id, timeout: timeout, token: token)
            scrubber.register(Array(lease.environment.values))
            let now = Date().timeIntervalSince1970
            guard Double(lease.expiresUnixSeconds) > now, Double(lease.expiresUnixSeconds) <= now + 900 else {
                throw MCPFailure("permission_denied", "invalid local secret lease")
            }
            allowed = min(timeout - (ProcessInfo.processInfo.systemUptime - started), Double(lease.expiresUnixSeconds) - now)
            config.environment.merge(lease.environment) { _, leased in leased }
        }
        // Secret-bearing subprocesses never outlive their lease or this request;
        // the supervisor terminates it inside the same slot critical section, so a
        // concurrent request's fresh child can never be hit by this request's cleanup.
        return try supervisor.request(configuration: config, method: method, params: params, timeout: allowed,
                                      token: token, terminateAfter: secrets != nil)
    }
    public func accounts() -> (MCPConnectionStatus, [MCPAccount]) {
        lock.lock(); defer { lock.unlock() }; return (status, [])
    }
    public func discover(timeout: TimeInterval, token: MCPCancellationToken) throws -> [MCPDiscoveredTool] {
        do {
            let result = try request(method: "tools/list", params: Data("{}".utf8), timeout: timeout, token: token)
            let tools = try parseTools(result)
            lock.lock(); status = .connected; lock.unlock()
            return tools
        } catch {
            if !isCancellation(error) {
                lock.lock(); status = .unreachable; lock.unlock()
            }
            throw error
        }
    }
    public func call(tool: String, account: String?, argsJSON: String, timeout: TimeInterval, token: MCPCancellationToken) throws -> Data {
        // Never re-serialize argument numbers; JSONSerialization can round values.
        let name = try JSONSerialization.data(withJSONObject: tool, options: [.fragmentsAllowed])
        var params = Data("{\"name\":".utf8); params.append(name)
        params.append(Data(",\"arguments\":".utf8)); params.append(Data(argsJSON.utf8)); params.append(Data("}".utf8))
        return try request(method: "tools/call", params: params, timeout: timeout, token: token)
    }
    public func stop() {
        lock.lock()
        let old = generation; generation = MCPCancellationToken()
        // Also reap an idle child with no active request hook. Hold the backend
        // lock until it is unpublished so a successor cannot be mistaken for it.
        supervisor.stop(serverID: id)
        lock.unlock()
        old.revoke()
    }
}

func isCancellation(_ error: any Swift.Error) -> Bool {
    if let failure = error as? MCPFailure { return failure.code == "cancelled" }
    if let failure = error as? LocalStdioError { return failure.code == "stopped" }
    return false
}

func parseTools(_ result: Data) throws -> [MCPDiscoveredTool] {
    guard result.count <= 4 * 1024 * 1024,
          let object = try JSONSerialization.jsonObject(with: result) as? [String: Any],
          let list = object["tools"] as? [[String: Any]], list.count <= 4096,
          object["nextCursor"] == nil else { throw MCPFailure("resource_exhausted", "tool list incomplete or too large") }
    return try list.map { tool in
        guard let name = tool["name"] as? String, let schema = tool["inputSchema"] as? [String: Any] else {
            throw MCPFailure("unavailable", "invalid tool description")
        }
        let bytes = try JSONSerialization.data(withJSONObject: schema, options: [.sortedKeys, .withoutEscapingSlashes])
        return .init(name: name, schemaJSON: String(decoding: bytes, as: UTF8.self))
    }
}

/// The lease endpoint is a hub-owned adapter service, not a guest API. It returns
/// only a short-lived MCP session and non-secret account metadata. OAuth refresh
/// tokens never leave Composio. Token material is registered before ANY use.
public struct ComposioLease: Decodable, Sendable {
    public let endpoint: URL
    public let headers: [String: String]
    public let expiresUnixSeconds: UInt64
    public let accounts: [MCPAccount]
    public let secrets: [String]
    public let selectedAccount: String?
    public init(endpoint: URL, headers: [String: String], expiresUnixSeconds: UInt64, accounts: [MCPAccount], secrets: [String], selectedAccount: String? = nil) {
        self.endpoint = endpoint; self.headers = headers; self.expiresUnixSeconds = expiresUnixSeconds
        self.accounts = accounts; self.secrets = secrets; self.selectedAccount = selectedAccount
    }
}
public protocol ComposioLeaseProvider: Sendable {
    func lease(server: String, account: String?, timeout: TimeInterval, token: MCPCancellationToken) throws -> ComposioLease?
}
public protocol MCPHTTPTransport: Sendable {
    /// The request is admitted (task resumed) atomically against `token`; revoking
    /// the token cancels it without waiting for the network. Non-2xx is an error.
    func post(url: URL, headers: [String: String], body: Data, timeout: TimeInterval, maxBytes: Int, token: MCPCancellationToken) throws -> Data
    /// Streamable-HTTP exchange: returns status, selected headers (lowercased names)
    /// and the bounded body for ANY status, without following redirects or retrying.
    /// `timeout` is the overall deadline. `onData` receives body chunks as they arrive
    /// when the response is `text/event-stream`; returning true ends the stream
    /// early (the response was found), which completes the exchange successfully.
    func exchange(url: URL, headers: [String: String], body: Data, timeout: TimeInterval, maxBytes: Int, token: MCPCancellationToken,
                  onData: (@Sendable (Data) -> Bool)?) throws -> MCPHTTPResponse
    func cancel()
}

public extension MCPHTTPTransport {
    /// Compatibility for transports that only implement `post` (hub clients, test
    /// doubles): no status or headers are observable, an empty body means 202.
    func exchange(url: URL, headers: [String: String], body: Data, timeout: TimeInterval, maxBytes: Int, token: MCPCancellationToken,
                  onData: (@Sendable (Data) -> Bool)?) throws -> MCPHTTPResponse {
        let data = try post(url: url, headers: headers, body: body, timeout: timeout, maxBytes: maxBytes, token: token)
        _ = onData?(data)
        return MCPHTTPResponse(status: data.isEmpty ? 202 : 200, headers: [:], body: data)
    }
}

public struct MCPHTTPResponse: Sendable {
    public let status: Int
    /// Lowercased names; only `content-type`, `mcp-session-id`, `mcp-protocol-version` are kept.
    public let headers: [String: String]
    public let body: Data
    public init(status: Int, headers: [String: String], body: Data) { self.status = status; self.headers = headers; self.body = body }
}

/// No redirects, cookies, cache, ambient credentials, or HTTP downgrade. Bounds
/// are enforced while streaming, before a server can allocate an unbounded body.
public final class BoundedMCPHTTP: NSObject, MCPHTTPTransport, URLSessionDataDelegate, @unchecked Sendable {
    private static let keptHeaders: Set<String> = ["content-type", "mcp-session-id", "mcp-protocol-version"]
    private final class Transfer: @unchecked Sendable {
        let semaphore = DispatchSemaphore(value: 0)
        let limit: Int
        /// Strict transfers (hub `post`) treat non-2xx as failure; exchanges report it.
        let strict: Bool
        let onData: (@Sendable (Data) -> Bool)?
        var bytes = Data()
        var error: Error?
        var status = 0
        var headers: [String: String] = [:]
        var streaming = false
        /// Set when WE ended the task (early SSE completion or refused status), so the
        /// resulting cancellation error is not a transport failure.
        var finished = false
        init(_ limit: Int, strict: Bool, onData: (@Sendable (Data) -> Bool)?) { self.limit = limit; self.strict = strict; self.onData = onData }
    }
    private let lock = NSLock()
    private var active: [Int: Transfer] = [:]
    private var session: URLSession!
    public override init() { super.init(); build(protocolClasses: nil) }
    /// Test seam: route requests through URLProtocol stubs while keeping every
    /// other production behaviour (delegate bounds, redirects, admission) real.
    init(protocolClasses: [AnyClass]) { super.init(); build(protocolClasses: protocolClasses) }
    private func build(protocolClasses: [AnyClass]?) {
        let config = URLSessionConfiguration.ephemeral
        config.httpCookieStorage = nil; config.urlCache = nil; config.urlCredentialStorage = nil
        if let protocolClasses { config.protocolClasses = protocolClasses }
        session = URLSession(configuration: config, delegate: self, delegateQueue: nil)
    }
    public func post(url: URL, headers: [String: String], body: Data, timeout: TimeInterval, maxBytes: Int, token: MCPCancellationToken) throws -> Data {
        try perform(url: url, headers: headers, body: body, timeout: timeout, maxBytes: maxBytes, token: token, strict: true, onData: nil).body
    }
    public func exchange(url: URL, headers: [String: String], body: Data, timeout: TimeInterval, maxBytes: Int, token: MCPCancellationToken,
                         onData: (@Sendable (Data) -> Bool)?) throws -> MCPHTTPResponse {
        try perform(url: url, headers: headers, body: body, timeout: timeout, maxBytes: maxBytes, token: token, strict: false, onData: onData)
    }
    private func perform(url: URL, headers: [String: String], body: Data, timeout: TimeInterval, maxBytes: Int, token: MCPCancellationToken,
                         strict: Bool, onData: (@Sendable (Data) -> Bool)?) throws -> MCPHTTPResponse {
        guard url.scheme == "https", url.user == nil, url.password == nil, url.fragment == nil,
              timeout > 0, maxBytes > 0 else { throw MCPFailure("permission_denied", "HTTPS required") }
        var request = URLRequest(url: url, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: timeout)
        request.httpMethod = "POST"; request.httpBody = body
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.setValue("application/json, text/event-stream", forHTTPHeaderField: "Accept")
        for (key, value) in headers {
            guard !key.contains("\r"), !key.contains("\n"), !value.contains("\r"), !value.contains("\n") else { throw MCPFailure("unavailable") }
            request.setValue(value, forHTTPHeaderField: key)
        }
        let transfer = Transfer(maxBytes, strict: strict, onData: onData)
        let task = session.dataTask(with: request)
        lock.lock(); active[task.taskIdentifier] = transfer; lock.unlock()
        // `resume()` is the effect: it runs only if the token is live, and the cancel
        // hook is registered in the same critical section `revoke()` takes.
        let admitted: MCPCancellationToken.Registration
        do {
            admitted = try token.admit { task.resume(); return ((), { task.cancel() }) }.registration
        } catch {
            lock.lock(); active.removeValue(forKey: task.taskIdentifier); lock.unlock()
            throw error
        }
        defer { admitted.release() }
        if transfer.semaphore.wait(timeout: .now() + timeout) == .timedOut {
            lock.lock(); active.removeValue(forKey: task.taskIdentifier); lock.unlock()
            task.cancel()
            throw MCPFailure("deadline_exceeded")
        }
        lock.lock(); active.removeValue(forKey: task.taskIdentifier)
        let bytes = transfer.bytes; let error = transfer.error; let status = transfer.status; let kept = transfer.headers
        lock.unlock()
        if token.isRevoked { throw MCPFailure("cancelled") }
        if let error { throw error }
        return MCPHTTPResponse(status: status, headers: kept, body: bytes)
    }
    public func cancel() { session.getAllTasks { tasks in tasks.forEach { $0.cancel() } } }
    public func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse, newRequest request: URLRequest, completionHandler: @escaping (URLRequest?) -> Void) { completionHandler(nil) }
    public func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive response: URLResponse, completionHandler: @escaping (URLSession.ResponseDisposition) -> Void) {
        lock.lock()
        guard let transfer = active[dataTask.taskIdentifier], let http = response as? HTTPURLResponse else {
            lock.unlock(); completionHandler(.cancel); return
        }
        transfer.status = http.statusCode
        for (name, value) in http.allHeaderFields {
            let key = String(describing: name).lowercased()
            if Self.keptHeaders.contains(key) { transfer.headers[key] = String(describing: value) }
        }
        transfer.streaming = (transfer.headers["content-type"] ?? "").lowercased().hasPrefix("text/event-stream")
        let ok = (200...299).contains(http.statusCode)
        if !ok {
            // Error bodies are never read: they are unbounded attacker/provider text.
            if transfer.strict { transfer.error = MCPFailure("unavailable", "MCP HTTP refused") }
            else { transfer.finished = true; transfer.semaphore.signal() }
            lock.unlock(); completionHandler(.cancel); return
        }
        if response.expectedContentLength > Int64(transfer.limit) {
            transfer.error = MCPFailure("resource_exhausted")
            lock.unlock(); completionHandler(.cancel); return
        }
        lock.unlock()
        completionHandler(.allow)
    }
    public func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive data: Data) {
        lock.lock(); defer { lock.unlock() }
        guard let transfer = active[dataTask.taskIdentifier], !transfer.finished else { dataTask.cancel(); return }
        guard data.count <= transfer.limit - transfer.bytes.count else {
            transfer.error = MCPFailure("resource_exhausted"); dataTask.cancel(); return
        }
        transfer.bytes.append(data)
        if transfer.streaming, let onData = transfer.onData, onData(data) {
            transfer.finished = true; transfer.semaphore.signal(); dataTask.cancel()
        }
    }
    public func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: Error?) {
        lock.lock(); defer { lock.unlock() }
        guard let transfer = active[task.taskIdentifier] else { return }
        if transfer.finished { return }
        if transfer.error == nil, let error {
            let native = error as NSError
            transfer.error = native.domain == NSURLErrorDomain && native.code == NSURLErrorTimedOut
                ? MCPFailure("deadline_exceeded") : MCPFailure("unavailable", "MCP transport failed")
        }
        transfer.semaphore.signal()
    }
}

/// Concrete hub lease client. Authentication is supplied by the host keychain,
/// never CLI arguments, environment, adapter wire, or the guest's config.
public struct HubComposioLeaseProvider: ComposioLeaseProvider, Sendable {
    public let endpoint: URL
    public let transport: any MCPHTTPTransport
    public let authentication: @Sendable () throws -> String
    public let scrubber: SecretScrubber
    public init(endpoint: URL, transport: any MCPHTTPTransport, scrubber: SecretScrubber, authentication: @escaping @Sendable () throws -> String) {
        self.endpoint = endpoint; self.transport = transport; self.scrubber = scrubber; self.authentication = authentication
    }
    public func lease(server: String, account: String?, timeout: TimeInterval, token cancellation: MCPCancellationToken) throws -> ComposioLease? {
        let token = try admitAuthentication(authentication, token: cancellation, scrubber: scrubber)
        var request = ["adapter": "SoftmaxMCPHost", "server": server]
        if let account { request["account"] = account }
        let body = try JSONSerialization.data(withJSONObject: request)
        let data = try transport.post(url: endpoint, headers: ["Authorization": "Bearer " + token], body: body, timeout: timeout, maxBytes: 65_536, token: cancellation)
        // Decode directly; never surface decoder errors containing raw material.
        guard let lease = try? JSONDecoder().decode(ComposioLease.self, from: data) else { throw MCPFailure("unavailable", "invalid lease response") }
        scrubber.register(lease.secrets + Array(lease.headers.values))
        return lease
    }
}

public final class ComposioMCPBackend: MCPServerBackend, @unchecked Sendable {
    public let id: String
    public let kind = "composio"
    private let allowedHosts: Set<String>
    private let provider: any ComposioLeaseProvider
    private let transport: any MCPHTTPTransport
    private let scrubber: SecretScrubber
    private let clock: MCPClock
    private let lock = NSLock()
    /// Credential-bearing session. Dropped by `stop`; never outlives its generation.
    private var cached: ComposioLease?
    /// Identifies `cached`; the MCP session below is valid only for the same serial.
    private var leaseSerial: UInt64 = 0
    /// Negotiated MCP session (id, protocol version) bound to `cached`. Dropped with it.
    private var established: (serial: UInt64, context: MCPSessionContext)?
    /// Non-secret account metadata from the last accepted lease. An intentional
    /// `stop` is not an outage, so it keeps this and `status` as last observed.
    private var metadata: (accounts: [MCPAccount], expiresUnixSeconds: UInt64)?
    /// Bumped by `stop`; a lease or failure that began before it must not write back.
    private var epoch: UInt64 = 0
    private var generation = MCPCancellationToken()
    private var status: MCPConnectionStatus = .unconfigured
    public init(id: String, allowedHosts: Set<String>, provider: any ComposioLeaseProvider, transport: any MCPHTTPTransport,
                scrubber: SecretScrubber, clock: MCPClock = .system) {
        self.id = id; self.allowedHosts = allowedHosts; self.provider = provider; self.transport = transport; self.scrubber = scrubber; self.clock = clock
    }
    public func accounts() -> (MCPConnectionStatus, [MCPAccount]) {
        lock.lock(); defer { lock.unlock() }
        let actual = metadata.map { $0.expiresUnixSeconds <= UInt64(clock.wall().timeIntervalSince1970) ? MCPConnectionStatus.unreachable : status } ?? status
        return (actual, metadata?.accounts ?? [])
    }
    /// Record a genuine failure, unless the generation was stopped or revoked meanwhile:
    /// failures caused by an intentional stop are cancellation, not unreachability.
    private func noteFailure(_ error: any Swift.Error, token: MCPCancellationToken, epoch started: UInt64) {
        guard !isCancellation(error) else { return }
        lock.lock(); defer { lock.unlock() }
        guard !token.isRevoked, epoch == started else { return }
        status = .unreachable
    }
    private func session(account: String?, timeout: TimeInterval, token: MCPCancellationToken) throws -> (lease: ComposioLease, serial: UInt64) {
        try token.check()
        lock.lock(); let previous = cached; let started = epoch; let serial = leaseSerial; lock.unlock()
        let now = UInt64(clock.wall().timeIntervalSince1970)
        if let previous, previous.selectedAccount.map({ Array($0.utf8) }) == account.map({ Array($0.utf8) }), previous.expiresUnixSeconds > now + 5 { return (previous, serial) }
        do {
            guard let next = try provider.lease(server: id, account: account, timeout: timeout, token: token) else {
                lock.lock()
                guard !token.isRevoked, epoch == started else { lock.unlock(); throw MCPFailure("cancelled") }
                cached = nil; established = nil; metadata = nil; status = .unconfigured
                lock.unlock()
                throw MCPFailure("unavailable", "account unconfigured")
            }
            scrubber.register(next.secrets + Array(next.headers.values))
            guard next.selectedAccount.map({ Array($0.utf8) }) == account.map({ Array($0.utf8) }), next.endpoint.scheme == "https", let host = next.endpoint.host, allowedHosts.contains(host),
                  next.endpoint.user == nil, next.endpoint.password == nil, next.endpoint.fragment == nil,
                  next.expiresUnixSeconds > now, next.expiresUnixSeconds <= now + 900,
                  next.accounts.count <= 16, Set(next.accounts.map(\.id)).count == next.accounts.count,
                  next.accounts.allSatisfy({ !$0.id.isEmpty && $0.id.utf8.count <= 128 && $0.label.utf8.count <= 128 }) else {
                throw MCPFailure("permission_denied", "invalid session lease")
            }
            // A generation stopped while the lease was in flight must not repopulate the cache.
            lock.lock(); defer { lock.unlock() }
            guard !token.isRevoked, epoch == started else { throw MCPFailure("cancelled") }
            cached = next; leaseSerial &+= 1; established = nil
            metadata = (next.accounts, next.expiresUnixSeconds)
            return (next, leaseSerial)
        } catch {
            if (error as? MCPFailure)?.message != "account unconfigured" { noteFailure(error, token: token, epoch: started) }
            throw error
        }
    }
    /// Initialize once per lease. Racing initializers each hold a distinct server session;
    /// the first stored wins and the loser's request simply uses its own context.
    private func context(lease: ComposioLease, serial: UInt64, epoch started: UInt64, client: MCPStreamableClient,
                         budget: () throws -> TimeInterval, token: MCPCancellationToken) throws -> MCPSessionContext {
        lock.lock(); let existing = established; lock.unlock()
        if let existing, existing.serial == serial { return existing.context }
        let fresh = try client.initialize(lease: lease, budget: budget, token: token)
        lock.lock(); defer { lock.unlock() }
        guard !token.isRevoked, epoch == started else { throw MCPFailure("cancelled") }
        if let existing = established, existing.serial == serial { return existing.context }
        if leaseSerial == serial { established = (serial, fresh) }
        return fresh
    }
    private func forget(serial: UInt64) {
        lock.lock(); if established?.serial == serial { established = nil }; lock.unlock()
    }
    private func rpc(method: String, params: Data, account: String? = nil, timeout: TimeInterval, maxBytes: Int,
                     retryExpiredSession: Bool = false, token caller: MCPCancellationToken) throws -> Data {
        lock.lock(); let started = epoch; let authority = generation; lock.unlock()
        let scope = try MCPLinkedCancellation([caller, authority])
        defer { scope.close() }
        let token = scope.token
        // ONE deadline covers lease, initialize, notification and the request itself; the
        // lease expiry also bounds it. Each stage gets only what is left.
        let deadline = clock.uptime() + timeout
        let (lease, serial) = try session(account: account, timeout: timeout, token: token)
        let budget: () throws -> TimeInterval = { [clock] in
            let left = deadline - clock.uptime()
            guard left > 0 else { throw MCPFailure("deadline_exceeded") }
            let leaseLeft = Double(lease.expiresUnixSeconds) - clock.wall().timeIntervalSince1970
            guard leaseLeft > 0 else { throw MCPFailure("unavailable", "session lease expired") }
            return min(left, leaseLeft)
        }
        let client = MCPStreamableClient(transport: transport, scrubber: scrubber)
        do {
            var attempts = 0
            while true {
                do {
                    let session = try context(lease: lease, serial: serial, epoch: started, client: client, budget: budget, token: token)
                    let result = try client.request(lease: lease, session: session, method: method, params: params,
                                                    timeout: try budget(), maxBytes: maxBytes, token: token)
                    lock.lock()
                    guard !token.isRevoked, epoch == started else { lock.unlock(); throw MCPFailure("cancelled") }
                    status = .connected
                    lock.unlock()
                    return result
                } catch is MCPSessionExpired {
                    // The server ended the session; the request did not run under it. Only an
                    // idempotent read may start a fresh session automatically. A tool call is
                    // never replayed: the caller decides.
                    forget(serial: serial)
                    attempts += 1
                    guard retryExpiredSession, attempts == 1 else { throw MCPFailure("unavailable", "MCP session expired") }
                }
            }
        } catch {
            if (error as? MCPFailure)?.message != "MCP session expired" { noteFailure(error, token: token, epoch: started) }
            throw error
        }
    }
    public func discover(timeout: TimeInterval, token: MCPCancellationToken) throws -> [MCPDiscoveredTool] {
        try parseTools(rpc(method: "tools/list", params: Data("{}".utf8), timeout: timeout, maxBytes: 4 * 1024 * 1024, retryExpiredSession: true, token: token))
    }
    public func call(tool: String, account: String?, argsJSON: String, timeout: TimeInterval, token: MCPCancellationToken) throws -> Data {
        let encoded = try JSONSerialization.data(withJSONObject: tool, options: [.fragmentsAllowed])
        var params = Data("{\"name\":".utf8); params.append(encoded); params.append(Data(",\"arguments\":".utf8)); params.append(Data(argsJSON.utf8))
        params.append(Data("}".utf8))
        return try rpc(method: "tools/call", params: params, account: account, timeout: timeout, maxBytes: 131_072, token: token)
    }
    /// Intentional stop: drop the credential-bearing lease and MCP session and invalidate
    /// in-flight work, but do not claim an outage. `status` and account metadata stay as
    /// last observed. No DELETE is sent: stop must not do network IO, and the session
    /// dies with its lease (at most 900 seconds).
    public func stop() {
        lock.lock()
        epoch &+= 1; cached = nil; established = nil
        let old = generation; generation = MCPCancellationToken()
        lock.unlock()
        // Revocation reaches actual URLSession task admission/resume, including
        // work paused before post(). Cancelling a task snapshot is insufficient.
        // Do not cancel the transport globally: it may already own a successor.
        old.revoke()
    }
}
