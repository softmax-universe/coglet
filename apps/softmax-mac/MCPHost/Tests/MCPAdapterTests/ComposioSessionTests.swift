import XCTest
import Foundation
@testable import MCPHostCore

final class ComposioSessionTests: MCPHostTestCase {
    final class Provider: ComposioLeaseProvider, @unchecked Sendable {
        let lock = NSLock(); var fail = false; var requests: [String?] = []; var expired = false
        /// Runs while a lease is in flight (e.g. to stop the backend mid-lease).
        var onLease: (@Sendable () -> Void)?
        func lease(server: String, account: String?, timeout: TimeInterval, token: MCPCancellationToken) throws -> ComposioLease? {
            lock.lock(); requests.append(account); let hook = onLease; lock.unlock()
            hook?()
            lock.lock(); defer { lock.unlock() }
            if fail { throw MCPFailure("unavailable") }
            return ComposioLease(endpoint: URL(string: "https://mcp.composio.test/session")!, headers: ["Authorization": "Bearer leased-secret"],
                expiresUnixSeconds: UInt64(Date().timeIntervalSince1970) + (expired ? 901 : 300),
                accounts: [.init(id: "work", label: "Work")], secrets: ["leased-secret"], selectedAccount: account)
        }
    }
    final class HTTP: MCPHTTPTransport, @unchecked Sendable {
        let lock = NSLock(); var calls: [Data] = []; var fail = false; var cancels = 0
        /// Runs just before a request is evaluated (e.g. to stop the backend mid-request).
        var onPost: (@Sendable () -> Void)?
        func post(url: URL, headers: [String: String], body: Data, timeout: TimeInterval, maxBytes: Int, token: MCPCancellationToken) throws -> Data {
            try token.check()
            lock.lock(); let hook = onPost; lock.unlock()
            hook?()
            let admitted = try token.admit { () throws -> (value: Data, cancel: @Sendable () -> Void) in
                lock.lock(); defer { lock.unlock() }
                if fail { throw MCPFailure("unavailable") }
                calls.append(body)
                let request = try JSONSerialization.jsonObject(with: body) as! [String: Any]
                let method = request["method"] as? String
                // Streamable HTTP lifecycle: notifications are acknowledged with an empty (202) body.
                if method == "notifications/initialized" { return (Data(), {}) }
                let result: [String: Any]
                switch method {
                case "initialize": result = ["protocolVersion": "2025-06-18", "capabilities": [String: Any](), "serverInfo": ["name": "mock", "version": "1"]]
                case "tools/list": result = ["tools": [["name": "read", "inputSchema": ["type": "object"]]]]
                default: result = ["content": [["text": "leased-secret"]]]
                }
                return (try JSONSerialization.data(withJSONObject: ["jsonrpc": "2.0", "id": request["id"]!, "result": result]), {})
            }
            admitted.registration.release()
            return admitted.value
        }
        func cancel() { lock.lock(); cancels += 1; lock.unlock() }
        /// Bodies of tool-level requests only (excludes initialize/initialized lifecycle traffic).
        var toolCalls: [Data] {
            lock.lock(); defer { lock.unlock() }
            return calls.filter { ((try? JSONSerialization.jsonObject(with: $0) as? [String: Any])?["method"] as? String)?.hasPrefix("tools/") == true }
        }
        var methods: [String] {
            lock.lock(); defer { lock.unlock() }
            return calls.map { (try? JSONSerialization.jsonObject(with: $0) as? [String: Any])?["method"] as? String ?? "?" }
        }
    }
    /// Counts invocations and records any that happen after revocation completed.
    final class Gate: @unchecked Sendable {
        let lock = NSLock(); var calls = 0; var afterRevoke = 0; var revoked = false
        func entered() -> String { lock.lock(); defer { lock.unlock() }; calls += 1; if revoked { afterRevoke += 1 }; return "hub-token" }
        func markRevoked() { lock.lock(); revoked = true; lock.unlock() }
        var snapshot: (calls: Int, afterRevoke: Int) { lock.lock(); defer { lock.unlock() }; return (calls, afterRevoke) }
    }
    /// Accepts any request and returns a well-formed lease of the requested kind.
    final class HubHTTP: MCPHTTPTransport, @unchecked Sendable {
        let lock = NSLock(); var posts = 0; var authorizations: [String] = []
        func post(url: URL, headers: [String: String], body: Data, timeout: TimeInterval, maxBytes: Int, token: MCPCancellationToken) throws -> Data {
            try token.check()
            lock.lock(); posts += 1; authorizations.append(headers["Authorization"] ?? ""); lock.unlock()
            let expires = UInt64(Date().timeIntervalSince1970) + 300
            if String(decoding: body, as: UTF8.self).contains("local_stdio") {
                return try JSONEncoder().encode(LocalSecretLease(environment: ["API_KEY": "local-secret"], expiresUnixSeconds: expires))
            }
            return Data("{\"endpoint\":\"https://mcp.composio.test/s\",\"headers\":{},\"expiresUnixSeconds\":\(expires),\"accounts\":[],\"secrets\":[]}".utf8)
        }
        func cancel() {}
    }
    func make(_ provider: Provider, _ http: HTTP, _ scrubber: SecretScrubber = SecretScrubber()) -> ComposioMCPBackend {
        .init(id: "gmail", allowedHosts: ["mcp.composio.test"], provider: provider, transport: http, scrubber: scrubber)
    }
    func testHonestConnectedUnreachableAndUnconfiguredMetadata() throws {
        let provider = Provider(), http = HTTP(), backend = make(provider, http)
        XCTAssertEqual(backend.accounts().0, .unconfigured)
        XCTAssertEqual(try backend.discover(timeout: 1, token: MCPCancellationToken()).count, 1)
        XCTAssertEqual(http.methods, ["initialize", "notifications/initialized", "tools/list"])
        XCTAssertEqual(backend.accounts().0, .connected)
        http.fail = true
        XCTAssertThrowsError(try backend.discover(timeout: 1, token: MCPCancellationToken()))
        XCTAssertEqual(backend.accounts().0, .unreachable)
        XCTAssertEqual(backend.accounts().1.first?.id, "work")
    }
    func testSelectedAccountGetsDistinctVaultScopedSessionAndSecretsAreRegistered() throws {
        let provider = Provider(), http = HTTP(), scrubber = SecretScrubber(), backend = make(provider, http, scrubber)
        _ = try backend.discover(timeout: 1, token: MCPCancellationToken())
        let result = try backend.call(tool: "read", schemaSHA256: MCPPolicy.schemaDigest(#"{"type":"object"}"#), account: "work", argsJSON: "{}", timeout: 1, token: MCPCancellationToken())
        XCTAssertEqual(provider.requests.count, 2); XCTAssertEqual(provider.requests.last!, "work")
        XCTAssertFalse(String(decoding: try scrubber.jsonData(result), as: UTF8.self).contains("leased-secret"))
        // Account scoping is a vault/session property, never an invented MCP
        // argument that an upstream provider might silently ignore.
        let last = try JSONSerialization.jsonObject(with: http.toolCalls.last!) as! [String: Any]
        XCTAssertEqual(last["method"] as? String, "tools/call")
        XCTAssertNil((last["params"] as? [String: Any])?["_meta"])
    }
    func testLongLivedSessionAndForeignEndpointAreRefusedBeforeHTTP() throws {
        let provider = Provider(), http = HTTP(); provider.expired = true
        XCTAssertThrowsError(try make(provider, http).discover(timeout: 1, token: MCPCancellationToken()))
        XCTAssertTrue(http.calls.isEmpty)
        provider.expired = false
        let backend = ComposioMCPBackend(id: "gmail", allowedHosts: ["different.test"], provider: provider, transport: http, scrubber: SecretScrubber())
        XCTAssertThrowsError(try backend.discover(timeout: 1, token: MCPCancellationToken())); XCTAssertTrue(http.calls.isEmpty)
    }
    func testHTTPSOnlyTransportRejectsLoopbackWithoutNetwork() throws {
        let transport = BoundedMCPHTTP()
        XCTAssertThrowsError(try transport.post(url: URL(string: "http://127.0.0.1:1")!, headers: [:], body: Data(), timeout: 0.1, maxBytes: 100, token: MCPCancellationToken())) { error in
            XCTAssertEqual((error as? MCPFailure)?.code, "permission_denied")
        }
    }
    func testRevokedTokenReachesProviderAndTransportBeforeAnyEffect() throws {
        let provider = Provider(), http = HTTP(), backend = make(provider, http)
        let token = MCPCancellationToken(); token.revoke()
        XCTAssertThrowsError(try backend.discover(timeout: 1, token: token)) { XCTAssertEqual(($0 as? MCPFailure)?.code, "cancelled") }
        XCTAssertThrowsError(try backend.call(tool: "read", schemaSHA256: MCPPolicy.schemaDigest(#"{"type":"object"}"#), account: "work", argsJSON: "{}", timeout: 1, token: token))
        XCTAssertTrue(provider.requests.isEmpty); XCTAssertTrue(http.calls.isEmpty)
        _ = try backend.discover(timeout: 1, token: MCPCancellationToken())
        XCTAssertEqual(backend.accounts().0, .connected)
        XCTAssertThrowsError(try backend.discover(timeout: 1, token: token))
        XCTAssertEqual(backend.accounts().0, .connected, "cancellation must not report unreachable")
    }
    func testRealTransportNeverResumesRevokedTask() throws {
        // https URL that would need a network round trip; a revoked token must refuse before resume.
        let token = MCPCancellationToken(); token.revoke()
        let started = Date()
        XCTAssertThrowsError(try BoundedMCPHTTP().post(url: URL(string: "https://127.0.0.1:9/x")!, headers: [:], body: Data(), timeout: 5, maxBytes: 100, token: token)) {
            XCTAssertEqual(($0 as? MCPFailure)?.code, "cancelled")
        }
        XCTAssertLessThan(Date().timeIntervalSince(started), 1)
    }
    func testRealTransportCancelsInFlightTaskWhenTokenRevoked() throws {
        let token = MCPCancellationToken()
        DispatchQueue.global().asyncAfter(deadline: .now() + 0.2) { token.revoke() }
        let started = Date()
        var failure: Error?
        do { _ = try BoundedMCPHTTP().post(url: URL(string: "https://10.255.255.1/x")!, headers: [:], body: Data(), timeout: 20, maxBytes: 100, token: token) } catch { failure = error }
        let elapsed = Date().timeIntervalSince(started)
        if elapsed < 0.19 { throw XCTSkip("sandbox rejected the connection before revocation") }
        XCTAssertEqual((failure as? MCPFailure)?.code, "cancelled")
        XCTAssertLessThan(elapsed, 3, "revocation must cancel the task, not wait for the timeout")
    }

    // MARK: stop semantics

    func testIntentionalStopKeepsHonestMetadataButDropsLease() throws {
        let provider = Provider(), http = HTTP(), backend = make(provider, http)
        _ = try backend.discover(timeout: 1, token: MCPCancellationToken())
        XCTAssertEqual(backend.accounts().0, .connected)
        backend.stop()
        XCTAssertEqual(http.cancels, 0, "generation cancellation must not cancel a successor's transport tasks")
        XCTAssertEqual(backend.accounts().0, .connected, "stop is not an outage")
        XCTAssertEqual(backend.accounts().1.map(\.id), ["work"], "connected account metadata survives stop")
        // The credential-bearing lease is gone: the next generation must lease again.
        _ = try backend.discover(timeout: 1, token: MCPCancellationToken())
        XCTAssertEqual(provider.requests.count, 2)
        XCTAssertEqual(backend.accounts().0, .connected)
    }
    func testStandaloneStopBeforeTransportAdmissionRefusesEffectWithLiveCaller() throws {
        let provider = Provider(), http = HTTP(), backend = make(provider, http)
        _ = try backend.discover(timeout: 1, token: MCPCancellationToken())
        let before = http.calls.count, toolsBefore = http.toolCalls.count
        let caller = MCPCancellationToken()
        http.onPost = { backend.stop() }
        XCTAssertThrowsError(try backend.call(tool: "send", schemaSHA256: MCPPolicy.schemaDigest(#"{"type":"object"}"#), account: "work", argsJSON: "{}", timeout: 1, token: caller)) {
            XCTAssertEqual(($0 as? MCPFailure)?.code, "cancelled")
        }
        XCTAssertFalse(caller.isRevoked, "the backend must own authority independently of its caller")
        XCTAssertEqual(http.calls.count, before, "no HTTP effect after standalone stop returns")
        http.onPost = nil
        _ = try backend.discover(timeout: 1, token: caller)
        XCTAssertEqual(http.toolCalls.count, toolsBefore + 1, "fresh backend generation remains usable")
        XCTAssertEqual(http.methods.suffix(3), ["initialize", "notifications/initialized", "tools/list"], "stop dropped the MCP session")
    }

    func testLinkedCancellationReachesEachEffectHookWithoutCancellingSuccessor() throws {
        let caller = MCPCancellationToken(), first = MCPCancellationToken(), next = MCPCancellationToken()
        let oldScope = try MCPLinkedCancellation([caller, first])
        let nextScope = try MCPLinkedCancellation([caller, next])
        defer { oldScope.close(); nextScope.close() }
        let stopped = Latch(0), surviving = Latch(0)
        _ = try oldScope.token.register { stopped.update { $0 += 1 } }
        _ = try nextScope.token.register { surviving.update { $0 += 1 } }
        first.revoke()
        XCTAssertEqual(stopped.value, 1); XCTAssertEqual(surviving.value, 0)
        XCTAssertThrowsError(try oldScope.token.admit { ((), {}) })
        XCTAssertFalse(nextScope.token.isRevoked)
        caller.revoke()
        XCTAssertEqual(surviving.value, 1)
    }

    func testStopDoesNotInventStateForUnconfiguredOrUnreachableBackends() throws {
        let provider = Provider(), http = HTTP(), backend = make(provider, http)
        backend.stop()
        XCTAssertEqual(backend.accounts().0, .unconfigured, "stop must not turn never-configured into unreachable")
        XCTAssertTrue(backend.accounts().1.isEmpty)
        http.fail = true
        XCTAssertThrowsError(try backend.discover(timeout: 1, token: MCPCancellationToken()))
        XCTAssertEqual(backend.accounts().0, .unreachable)
        backend.stop()
        XCTAssertEqual(backend.accounts().0, .unreachable, "genuine outage stays reported")
        XCTAssertEqual(backend.accounts().1.map(\.id), ["work"])
    }
    func testStopWhileLeaseInFlightNeitherRepopulatesNorMarksUnreachable() throws {
        let provider = Provider(), http = HTTP(), backend = make(provider, http)
        _ = try backend.discover(timeout: 1, token: MCPCancellationToken())
        provider.onLease = { backend.stop() }
        // Different account forces a fresh lease; stop lands while it is in flight.
        // The token is deliberately NOT revoked: the epoch alone must reject the stale lease.
        let callsBefore = http.calls.count
        XCTAssertThrowsError(try backend.call(tool: "read", schemaSHA256: MCPPolicy.schemaDigest(#"{"type":"object"}"#), account: "other", argsJSON: "{}", timeout: 1, token: MCPCancellationToken())) {
            XCTAssertEqual(($0 as? MCPFailure)?.code, "cancelled")
        }
        XCTAssertEqual(http.calls.count, callsBefore, "stale lease must not reach the network")
        XCTAssertEqual(backend.accounts().0, .connected)
        provider.onLease = nil
        _ = try backend.discover(timeout: 1, token: MCPCancellationToken())
        XCTAssertEqual(provider.requests.count, 3, "stopped lease was not cached")
    }
    func testFailureCausedByStopIsNotReportedAsUnreachable() throws {
        let provider = Provider(), http = HTTP(), backend = make(provider, http)
        _ = try backend.discover(timeout: 1, token: MCPCancellationToken())
        // Stop lands mid-request and the cancelled transport surfaces a generic failure.
        http.onPost = { backend.stop(); http.fail = true }
        XCTAssertThrowsError(try backend.discover(timeout: 1, token: MCPCancellationToken()))
        XCTAssertEqual(backend.accounts().0, .connected)
        // A revoked generation's late transport error is likewise not an outage.
        http.onPost = nil; http.fail = false
        let token = MCPCancellationToken()
        http.onPost = { token.revoke(); http.fail = true }
        XCTAssertThrowsError(try backend.discover(timeout: 1, token: token))
        XCTAssertEqual(backend.accounts().0, .connected)
        // A genuine failure on a live generation still is.
        http.onPost = nil
        XCTAssertThrowsError(try backend.discover(timeout: 1, token: MCPCancellationToken()))
        XCTAssertEqual(backend.accounts().0, .unreachable)
    }

    // MARK: authentication admission

    func testRevokedTokenNeverInvokesAuthenticationForEitherHubProvider() throws {
        let gate = Gate(), http = HubHTTP(), scrubber = SecretScrubber()
        let url = URL(string: "https://hub.test/lease")!
        let composio = HubComposioLeaseProvider(endpoint: url, transport: http, scrubber: scrubber) { gate.entered() }
        let local = HubLocalSecretLeaseProvider(endpoint: url, transport: http, scrubber: scrubber) { gate.entered() }
        let token = MCPCancellationToken(); token.revoke()
        XCTAssertThrowsError(try composio.lease(server: "gmail", account: nil, timeout: 1, token: token)) { XCTAssertEqual(($0 as? MCPFailure)?.code, "cancelled") }
        XCTAssertThrowsError(try local.lease(server: "fs", timeout: 1, token: token)) { XCTAssertEqual(($0 as? MCPFailure)?.code, "cancelled") }
        XCTAssertEqual(gate.snapshot.calls, 0)
        XCTAssertEqual(http.posts, 0)
    }
    func testAuthenticationFailureLeavesNoLiveRegistrationAndLiveTokenStillWorks() throws {
        struct Denied: Error {}
        let http = HubHTTP(), scrubber = SecretScrubber()
        let url = URL(string: "https://hub.test/lease")!
        let token = MCPCancellationToken()
        let failing = HubLocalSecretLeaseProvider(endpoint: url, transport: http, scrubber: scrubber) { throw Denied() }
        XCTAssertThrowsError(try failing.lease(server: "fs", timeout: 1, token: token)) { XCTAssertTrue($0 is Denied) }
        XCTAssertEqual(http.posts, 0)
        let working = HubLocalSecretLeaseProvider(endpoint: url, transport: http, scrubber: scrubber) { "hub-token" }
        let lease = try working.lease(server: "fs", timeout: 1, token: token)
        XCTAssertEqual(lease.environment["API_KEY"], "local-secret")
        XCTAssertEqual(http.authorizations, ["Bearer hub-token"])
        // Admission registered nothing that outlives the call: revoking must not run stale hooks.
        token.revoke()
        XCTAssertTrue(token.isRevoked)
        let scrubbed = scrubber.text("hub-token local-secret")
        XCTAssertFalse(scrubbed.contains("hub-token")); XCTAssertFalse(scrubbed.contains("local-secret"))
    }
    /// Property: once `revoke()` has returned, `authentication` is never entered again, and an
    /// in-progress one is waited for rather than raced. A check-then-act implementation
    /// (`check()` then `authentication()`) violates this when revoke lands between them.
    func testAuthenticationIsNeverEnteredAfterRevokeReturnsUnderRacingRevocation() throws {
        for kind in ["composio", "local"] {
            let gate = Gate(), http = HubHTTP(), scrubber = SecretScrubber()
            let url = URL(string: "https://hub.test/lease")!
            let composio = HubComposioLeaseProvider(endpoint: url, transport: http, scrubber: scrubber) { gate.entered() }
            let local = HubLocalSecretLeaseProvider(endpoint: url, transport: http, scrubber: scrubber) { gate.entered() }
            for iteration in 0..<2000 {
                gate.lock.lock(); gate.revoked = false; gate.lock.unlock()
                let token = MCPCancellationToken(), group = DispatchGroup(), start = DispatchSemaphore(value: 0)
                group.enter()
                DispatchQueue.global().async {
                    start.wait()
                    for _ in 0..<(iteration % 50) { _ = Date() }
                    token.revoke(); gate.markRevoked(); group.leave()
                }
                start.signal()
                let attempt: () throws -> Void = {
                    if kind == "composio" { _ = try composio.lease(server: "s", account: nil, timeout: 1, token: token) }
                    else { _ = try local.lease(server: "s", timeout: 1, token: token) }
                }
                _ = try? attempt()
                group.wait()
                let before = gate.snapshot.calls
                XCTAssertThrowsError(try attempt()) { XCTAssertEqual(($0 as? MCPFailure)?.code, "cancelled") }
                XCTAssertEqual(gate.snapshot.calls, before, "authentication entered after revoke returned (\(kind), iteration \(iteration))")
            }
            XCTAssertEqual(gate.snapshot.afterRevoke, 0, "\(kind): authentication ran after revoke() returned")
        }
    }
    func testRevokeDuringAuthenticationWaitsForItToFinish() throws {
        final class Times: @unchecked Sendable { let lock = NSLock(); var authFinished: Date?; var revokeReturned: Date? }
        let http = HubHTTP(), scrubber = SecretScrubber(), times = Times()
        let url = URL(string: "https://hub.test/lease")!
        let token = MCPCancellationToken()
        let inside = DispatchSemaphore(value: 0), group = DispatchGroup()
        let provider = HubComposioLeaseProvider(endpoint: url, transport: http, scrubber: scrubber) {
            inside.signal()
            Thread.sleep(forTimeInterval: 0.3)
            times.lock.lock(); times.authFinished = Date(); times.lock.unlock()
            return "hub-token"
        }
        group.enter()
        DispatchQueue.global().async {
            inside.wait()
            token.revoke()
            times.lock.lock(); times.revokeReturned = Date(); times.lock.unlock()
            group.leave()
        }
        // Whether the request that follows is refused depends on scheduling; the
        // admission guarantee is only that revoke() cannot interleave with authentication.
        _ = try? provider.lease(server: "gmail", account: nil, timeout: 1, token: token)
        group.wait()
        times.lock.lock(); defer { times.lock.unlock() }
        XCTAssertNotNil(times.authFinished)
        XCTAssertLessThanOrEqual(times.authFinished!, times.revokeReturned!, "revoke() returned while authentication was still running")
        XCTAssertTrue(token.isRevoked)
    }
}
