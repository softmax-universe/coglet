import Foundation
import XCTest
import CogletTypes
#if canImport(Darwin)
import Darwin
#elseif canImport(Glibc)
import Glibc
#endif
@testable import MCPHostCore

final class Latch<T>: @unchecked Sendable {
    private let lock = NSLock()
    private var _value: T
    init(_ value: T) { _value = value }
    var value: T { get { lock.withLock { _value } } set { lock.withLock { _value = newValue } } }
    func update(_ body: (inout T) -> Void) { lock.withLock { body(&_value) } }
}

/// Token semantics: no effect is admitted after `revoke()` returns, and hooks fire.
final class MCPCancellationTokenTests: MCPHostTestCase {
    func testNoEffectIsAdmittedAfterRevokeReturns() throws {
        for _ in 0..<200 {
            let token = MCPCancellationToken()
            let effects = Latch(0)
            let done = DispatchGroup()
            for _ in 0..<4 {
                done.enter()
                DispatchQueue.global().async {
                    defer { done.leave() }
                    while true {
                        do { _ = try token.admit { effects.update { $0 += 1 }; return ((), {}) } }
                        catch { return }
                    }
                }
            }
            usleep(UInt32.random(in: 0...500))
            token.revoke()
            let atRevoke = effects.value
            XCTAssertEqual(done.wait(timeout: .now() + 5), .success)
            XCTAssertEqual(effects.value, atRevoke, "an effect began after revoke() returned")
        }
    }

    func testHooksRunOnceAndRegistrationAfterRevokeIsRefused() throws {
        let token = MCPCancellationToken()
        let fired = Latch(0)
        _ = try token.register { fired.update { $0 += 1 } }
        let released = try token.register { fired.update { $0 += 100 } }
        released.release()
        token.revoke(); token.revoke()
        XCTAssertEqual(fired.value, 1)
        XCTAssertThrowsError(try token.register { fired.update { $0 += 1 } }) { XCTAssertEqual(($0 as? MCPFailure)?.code, "cancelled") }
        XCTAssertThrowsError(try token.admit { fired.update { $0 += 1 }; return ((), {}) })
        XCTAssertEqual(fired.value, 1)
    }

    func testRevokeDoesNotHoldItsLockWhileRunningHooks() throws {
        let token = MCPCancellationToken()
        _ = try token.register { _ = token.isRevoked } // would deadlock if hooks ran under the lock
        let done = DispatchSemaphore(value: 0)
        DispatchQueue.global().async { token.revoke(); done.signal() }
        XCTAssertEqual(done.wait(timeout: .now() + 2), .success)
    }
}

