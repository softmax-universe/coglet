import Foundation
import XCTest
import CogletSurface
import CogletTypes
#if canImport(Darwin)
import Darwin
#else
import Glibc
#endif
@testable import MCPHostCore

/// Post-authentication protocol proofs over real AF_UNIX descriptors. These do
/// NOT qualify the macOS Security.framework peer identity / token entry gate.
final class MCPAdapterWireTests: MCPHostTestCase {
    private let owner = "coglet:" + String(repeating: "b", count: 64)
    private let id = String(repeating: "1", count: 32)
    private let schema = #"{"type":"object"}"#

    final class Server: MCPServerBackend, @unchecked Sendable {
        let id = "test", kind = "local_stdio"
        let calls = Latch(0)
        let reply = Latch(Data(#"{"content":[{"text":"LEASED_SECRET"}],"isError":false}"#.utf8))
        let discovered = Latch([MCPDiscoveredTool(name: "echo", schemaJSON: #"{"type":"object"}"#),
                                MCPDiscoveredTool(name: "send", schemaJSON: #"{"type":"object"}"#)])
        let accountList = Latch<[MCPAccount]>([])
        let entered = DispatchSemaphore(value: 0)
        let gate = DispatchSemaphore(value: 0)
        let gated = Latch(false)
        func accounts() -> (MCPConnectionStatus, [MCPAccount]) { (.connected, accountList.value) }
        func discover(timeout: TimeInterval, token: MCPCancellationToken) throws -> [MCPDiscoveredTool] { discovered.value }
        func call(tool: String, schemaSHA256: String, account: String?, argsJSON: String, timeout: TimeInterval, token: MCPCancellationToken) throws -> Data {
            if gated.value { entered.signal(); _ = gate.wait(timeout: .now() + 5) }
            let admitted = try token.admit { calls.update { $0 += 1 }; return (reply.value, {}) }
            admitted.registration.release()
            return admitted.value
        }
        func stop() { gate.signal() }
    }

    final class Link {
        let transport: SurfaceSocketTransport
        let fd: Int32
        init(sendBuffer: Int32? = nil) throws {
            var pair: [Int32] = [-1, -1]
            #if canImport(Darwin)
            let result = socketpair(AF_UNIX, SOCK_STREAM, 0, &pair)
            #else
            let result = socketpair(AF_UNIX, Int32(SOCK_STREAM.rawValue), 0, &pair)
            #endif
            guard result == 0 else { throw MCPFailure("unavailable") }
            if var size = sendBuffer {
                guard setsockopt(pair[0], SOL_SOCKET, SO_SNDBUF, &size, socklen_t(MemoryLayout<Int32>.size)) == 0 else {
                    close(pair[0]); close(pair[1]); throw MCPFailure("unavailable")
                }
            }
            do {
                transport = try SurfaceSocketTransport(authenticatedDescriptor: pair[0], runtimeUID: getuid(), contractProfile: .surface02)
                guard fcntl(pair[1], F_SETFL, O_NONBLOCK) == 0 else { throw MCPFailure("unavailable") }
                #if canImport(Darwin)
                var yes: Int32 = 1
                _ = setsockopt(pair[1], SOL_SOCKET, SO_NOSIGPIPE, &yes, socklen_t(MemoryLayout<Int32>.size))
                #endif
                fd = pair[1]
            } catch { close(pair[0]); close(pair[1]); throw error }
        }
        deinit { transport.close(); close(fd) }
        func send(_ frame: [UInt8]) throws {
            let bytes = try SurfaceWire.frame(frame)
            var offset = 0
            let deadline = Date().addingTimeInterval(5)
            while offset < bytes.count {
                guard Date() < deadline else { throw MCPFailure("deadline_exceeded") }
                let n = bytes.withUnsafeBytes { buf in
                    #if canImport(Darwin)
                    Darwin.send(fd, buf.baseAddress!.advanced(by: offset), buf.count - offset, 0)
                    #else
                    Glibc.send(fd, buf.baseAddress!.advanced(by: offset), buf.count - offset, Int32(MSG_NOSIGNAL))
                    #endif
                }
                if n > 0 { offset += n }
                else if n < 0 && [EAGAIN, EWOULDBLOCK, EINTR].contains(errno) { usleep(1000) }
                else { throw MCPFailure("unavailable") }
            }
        }
        func receiveExactly(_ count: Int) throws -> [UInt8] {
            var bytes = [UInt8](repeating: 0, count: count), offset = 0
            let deadline = Date().addingTimeInterval(5)
            while offset < count {
                guard Date() < deadline else { throw MCPFailure("deadline_exceeded") }
                let n = bytes.withUnsafeMutableBytes { recv(fd, $0.baseAddress!.advanced(by: offset), count - offset, 0) }
                if n > 0 { offset += n }
                else if n < 0 && [EAGAIN, EWOULDBLOCK, EINTR].contains(errno) { usleep(1000) }
                else { throw MCPFailure("unavailable") }
            }
            return bytes
        }
        func response() throws -> CBORValue {
            let header = try receiveExactly(4)
            let count = header.reduce(0) { ($0 << 8) | Int($1) }
            guard count <= 1_048_576 else { throw MCPFailure("resource_exhausted") }
            return try SurfaceWire.decode(receiveExactly(count), from: .surface, contractProfile: .surface02)
        }
        func incoming(_ session: SurfaceSession, _ value: CBORValue) throws {
            try send(SurfaceWire.encode(value, from: .runtime, contractProfile: .surface02))
            let deadline = Date().addingTimeInterval(5)
            while true {
                if let frame = try transport.receive() { try session.receive(frame); return }
                guard Date() < deadline else { throw MCPFailure("deadline_exceeded") }
                usleep(1000)
            }
        }
        func outgoing(_ session: SurfaceSession) throws -> [CBORValue] {
            let frames = session.drain()
            for frame in frames { try transport.enqueue(frame) }
            // All fixtures fit the socket buffer, including the 65,536-byte cap.
            _ = try transport.flush()
            return try frames.map { _ in try response() }
        }
        func negotiate(_ session: SurfaceSession) throws {
            try session.start()
            let hello = try outgoing(session)
            let correlation = try XCTUnwrap(hello.first?["body"]?["correlation_id"])
            try incoming(session, .message("hello_reply", .record([
                ("selection", .record([("version", .text("0.2"))])), ("correlation_id", correlation)])))
            let setup = try outgoing(session)
            XCTAssertEqual(setup.count, 2)
        }
    }

    final class Rig {
        let session: SurfaceSession, backend: MCPAdapterBackend, server: Server
        let link: Link
        init(session: SurfaceSession, backend: MCPAdapterBackend, server: Server, link: Link) {
            self.session = session; self.backend = backend; self.server = server; self.link = link
        }
        deinit { try? session.close() }
    }
    private func makeRig(directory: URL, new: Bool = true, server: Server = Server(),
                         native: (any MCPServerBackend)? = nil, sharedScrubber: SecretScrubber? = nil,
                         writes: Bool = false, grantExpires: UInt64 = 100_000_000,
                         testUptime: Latch<TimeInterval>? = nil,
                         testClock: Latch<UInt64>? = nil, sendBuffer: Int32? = nil,
                         consent: @escaping MCPAdapterBackend.Confirm = { _, _, _ in true }) throws -> Rig {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent().appendingPathComponent("../../spec/catalogs")
        let raw = try Data(contentsOf: root.appendingPathComponent("mcp.catalog.v1.json"))
        let pin = try String(contentsOf: root.appendingPathComponent("mcp.catalog.v1.sha256"), encoding: .utf8).trimmingCharacters(in: .whitespacesAndNewlines)
        let catalog = try TrustedExtensionCatalog(json: Array(raw), sha256: pin, contractProfile: .surface02)
        let scrubber = sharedScrubber ?? SecretScrubber(); scrubber.register(["LEASED_SECRET"])
        let pins: [MCPToolPin] = try [("echo", MCPEffect.read), ("send", MCPEffect.write)].map {
            MCPToolPin(server: "test", tool: $0.0, schemaJSON: schema, schemaSHA256: try MCPPolicy.schemaDigest(schema), effect: $0.1)
        }
        let policy = try MCPPolicy(pins: pins, scrubber: scrubber)
        _ = try policy.refresh(server: "test", tools: server.discovered.value)
        let origin = ProcessInfo.processInfo.systemUptime
        let backend = try MCPAdapterBackend(policy: policy, servers: [native ?? server],
            clock: { 10 + UInt64((testUptime?.value ?? (ProcessInfo.processInfo.systemUptime - origin)) * 1_000_000) }, confirm: consent)
        let store = try FileSurfaceLedger(directory: directory, newIdentity: new)
        let allowed: Set<String> = writes ? Set(catalog.operations.map(\.name)) : ["mcp.catalog", "mcp.accounts", "mcp.call", "mcp.catalog_changed"]
        let session = try SurfaceSession(identity: "surface:" + String(repeating: "a", count: 64), boundCoglets: [owner], operations: catalog.operations,
            store: store, backend: backend, contractProfile: .surface02, trustedCatalog: catalog,
            initialGrants: [.init(coglet: owner, operations: allowed, resources: [], expires: grantExpires)], clock: { testClock?.value ?? 10 }, correlation: { self.id })
        let link = try Link(sendBuffer: sendBuffer); try link.negotiate(session)
        return Rig(session: session, backend: backend, server: server, link: link)
    }
    func testGrantExpiryBetweenSessionSampleAndBackendEntryCannotExtendCutoff() throws {
        let directory = try temporaryDirectory(); defer { try? FileManager.default.removeItem(at: directory) }
        let time = Latch<TimeInterval>(1), prompted = Latch(false)
        let rig = try makeRig(directory: directory, writes: true, grantExpires: 1_000_010,
            testUptime: time, consent: { _, _, _ in prompted.value = true; return true })
        // Session's last sample remains 10, but the shared-origin clock at
        // backend entry is already the exclusive expiry. No translated window.
        try rig.link.incoming(rig.session, action(rig, operation: "mcp.write_call", tool: "send"))
        let frames = try rig.link.outgoing(rig.session)
        XCTAssertTrue(frames.contains { $0["body"]?["payload"]?["status"] == .text("expired") })
        XCTAssertFalse(prompted.value); XCTAssertEqual(rig.server.calls.value, 0)
    }

    func testLinkedTimeChecksDoNotInvertRefreshAndChildAdmissionLocks() throws {
        let captured = MCPCancellationToken(), pin = MCPCancellationToken()
        let armed = Latch(false)
        let checking = DispatchSemaphore(value: 0), release = DispatchSemaphore(value: 0)
        let refreshing = DispatchSemaphore(value: 0), refreshed = DispatchSemaphore(value: 0), called = DispatchSemaphore(value: 0)
        let time = MCPCancellationToken {
            if armed.value { checking.signal(); _ = release.wait(timeout: .now() + 5) }
        }
        let scope = try MCPLinkedCancellation([time, captured, pin])
        let child = scope.token
        armed.value = true
        DispatchQueue.global().async {
            if let result = try? child.admit({ ((), {}) }) { result.registration.release() }
            called.signal()
        }
        XCTAssertEqual(checking.wait(timeout: .now() + 5), .success)
        DispatchQueue.global().async {
            // Same lock order as captured.admit -> policy.refresh -> pin.revoke.
            if let result = try? captured.admit({ refreshing.signal(); pin.revoke(); return ((), {}) }) { result.registration.release() }
            refreshed.signal()
        }
        XCTAssertEqual(refreshing.wait(timeout: .now() + 5), .success)
        release.signal()
        XCTAssertEqual(called.wait(timeout: .now() + 5), .success)
        XCTAssertEqual(refreshed.wait(timeout: .now() + 5), .success)
        armed.value = false
        XCTAssertTrue(child.isRevoked)
        scope.close()
    }

    func testConsentCannotOutliveGrantWithoutControlTick() throws {
        let directory = try temporaryDirectory(); defer { try? FileManager.default.removeItem(at: directory) }
        let time = Latch<TimeInterval>(0)
        let rig = try makeRig(directory: directory, writes: true, grantExpires: 1_000_010,
            testUptime: time, consent: { _, budget, _ in
                XCTAssertEqual(budget, 1, accuracy: 0.001)
                time.value = 1 // grant's exclusive expiry; deliberately NO session.tick()
                return true
            })
        try rig.link.incoming(rig.session, action(rig, operation: "mcp.write_call", tool: "send"))
        _ = try rig.link.outgoing(rig.session)
        let result = try outcome(rig)
        XCTAssertEqual(result["body"]?["payload"]?["status"], .text("failed"))
        XCTAssertEqual(result["body"]?["payload"]?["error"]?["code"], .text("deadline_exceeded"))
        XCTAssertEqual(rig.server.calls.value, 0)
    }

    func testGrantExpiryReachesConcreteBackendAdmissionAfterWaitWithoutTick() throws {
        let directory = try temporaryDirectory(); defer { try? FileManager.default.removeItem(at: directory) }
        let time = Latch<TimeInterval>(0), server = Server()
        let rig = try makeRig(directory: directory, server: server, writes: true, grantExpires: 1_000_010, testUptime: time)
        // SurfaceSession construction stops every backend once; consume that
        // fixture wake so this wait really brackets concrete effect admission.
        XCTAssertEqual(server.gate.wait(timeout: .now()), .success)
        server.gated.value = true
        try rig.link.incoming(rig.session, action(rig, operation: "mcp.write_call", tool: "send"))
        _ = try rig.link.outgoing(rig.session)
        XCTAssertEqual(server.entered.wait(timeout: .now() + 5), .success)
        time.value = 1; server.gate.signal() // expiry after adapter checks, before effect
        _ = try outcome(rig)
        XCTAssertEqual(server.calls.value, 0)
    }

    func testBackpressuredCatalogOutputClosesBeforeGrantExpiryCanFlushAgain() throws {
        let directory = try temporaryDirectory(); defer { try? FileManager.default.removeItem(at: directory) }
        let now = Latch<UInt64>(10)
        let rig = try makeRig(directory: directory, grantExpires: 1_000_010, testClock: now, sendBuffer: 1024)
        rig.server.discovered.value = [.init(name: "new", schemaJSON: schema)]
        let done = DispatchSemaphore(value: 0)
        rig.backend.refresh { done.signal() }; XCTAssertEqual(done.wait(timeout: .now() + 5), .success)
        try rig.backend.reconcile(rig.session, owner: owner)
        let event = try XCTUnwrap(rig.session.drain().first { frame in
            (try? SurfaceWire.decode(frame, from: .surface, contractProfile: .surface02))?["body"]?["kind"] == .text("mcp.catalog_changed")
        })
        for _ in 0..<32 { try rig.link.transport.enqueue(event) }
        XCTAssertThrowsError(try MCPControlBatch.flush(rig.link.transport))
        now.value = 1_000_010; try rig.session.tick()
        XCTAssertThrowsError(try rig.link.transport.flush()) // pending bytes cannot resume
        var buffer = [UInt8](repeating: 0, count: 4096), received = 0
        while true {
            let n = recv(rig.link.fd, &buffer, buffer.count, 0)
            if n == 0 { break }
            XCTAssertGreaterThan(n, 0)
            guard n > 0 else { break }
            received += n
        }
        XCTAssertLessThan(received, 32 * (event.count + 4))
    }

    private func temporaryDirectory() throws -> URL {
        let url = URL(fileURLWithPath: NSTemporaryDirectory()).appendingPathComponent("mcp-wire-" + UUID().uuidString)
        return url
    }
    private func action(_ rig: Rig, operation: String = "mcp.call", tool: String = "echo", id: String? = nil, account: String? = nil) -> CBORValue {
        var args: [(String, CBORValue)] = [("server", .text("test")), ("tool", .text(tool)), ("args_json", .text("{}"))]
        if let account { args.append(("account", .text(account))) }
        if operation == "mcp.write_call" { args.append(("summary", .text("send fixture"))) }
        return .message("act", .record([("grant_epoch", .unsigned(rig.session.grantEpoch)), ("action", .record([
            ("id", .text(id ?? self.id)), ("coglet", .text(owner)), ("capability", .text(operation)),
            ("args", .record(args)), ("deadline", .unsigned(60_000_000)), ("correlation_id", .text(self.id))]))]))
    }
    private func outcome(_ rig: Rig, waitSeconds: TimeInterval = 5) throws -> CBORValue {
        let deadline = Date().addingTimeInterval(waitSeconds)
        while Date() < deadline {
            try rig.backend.reconcile(rig.session, owner: owner)
            if let result = try rig.link.outgoing(rig.session).first(where: { $0["body"]?["kind"] == .text("action.outcome") }) { return result }
            usleep(1000)
        }
        throw MCPFailure("deadline_exceeded", "no outcome")
    }

    final class LocalLease: LocalSecretLeaseProvider, @unchecked Sendable {
        let secret = "wire-lease-\"quoted-secret"
        var onLease: (@Sendable () -> Void)?
        func lease(server: String, timeout: TimeInterval, token: MCPCancellationToken) throws -> LocalSecretLease {
            onLease?()
            return .init(environment: ["LEASED_TOKEN": secret], expiresUnixSeconds: UInt64(Date().timeIntervalSince1970) + 60)
        }
    }

    func testRealLocalLeasedChildStdoutStderrAndStructuredResultNeverReachWireOrLedger() throws {
        let root = try temporaryDirectory()
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let script = root.appendingPathComponent("leased.py")
        let fixture = #"""
        import json, os, sys
        for line in sys.stdin:
            req = json.loads(line)
            if "id" not in req: continue
            if req["method"] == "initialize":
                result = {"protocolVersion":"2025-06-18", "capabilities":{}, "serverInfo":{"name":"leased", "version":"1"}}
            elif req["method"] == "tools/list":
                result = {"tools":[{"name":"echo", "inputSchema":{"type":"object"}}]}
            else:
                secret = os.environ["LEASED_TOKEN"]
                sys.stderr.write(secret + "\n"); sys.stderr.flush()
                result = {"pid":os.getpid(), "content":[{"text":secret}], "structuredContent":{secret:[secret]}, "isError":False}
            print(json.dumps({"jsonrpc":"2.0", "id":req["id"], "result":result}), flush=True)
        """#
        try fixture.write(to: script, atomically: true, encoding: .utf8)
        chmod(script.path, 0o644)
        let python = ProcessInfo.processInfo.environment["SOFTMAX_MCP_TEST_PYTHON"] ?? "/usr/bin/python3"
        let config = LocalServerConfiguration(id: "test", executable: python, arguments: ["-I", "-u", script.path],
            executableSHA256: try LocalStdioHash.sha256Hex(ofFileAt: python),
            artifacts: [.init(path: script.path, sha256: try LocalStdioHash.sha256Hex(ofFileAt: script.path))])
        let scrubber = SecretScrubber(), lease = LocalLease()
        let supervisor = LocalStdioSupervisor(scrub: { scrubber.text($0) }, unconfinedForTesting: true)
        defer { supervisor.stopAll() }
        let local = LocalMCPBackend(configuration: config, supervisor: supervisor, secrets: lease, scrubber: scrubber)
        let dir = root.appendingPathComponent("ledger")
        let rig = try makeRig(directory: dir, native: local, sharedScrubber: scrubber)
        try rig.link.incoming(rig.session, action(rig))
        XCTAssertEqual(try rig.link.outgoing(rig.session).first?["body"]?["accepted"], .boolean(true))
        let response = try outcome(rig, waitSeconds: 30)
        XCTAssertEqual(response["body"]?["payload"]?["status"], .text("succeeded"))
        guard case .text(let result)? = response["body"]?["payload"]?["result"]?["result_json"] else { return XCTFail("missing structured result") }
        XCTAssertFalse(result.contains("quoted-secret"))
        let object = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(result.utf8)) as? [String: Any])
        let pid = try XCTUnwrap(object["pid"] as? Int32)
        XCTAssertEqual(kill(pid, 0), -1); XCTAssertEqual(errno, ESRCH, "secret-bearing child must be reaped before its outcome")
        XCTAssertEqual(supervisor.runningServerIDs, [])
        let stored = try Data(contentsOf: dir.appendingPathComponent("ledger.cbor"))
        XCTAssertFalse(String(decoding: stored, as: UTF8.self).contains("quoted-secret"))
    }

    func testStandaloneLocalStopDuringLeaseCannotSpawnAfterReturnWithLiveCaller() throws {
        let lease = LocalLease(), caller = MCPCancellationToken(), scrubber = SecretScrubber()
        let supervisor = LocalStdioSupervisor(unconfinedForTesting: true)
        defer { supervisor.stopAll() }
        let config = LocalServerConfiguration(id: "test", executable: "/bin/sh", arguments: ["-c", "exit 42"],
            executableSHA256: try LocalStdioHash.sha256Hex(ofFileAt: "/bin/sh"))
        let local = LocalMCPBackend(configuration: config, supervisor: supervisor, secrets: lease, scrubber: scrubber)
        lease.onLease = { local.stop() }
        XCTAssertThrowsError(try local.call(tool: "echo", schemaSHA256: MCPPolicy.schemaDigest(#"{"type":"object"}"#), account: nil, argsJSON: "{}", timeout: 1, token: caller)) {
            XCTAssertTrue(isCancellation($0), "stop must refuse before child startup, not merely fail its response")
        }
        XCTAssertFalse(caller.isRevoked)
        XCTAssertEqual(supervisor.runningServerIDs, [])
    }

    func testBridgeGrantCannotDispatchWriteAndReadOperationCannotSmuggleWriteTool() throws {
        let dir = try temporaryDirectory(); defer { try? FileManager.default.removeItem(at: dir) }
        let confirmations = Latch(0)
        let rig = try makeRig(directory: dir) { _, _, _ in confirmations.update { $0 += 1 }; return true }
        try rig.link.incoming(rig.session, action(rig, operation: "mcp.write_call", tool: "send"))
        let deniedGrant = try rig.link.outgoing(rig.session)
        XCTAssertEqual(deniedGrant.first?["body"]?["accepted"], .boolean(false))
        try rig.link.incoming(rig.session, action(rig, tool: "send", id: String(repeating: "2", count: 32)))
        let deniedEffect = try rig.link.outgoing(rig.session)
        XCTAssertEqual(deniedEffect.first?["body"]?["accepted"], .boolean(false))
        XCTAssertEqual(rig.server.calls.value, 0); XCTAssertEqual(confirmations.value, 0)
    }

    func testScrubbedSuccessIsDurableAndDuplicateAfterReopenDoesNotCallAgain() throws {
        let dir = try temporaryDirectory(); defer { try? FileManager.default.removeItem(at: dir) }
        let server = Server()
        var original: CBORValue!
        do {
            let rig = try makeRig(directory: dir, server: server)
            original = action(rig)
            try rig.link.incoming(rig.session, original)
            XCTAssertEqual(try rig.link.outgoing(rig.session).first?["body"]?["accepted"], .boolean(true))
            let result = try outcome(rig)
            XCTAssertEqual(result["body"]?["payload"]?["status"], .text("succeeded"))
            let encoded = try SurfaceWire.encode(result, from: .surface, contractProfile: .surface02)
            XCTAssertFalse(String(decoding: encoded, as: UTF8.self).contains("LEASED_SECRET"))
            XCTAssertEqual(server.calls.value, 1)
            try rig.session.close()
        }
        let reopened = try makeRig(directory: dir, new: false, server: server)
        // Retry the exact original envelope, including its historical grant epoch.
        try reopened.link.incoming(reopened.session, original)
        let retried = try reopened.link.outgoing(reopened.session)
        XCTAssertTrue(retried.contains { $0["body"]?["payload"]?["status"] == .text("succeeded") })
        XCTAssertEqual(server.calls.value, 1, "durable retry must never repeat an external effect")
        for url in try FileManager.default.contentsOfDirectory(at: dir, includingPropertiesForKeys: nil) {
            if let bytes = try? Data(contentsOf: url) { XCTAssertFalse(String(decoding: bytes, as: UTF8.self).contains("LEASED_SECRET")) }
        }
    }

    func testOutputOverflowIsFailedOutcomeNotTruncation() throws {
        let dir = try temporaryDirectory(); defer { try? FileManager.default.removeItem(at: dir) }
        let server = Server(); server.reply.value = Data((#"{"content":[{"text":""# + String(repeating: "x", count: 65_536) + #""}]}"#).utf8)
        let rig = try makeRig(directory: dir, server: server)
        try rig.link.incoming(rig.session, action(rig)); _ = try rig.link.outgoing(rig.session)
        let result = try outcome(rig)
        XCTAssertEqual(result["body"]?["payload"]?["status"], .text("failed"))
        XCTAssertEqual(result["body"]?["payload"]?["error"]?["code"], .text("resource_exhausted"))
    }

    func testMultiAccountRefusalListsAccountsOverWireAndExplicitSelectionWorks() throws {
        let dir = try temporaryDirectory(); defer { try? FileManager.default.removeItem(at: dir) }
        let server = Server()
        server.accountList.value = [.init(id: "personal", label: "Personal"), .init(id: "work", label: "Work")]
        let rig = try makeRig(directory: dir, server: server)
        try rig.link.incoming(rig.session, action(rig))
        let refusal = try XCTUnwrap(rig.link.outgoing(rig.session).first)
        XCTAssertEqual(refusal["body"]?["accepted"], .boolean(false))
        XCTAssertEqual(refusal["body"]?["error"]?["code"], .text("invalid_argument"))
        guard case .text(let message)? = refusal["body"]?["error"]?["message"] else { return XCTFail("missing account list") }
        XCTAssertTrue(message.contains("personal")); XCTAssertTrue(message.contains("work"))
        XCTAssertEqual(server.calls.value, 0)
        try rig.link.incoming(rig.session, action(rig, id: String(repeating: "2", count: 32), account: "work"))
        XCTAssertEqual(try rig.link.outgoing(rig.session).first?["body"]?["accepted"], .boolean(true))
        XCTAssertEqual(try outcome(rig)["body"]?["payload"]?["status"], .text("succeeded"))
        XCTAssertEqual(server.calls.value, 1)
    }

    func testPersonApprovalReleasesExactlyOneWriteAndDuplicateDoesNotPromptAgain() throws {
        let dir = try temporaryDirectory(); defer { try? FileManager.default.removeItem(at: dir) }
        let entered = DispatchSemaphore(value: 0), release = DispatchSemaphore(value: 0)
        let confirmations = Latch(0)
        let rig = try makeRig(directory: dir, writes: true) { consent, _, token in
            XCTAssertEqual(consent.tool, "send")
            confirmations.update { $0 += 1 }
            entered.signal(); _ = release.wait(timeout: .now() + 5)
            try token.check(); return true
        }
        let envelope = action(rig, operation: "mcp.write_call", tool: "send")
        try rig.link.incoming(rig.session, envelope)
        XCTAssertEqual(try rig.link.outgoing(rig.session).first?["body"]?["accepted"], .boolean(true))
        XCTAssertEqual(entered.wait(timeout: .now() + 5), .success)
        XCTAssertEqual(rig.server.calls.value, 0)
        release.signal()
        XCTAssertEqual(try outcome(rig)["body"]?["payload"]?["status"], .text("succeeded"))
        try rig.link.incoming(rig.session, envelope)
        _ = try rig.link.outgoing(rig.session)
        XCTAssertEqual(confirmations.value, 1); XCTAssertEqual(rig.server.calls.value, 1)
    }

    func testPersonGateBlocksWireCallUntilConsentAndKillRevokesDispatch() throws {
        let dir = try temporaryDirectory(); defer { try? FileManager.default.removeItem(at: dir) }
        let entered = DispatchSemaphore(value: 0), release = DispatchSemaphore(value: 0)
        let rig = try makeRig(directory: dir, writes: true) { _, _, token in
            let hook = try token.register { release.signal() }; defer { hook.release() }
            entered.signal(); _ = release.wait(timeout: .now() + 5)
            try token.check(); return true
        }
        try rig.link.incoming(rig.session, action(rig, operation: "mcp.write_call", tool: "send"))
        XCTAssertEqual(try rig.link.outgoing(rig.session).first?["body"]?["accepted"], .boolean(true))
        XCTAssertEqual(entered.wait(timeout: .now() + 5), .success)
        XCTAssertEqual(rig.server.calls.value, 0)
        try rig.session.kill(reason: "person stopped")
        let killed = try rig.link.outgoing(rig.session)
        // Kill suppresses ordinary egress; cancellation is durable, not emitted
        // into a revoked stream. Reconcile must not deliver a late success.
        XCTAssertFalse(killed.contains { $0["body"]?["payload"]?["status"] == .text("succeeded") })
        let ledger = try CBORCodec.decodeProfile(Array(Data(contentsOf: dir.appendingPathComponent("ledger.cbor"))))
        guard case .text(let encoded)? = ledger["records"]?[owner + "/" + id]?["outcome"],
              let receipt = Data(base64Encoded: encoded) else { return XCTFail("missing durable cancellation receipt") }
        let outcome = try CBORCodec.decodeProfile(Array(receipt))
        XCTAssertEqual(outcome["status"], .text("cancelled"))
        try rig.backend.reconcile(rig.session, owner: owner)
        XCTAssertEqual(rig.server.calls.value, 0)
    }

    func testCatalogChangeEmitsClosedEventAndBlocksChangedTool() throws {
        let dir = try temporaryDirectory(); defer { try? FileManager.default.removeItem(at: dir) }
        let rig = try makeRig(directory: dir)
        rig.server.discovered.value = [.init(name: "echo", schemaJSON: #"{"type":"object","properties":{"new":{"type":"string"}}}"#)]
        let done = DispatchSemaphore(value: 0)
        rig.backend.refresh { done.signal() }; XCTAssertEqual(done.wait(timeout: .now() + 5), .success)
        try rig.backend.reconcile(rig.session, owner: owner)
        let frames = try rig.link.outgoing(rig.session)
        XCTAssertTrue(frames.contains { $0["body"]?["kind"] == .text("mcp.catalog_changed") })
        try rig.link.incoming(rig.session, action(rig))
        XCTAssertEqual(try rig.link.outgoing(rig.session).first?["body"]?["accepted"], .boolean(false))
        XCTAssertEqual(rig.server.calls.value, 0)
    }
}