/// The reviewed race: the adapter checked its generation, then called the backend,
/// and `stop` could land in between so the effect still happened. The token must
/// reach the backend's effect boundary.
final class MCPAdapterStopAdmissionTests: MCPHostTestCase {
    final class Server: MCPServerBackend, @unchecked Sendable {
        let id = "test"; let kind = "local_stdio"
        let reachedBoundary = DispatchSemaphore(value: 0), proceed = DispatchSemaphore(value: 0)
        let effects = Latch(0), outcome = Latch<String?>(nil), stops = Latch(0), finished = DispatchSemaphore(value: 0)
        func accounts() -> (MCPConnectionStatus, [MCPAccount]) { (.connected, []) }
        func discover(timeout: TimeInterval, token: MCPCancellationToken) throws -> [MCPDiscoveredTool] {
            [.init(name: "echo", schemaJSON: #"{"type":"object"}"#)]
        }
        func call(tool: String, schemaSHA256: String, account: String?, argsJSON: String, timeout: TimeInterval, token: MCPCancellationToken) throws -> Data {
            defer { finished.signal() }
            // Everything the adapter could check has been checked; now `stop` lands.
            reachedBoundary.signal()
            _ = proceed.wait(timeout: .now() + 5)
            do {
                _ = try token.admit { effects.update { $0 += 1 }; return ((), {}) }
                outcome.value = "effect"
            } catch { outcome.value = (error as? MCPFailure)?.code ?? "other" }
            return Data(#"{"content":[],"isError":false}"#.utf8)
        }
        func stop() { stops.update { $0 += 1 } }
    }

    private func makeAdapter(_ server: Server) throws -> MCPAdapterBackend {
        let schema = #"{"type":"object"}"#
        let pin = MCPToolPin(server: "test", tool: "echo", schemaJSON: schema, schemaSHA256: try MCPPolicy.schemaDigest(schema), effect: .read)
        let policy = try MCPPolicy(pins: [pin], scrubber: SecretScrubber())
        _ = try policy.refresh(server: "test", tools: [.init(name: "echo", schemaJSON: schema)])
        return try MCPAdapterBackend(policy: policy, servers: [server]) { _, _, _ in true }
    }
    private func action() -> CBORValue {
        .record([("id", .text(String(repeating: "a", count: 32))), ("coglet", .text(String(repeating: "b", count: 64))),
                 ("capability", .text("mcp.call")), ("deadline", .unsigned(60_000_000)),
                 ("args", .record([("server", .text("test")), ("tool", .text("echo")), ("args_json", .text("{}"))]))])
    }

    func testStopBetweenAdapterCheckAndBackendEffectIsRefusedAtTheBoundary() throws {
        let server = Server(), adapter = try makeAdapter(server)
        try adapter.preflight(action: action(), now: 0)
        _ = try adapter.begin(action: action(), epoch: 1, now: 0)
        XCTAssertEqual(server.reachedBoundary.wait(timeout: .now() + 5), .success)
        adapter.stop(owner: nil)               // lands after the adapter's own checks
        server.proceed.signal()
        XCTAssertEqual(server.finished.wait(timeout: .now() + 5), .success)
        XCTAssertEqual(server.effects.value, 0, "effect ran after stop")
        XCTAssertEqual(server.outcome.value, "cancelled")
        XCTAssertGreaterThanOrEqual(server.stops.value, 1)
    }

    func testCallAfterStopUsesAFreshGenerationAndStillWorks() throws {
        let server = Server(), adapter = try makeAdapter(server)
        adapter.stop(owner: nil)
        try adapter.preflight(action: action(), now: 0)
        _ = try adapter.begin(action: action(), epoch: 2, now: 0)
        XCTAssertEqual(server.reachedBoundary.wait(timeout: .now() + 5), .success)
        server.proceed.signal()
        XCTAssertEqual(server.finished.wait(timeout: .now() + 5), .success)
        XCTAssertEqual(server.effects.value, 1)
        XCTAssertEqual(server.outcome.value, "effect")
        adapter.stop(owner: nil)
    }

    func testStopRaceStressNeverRunsAnEffectAfterStopReturned() throws {
        for _ in 0..<100 {
            let server = Server(), adapter = try makeAdapter(server)
            _ = try adapter.begin(action: action(), epoch: 1, now: 0)
            XCTAssertEqual(server.reachedBoundary.wait(timeout: .now() + 5), .success)
            let t = DispatchQueue.global()
            t.async { usleep(UInt32.random(in: 0...300)); server.proceed.signal() }
            adapter.stop(owner: nil)
            let effectsAtStop = server.effects.value
            XCTAssertEqual(server.finished.wait(timeout: .now() + 5), .success)
            XCTAssertEqual(server.effects.value, effectsAtStop, "effect began after stop returned")
        }
    }

    func testStopDuringRefreshDoesNotWipeCatalog() throws {
        let schema = #"{"type":"object"}"#
        let pin = MCPToolPin(server: "test", tool: "echo", schemaJSON: schema, schemaSHA256: try MCPPolicy.schemaDigest(schema), effect: .read)
        let policy = try MCPPolicy(pins: [pin], scrubber: SecretScrubber())
        _ = try policy.refresh(server: "test", tools: [.init(name: "echo", schemaJSON: schema)])
        final class RefreshServer: MCPServerBackend, @unchecked Sendable {
            let id = "test"; let kind = "local_stdio"
            let entered = DispatchSemaphore(value: 0), proceed = DispatchSemaphore(value: 0)
            func accounts() -> (MCPConnectionStatus, [MCPAccount]) { (.connected, []) }
            func discover(timeout: TimeInterval, token: MCPCancellationToken) throws -> [MCPDiscoveredTool] {
                entered.signal()
                _ = proceed.wait(timeout: .now() + 5)
                try token.check()
                return []
            }
            func call(tool: String, schemaSHA256: String, account: String?, argsJSON: String, timeout: TimeInterval, token: MCPCancellationToken) throws -> Data {
                Data(#"{"content":[],"isError":false}"#.utf8)
            }
            func stop() { proceed.signal() }
        }
        let server = RefreshServer()
        let adapter = try MCPAdapterBackend(policy: policy, servers: [server]) { _, _, _ in true }
        adapter.refresh()
        XCTAssertEqual(server.entered.wait(timeout: .now() + 5), .success)
        adapter.stop(owner: nil)
        let until = Date().addingTimeInterval(0.3)
        while Date() < until { Thread.sleep(forTimeInterval: 0.01) }
        let page = try policy.catalog(server: "test", cursor: nil, limit: 8, accounts: [:])
        XCTAssertEqual((page["tools"] as? [Any])?.count, 1, "stopped refresh must not empty a live catalog")
    }
}

/// Real-process lifecycle tests with a `/bin/sh` child that logs its pid and then
/// never speaks MCP: the handshake can only end by cancellation or timeout.
final class LocalStdioCancellationTests: MCPHostTestCase {
    private var scratch: URL!
    private var marker: String!
    private var config: LocalServerConfiguration!
    private var supervisors: [LocalStdioSupervisor] = []

    override func setUpWithError() throws {
        guard FileManager.default.isExecutableFile(atPath: "/bin/sh"), FileManager.default.isExecutableFile(atPath: "/bin/sleep") else {
            throw XCTSkip("/bin/sh and /bin/sleep required")
        }
        scratch = URL(fileURLWithPath: NSTemporaryDirectory()).appendingPathComponent("localstdio-cancel-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: scratch, withIntermediateDirectories: true)
        marker = scratch.appendingPathComponent("pids").path
        let exe = scratch.appendingPathComponent("hang.sh")
        try Data("#!/bin/sh\necho $$ >> '\(marker!)'\nexec /bin/sleep 60\n".utf8).write(to: exe)
        chmod(exe.path, 0o755)
        config = LocalServerConfiguration(id: "hang", executable: exe.path, arguments: [],
                                          executableSHA256: try LocalStdioHash.sha256Hex(ofFileAt: exe.path))
    }
    override func tearDown() {
        for s in supervisors { s.stopAll() }
        for pid in pids() { kill(pid_t(pid), SIGKILL) }
        if let scratch { try? FileManager.default.removeItem(at: scratch) }
    }

    private func supervisor() -> LocalStdioSupervisor { let s = LocalStdioSupervisor(unconfinedForTesting: true); supervisors.append(s); return s }
    private func pids() -> [Int] {
        ((try? String(contentsOfFile: marker, encoding: .utf8)) ?? "").split(separator: "\n").compactMap { Int($0) }
    }
    private func alive(_ pid: Int) -> Bool {
        guard kill(pid_t(pid), 0) == 0 else { return false }
        #if os(Linux)
        if let stat = try? String(contentsOfFile: "/proc/\(pid)/stat", encoding: .utf8), let close = stat.lastIndex(of: ")"),
           stat[stat.index(after: close)...].trimmingCharacters(in: .whitespaces).first == "Z" { return false }
        #endif
        return true
    }
    private func allDead(timeout: TimeInterval = 5) -> Bool {
        let end = Date().addingTimeInterval(timeout)
        while Date() < end { if pids().allSatisfy({ !alive($0) }) { return true }; usleep(20_000) }
        return pids().allSatisfy { !alive($0) }
    }
    private func waitUntil(_ timeout: TimeInterval, _ condition: () -> Bool) -> Bool {
        let end = Date().addingTimeInterval(timeout)
        while Date() < end { if condition() { return true }; usleep(2_000) }
        return condition()
    }
    /// Runs one request on a worker; returns its eventual error.
    private func startRequest(_ s: LocalStdioSupervisor, token: MCPCancellationToken, timeout: TimeInterval = 30,
                              done: DispatchSemaphore, error: Latch<(any Swift.Error)?>) {
        let config = self.config!
        DispatchQueue.global().async {
            do { _ = try s.request(configuration: config, method: "tools/list", params: Data(), timeout: timeout, token: token) }
            catch let e { error.value = e }
            done.signal()
        }
    }

    func testStopServerIDDuringHandshakeIsBoundedAndCancelsTheRequest() throws {
        let s = supervisor(), done = DispatchSemaphore(value: 0), error = Latch<(any Swift.Error)?>(nil)
        startRequest(s, token: MCPCancellationToken(), done: done, error: error)
        // Published before the handshake completes, so it is visible (and killable) now.
        XCTAssertTrue(waitUntil(5) { s.runningServerIDs == ["hang"] }, "child must be published before the handshake")
        let t0 = Date()
        s.stop(serverID: "hang")
        XCTAssertLessThan(Date().timeIntervalSince(t0), 0.5, "stop must not wait on IO or reaping")
        XCTAssertEqual(done.wait(timeout: .now() + 3), .success, "request must observe cancellation, not the 30 s timeout")
        XCTAssertEqual((error.value as? LocalStdioError)?.code, "stopped")
        XCTAssertTrue(allDead())
    }

    func testTokenRevocationDuringHandshakeKillsChildAndFailsRequestStopped() throws {
        let s = supervisor(), done = DispatchSemaphore(value: 0), error = Latch<(any Swift.Error)?>(nil), token = MCPCancellationToken()
        startRequest(s, token: token, done: done, error: error)
        XCTAssertTrue(waitUntil(5) { s.runningServerIDs == ["hang"] })
        let t0 = Date()
        token.revoke()
        XCTAssertLessThan(Date().timeIntervalSince(t0), 0.5)
        XCTAssertEqual(done.wait(timeout: .now() + 3), .success)
        XCTAssertEqual((error.value as? LocalStdioError)?.code, "stopped")
        XCTAssertTrue(allDead())
        XCTAssertTrue(waitUntil(3) { s.runningServerIDs.isEmpty })
    }

    func testRevokedTokenNeverSpawnsAndNeverWritesAnything() throws {
        let s = supervisor(), token = MCPCancellationToken(); token.revoke()
        XCTAssertThrowsError(try s.request(configuration: config, method: "tools/list", params: Data(), timeout: 5, token: token)) {
            XCTAssertEqual(($0 as? LocalStdioError)?.code, "stopped")
        }
        usleep(150_000)
        XCTAssertTrue(pids().isEmpty, "a process was spawned for a revoked token")
        XCTAssertTrue(s.runningServerIDs.isEmpty)
    }

    func testSpawnRevokeRaceLeavesNoChildAndNoHungRequest() throws {
        for _ in 0..<40 {
            let s = supervisor(), done = DispatchSemaphore(value: 0), error = Latch<(any Swift.Error)?>(nil), token = MCPCancellationToken()
            startRequest(s, token: token, done: done, error: error)
            usleep(UInt32.random(in: 0...3_000))
            token.revoke()
            XCTAssertEqual(done.wait(timeout: .now() + 3), .success, "request outlived revocation")
            XCTAssertEqual((error.value as? LocalStdioError)?.code, "stopped")
            XCTAssertTrue(waitUntil(3) { s.runningServerIDs.isEmpty })
        }
        XCTAssertTrue(allDead(), "a child survived revocation")
    }

    func testSpawnStopServerRaceLeavesNoChildAndNoHungRequest() throws {
        for _ in 0..<30 {
            let s = supervisor(), done = DispatchSemaphore(value: 0), error = Latch<(any Swift.Error)?>(nil)
            startRequest(s, token: MCPCancellationToken(), timeout: 20, done: done, error: error)
            usleep(UInt32.random(in: 0...3_000))
            // A stop that lands before the request reaches its spawn is "before" it, so keep
            // stopping until the request is observed to have ended (a legitimate late spawn).
            let end = Date().addingTimeInterval(5)
            while done.wait(timeout: .now() + .milliseconds(1)) == .timedOut && Date() < end { s.stop(serverID: "hang") }
            XCTAssertNotNil(error.value, "request must have been cancelled")
            XCTAssertTrue(waitUntil(3) { s.runningServerIDs.isEmpty })
        }
        XCTAssertTrue(allDead())
    }

    func testOneShotRequestTerminatesItsChildInsideTheSlot() throws {
        // The child never answers; after the (short) timeout the one-shot child must be gone.
        let s = supervisor()
        XCTAssertThrowsError(try s.request(configuration: config, method: "tools/list", params: Data(), timeout: 0.4, terminateAfter: true)) {
            XCTAssertEqual(($0 as? LocalStdioError)?.code, "timeout")
        }
        XCTAssertTrue(s.runningServerIDs.isEmpty)
        XCTAssertTrue(allDead())
    }
}
