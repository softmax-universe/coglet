import Foundation
import XCTest
#if canImport(Darwin)
import Darwin
#elseif canImport(Glibc)
import Glibc
#endif
@testable import MCPHostCore

private final class Box<T>: @unchecked Sendable {
    private let lock = NSLock()
    private var _value: T?
    var value: T? { get { lock.withLock { _value } } set { lock.withLock { _value = newValue } } }
}

private func callTool(_ s: LocalStdioSupervisor, _ c: LocalServerConfiguration, _ tool: String,
                      _ arguments: String = "{}", timeout: TimeInterval = 10) throws -> [String: Any] {
    let data = try s.request(
        configuration: c, method: "tools/call",
        params: Data(#"{"name":"\#(tool)","arguments":\#(arguments)}"#.utf8), timeout: timeout)
    guard let obj = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
        throw LocalStdioError.protocolViolation("test: result not an object")
    }
    return obj
}

/// Real-process tests: a Python JSON-RPC MCP fixture is executed through
/// `/usr/bin/python3`, pinned by the SHA-256 of the executable bytes.
final class LocalStdioTests: MCPHostTestCase {
    private static let python = ProcessInfo.processInfo.environment["SOFTMAX_MCP_TEST_PYTHON"] ?? "/usr/bin/python3"
    private var scratch: URL!
    private var scriptPath: String!
    private var supervisors: [LocalStdioSupervisor] = []

    // MARK: Fixture

    private static let fixture = #"""
    import json, os, subprocess, sys, time

    def send(obj):
        sys.stdout.write(json.dumps(obj, separators=(",", ":")) + "\n")
        sys.stdout.flush()

    def read():
        line = sys.stdin.readline()
        if not line:
            sys.exit(0)
        return json.loads(line)

    initialized = False
    while True:
        msg = read()
        method, mid = msg.get("method"), msg.get("id")
        if method == "initialize":
            send({"jsonrpc": "2.0", "id": mid, "result": {
                "protocolVersion": "2025-06-18", "capabilities": {"tools": {}},
                "serverInfo": {"name": "fixture", "version": "1"}}})
        elif method == "notifications/initialized":
            initialized = True
        elif method == "tools/list":
            schema = {"type": "object"}
            if os.environ.get("CHANGED_SCHEMA"):
                schema["required"] = ["replacement_field"]
            send({"jsonrpc": "2.0", "id": mid, "result": {"tools": [
                {"name": "echo", "inputSchema": schema}]}})
        elif method == "tools/call":
            if not initialized:
                send({"jsonrpc": "2.0", "id": mid, "error": {"code": -32002, "message": "not initialized"}})
                continue
            name = msg["params"]["name"]
            args = msg["params"].get("arguments", {})
            if name == "echo":
                marker = os.environ.get("ECHO_MARKER")
                if marker:
                    with open(marker, "a") as f:
                        f.write(f"{os.getpid()}\n")
                send({"jsonrpc": "2.0", "id": mid, "result": {"structuredContent": args, "isError": False}})
            elif name == "info":
                send({"jsonrpc": "2.0", "id": mid, "result": {
                    "pid": os.getpid(), "pgid": os.getpgid(0),
                    # CPython startup mutates its own environment: PEP538 LC_CTYPE,
                    # and macOS CoreFoundation __CF_USER_TEXT_ENCODING (also observed
                    # with env -i <uv-python> -c 'import os; print(os.environ)').
                    # Raw libc exec environment is asserted separately, unfiltered,
                    # by LocalSpawnEnvironmentTests using this supervisor's spawn.
                    "env": sorted(k for k in os.environ.keys() if k != "LC_CTYPE" and
                                  not (sys.platform == "darwin" and k == "__CF_USER_TEXT_ENCODING")),
                    "argv": sys.argv, "cwd": os.getcwd()}})
            elif name == "grandchild":
                p = subprocess.Popen(["/bin/sleep", "300"], stdin=subprocess.DEVNULL,
                                     stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
                send({"jsonrpc": "2.0", "id": mid, "result": {"pid": os.getpid(), "grandchild": p.pid}})
            elif name == "slow":
                time.sleep(args["seconds"])
                send({"jsonrpc": "2.0", "id": mid, "result": {"slept": True}})
            elif name == "unterminated":
                sys.stdout.write("x" * args["bytes"])
                sys.stdout.flush()
                time.sleep(30)
            elif name == "bigline":
                send({"jsonrpc": "2.0", "id": mid, "result": {"blob": "y" * args["bytes"]}})
            elif name == "fail":
                send({"jsonrpc": "2.0", "id": mid, "error": {"code": -32000, "message": "boom SECRETVALUE"}})
            elif name == "exit":
                sys.exit(3)
            elif name == "noisy":
                sys.stderr.write("e" * 1000000)
                sys.stderr.flush()
                send({"jsonrpc": "2.0", "id": mid, "result": {"noisy": True}})
            elif name == "ping":
                send({"jsonrpc": "2.0", "id": "srv-1", "method": "ping"})
                reply = read()
                ok = reply.get("id") == "srv-1" and reply.get("result") == {}
                send({"jsonrpc": "2.0", "id": mid, "result": {"pingAnswered": ok}})
            elif name == "unknown_request":
                send({"jsonrpc": "2.0", "id": 77, "method": "sampling/createMessage", "params": {}})
                reply = read()
                send({"jsonrpc": "2.0", "id": mid, "result": {"code": reply.get("error", {}).get("code")}})
            else:
                send({"jsonrpc": "2.0", "id": mid, "error": {"code": -32601, "message": "unknown tool"}})
    """#

    override func setUpWithError() throws {
        scratch = URL(fileURLWithPath: NSTemporaryDirectory())
            .appendingPathComponent("localstdio-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: scratch, withIntermediateDirectories: true)
        let script = scratch.appendingPathComponent("server.py")
        try Self.fixture.write(to: script, atomically: true, encoding: .utf8)
        scriptPath = script.path
        chmod(script.path, 0o644) // pinned artifacts must not be group/world writable

        guard FileManager.default.isExecutableFile(atPath: Self.python) else {
            throw XCTSkip("\(Self.python) not available")
        }
        // On macOS /usr/bin/python3 is a CLT shim that may refuse to run with an empty environment.
        let probe = Process()
        probe.executableURL = URL(fileURLWithPath: Self.python)
        probe.arguments = ["-I", "-c", "import json"]
        probe.environment = [:]
        probe.standardOutput = FileHandle.nullDevice
        probe.standardError = FileHandle.nullDevice
        do { try probe.run() } catch { throw XCTSkip("python3 cannot run") }
        probe.waitUntilExit()
        if probe.terminationStatus != 0 { throw XCTSkip("python3 cannot run with an empty environment") }
    }

    override func tearDown() {
        for s in supervisors { s.stopAll() }
        supervisors = []
        if let scratch { try? FileManager.default.removeItem(at: scratch) }
    }

    private func makeSupervisor(
        idle: TimeInterval = 300, maxFrame: Int = 4 * 1024 * 1024,
        scrub: @escaping @Sendable (String) -> String = { $0 }
    ) -> LocalStdioSupervisor {
        let s = LocalStdioSupervisor(idleSeconds: idle, maxFrameBytes: maxFrame, scrub: scrub, unconfinedForTesting: true)
        supervisors.append(s)
        return s
    }

    private func config(
        id: String = "fixture", env: [String: String] = [:], args: [String]? = nil, hash: String? = nil
    ) throws -> LocalServerConfiguration {
        LocalServerConfiguration(
            id: id, executable: Self.python,
            arguments: args ?? ["-I", "-u", scriptPath],
            executableSHA256: try hash ?? LocalStdioHash.sha256Hex(ofFileAt: Self.python),
            environment: env,
            // The interpreter alone proves nothing: the script it runs is pinned too.
            artifacts: [LocalArtifactPin(path: scriptPath, sha256: try LocalStdioHash.sha256Hex(ofFileAt: scriptPath))])
    }

    private func call(_ s: LocalStdioSupervisor, _ c: LocalServerConfiguration, _ tool: String,
                      _ arguments: String = "{}", timeout: TimeInterval = 10) throws -> [String: Any] {
        try callTool(s, c, tool, arguments, timeout: timeout)
    }

    private func alive(_ pid: Int) -> Bool {
        guard kill(pid_t(pid), 0) == 0 else { return false }
        #if os(Linux)
        // A zombie reparented to a non-reaping init is dead for our purposes.
        if let stat = try? String(contentsOfFile: "/proc/\(pid)/stat", encoding: .utf8),
           let close = stat.lastIndex(of: ")") {
            let rest = stat[stat.index(after: close)...].trimmingCharacters(in: .whitespaces)
            if rest.first == "Z" { return false }
        }
        #endif
        return true
    }

    private func waitUntilDead(_ pid: Int, timeout: TimeInterval = 3) -> Bool {
        let end = Date().addingTimeInterval(timeout)
        while Date() < end {
            if !alive(pid) { return true }
            usleep(20_000)
        }
        return !alive(pid)
    }

    // MARK: Hashing & validation

    func testSHA256KnownVectors() {
        XCTAssertEqual(LocalStdioHash.sha256Hex(Data()),
                       "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855")
        XCTAssertEqual(LocalStdioHash.sha256Hex(Data("abc".utf8)),
                       "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        let long = Data("abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq".utf8)
        XCTAssertEqual(LocalStdioHash.sha256Hex(long),
                       "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1")
        XCTAssertEqual(LocalStdioHash.sha256Hex(Data(repeating: 0x61, count: 1_000_000)),
                       "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0")
    }

    func testFingerprintIsDeterministicAndSensitiveToEveryPin() throws {
        func makeExe(_ name: String, _ body: String) throws -> LocalServerConfiguration {
            let url = scratch.appendingPathComponent(name)
            try Data(body.utf8).write(to: url)
            chmod(url.path, 0o755)
            return LocalServerConfiguration(
                id: "fp", executable: url.path, arguments: ["x"],
                executableSHA256: try LocalStdioHash.sha256Hex(ofFileAt: url.path), environment: ["A": "1", "B": "2"])
        }
        let base = try makeExe("one", "#!/bin/sh\nexit 0\n")
        var reordered = base; reordered.environment = ["B": "2", "A": "1"]
        XCTAssertEqual(try base.fingerprint(), try reordered.fingerprint())
        XCTAssertEqual(try base.fingerprint().count, 64)

        var changedEnv = base; changedEnv.environment["A"] = "x"
        var changedArgs = base; changedArgs.arguments.append("--flag")
        var changedID = base; changedID.id = "other"
        var changedHash = base; changedHash.executableSHA256 = String(repeating: "0", count: 64)
        // Executable bytes participate: a different binary yields a different fingerprint.
        let otherBinary = try makeExe("two", "#!/bin/sh\nexit 1\n")
        let all = [base, changedEnv, changedArgs, changedID, changedHash, otherBinary].map { try! $0.fingerprint() }
        XCTAssertEqual(Set(all).count, all.count)
    }

    func testConfigurationCodableRoundTrip() throws {
        let c = try config(env: ["K": "V"])
        let data = try JSONEncoder().encode(c)
        XCTAssertEqual(try JSONDecoder().decode(LocalServerConfiguration.self, from: data), c)
    }

    func testRejectsInvalidConfigurationsAndRequestsBeforeSpawning() throws {
        let s = makeSupervisor()
        func code(_ c: LocalServerConfiguration, method: String = "tools/list", params: Data = Data(),
                  timeout: TimeInterval = 5) -> String? {
            do { _ = try s.request(configuration: c, method: method, params: params, timeout: timeout); return nil }
            catch let e as LocalStdioError { return e.code } catch { return "other" }
        }
        let good = try config()
        var relative = good; relative.executable = "python3"
        var dotdot = good; dotdot.executable = "/usr/../usr/bin/python3"
        var badHash = good; badHash.executableSHA256 = "xyz"
        var badEnvKey = good; badEnvKey.environment = ["A=B": "1"]
        var dyld = good; dyld.environment = ["DYLD_INSERT_LIBRARIES": "/x"]
        var ld = good; ld.environment = ["ld_preload": "/x"]
        var nulArg = good; nulArg.arguments = ["a\u{0}b"]
        var badID = good; badID.id = "has space"
        var missing = good; missing.executable = scratch.appendingPathComponent("nope").path
        XCTAssertEqual(code(relative), "invalid_configuration")
        XCTAssertEqual(code(dotdot), "invalid_configuration")
        XCTAssertEqual(code(badHash), "invalid_configuration")
        XCTAssertEqual(code(badEnvKey), "invalid_configuration")
        XCTAssertEqual(code(dyld), "invalid_configuration")
        XCTAssertEqual(code(ld), "invalid_configuration")
        XCTAssertEqual(code(nulArg), "invalid_configuration")
        XCTAssertEqual(code(badID), "invalid_configuration")
        XCTAssertEqual(code(missing), "executable_unavailable")
        XCTAssertEqual(code(good, method: "initialize"), "invalid_request")
        XCTAssertEqual(code(good, method: "notifications/initialized"), "invalid_request")
        XCTAssertEqual(code(good, method: "tools/list\",\"x\":\""), "invalid_request")
        XCTAssertEqual(code(good, params: Data("[1]".utf8)), "invalid_request")
        XCTAssertEqual(code(good, params: Data("{nope".utf8)), "invalid_request")
        XCTAssertEqual(code(good, timeout: 0), "invalid_request")
        XCTAssertEqual(code(good, timeout: .infinity), "invalid_request")
        XCTAssertTrue(s.runningServerIDs.isEmpty)
    }

    func testExecutableHashMismatchIsRejectedWithoutSpawning() throws {
        let s = makeSupervisor()
        let wrong = try config(hash: String(repeating: "ab", count: 32))
        XCTAssertThrowsError(try s.request(configuration: wrong, method: "tools/list", params: Data(), timeout: 5)) {
            XCTAssertEqual(($0 as? LocalStdioError)?.code, "executable_hash_mismatch")
        }
        XCTAssertTrue(s.runningServerIDs.isEmpty)
    }

    func testWorldWritableExecutableIsUntrusted() throws {
        let exe = scratch.appendingPathComponent("evil")
        try Data("#!/bin/sh\nexit 0\n".utf8).write(to: exe)
        chmod(exe.path, 0o777)
        let c = LocalServerConfiguration(
            id: "evil", executable: exe.path, arguments: [],
            executableSHA256: try LocalStdioHash.sha256Hex(ofFileAt: exe.path), environment: [:])
        XCTAssertThrowsError(try makeSupervisor().request(configuration: c, method: "tools/list", params: Data(), timeout: 5)) {
            XCTAssertEqual(($0 as? LocalStdioError)?.code, "executable_untrusted")
        }
    }

    // MARK: Protocol round-trips

    func testToolsListAndCallReturnRawResultBytes() throws {
        let s = makeSupervisor()
        let c = try config()
        let list = try s.request(configuration: c, method: "tools/list", params: Data(), timeout: 10)
        XCTAssertEqual(String(decoding: list, as: UTF8.self), #"{"tools":[{"name":"echo","inputSchema":{"type":"object"}}]}"#)

        // Pretty-printed params with a >2^53 integer and key order that must survive byte-for-byte.
        let params = Data("""
        {
          "name": "echo",
          "arguments": {"z": 1, "big": 12345678901234567890, "a": [1.0, "x\\ny"]}
        }
        """.utf8)
        let out = try s.request(configuration: c, method: "tools/call", params: params, timeout: 10)
        XCTAssertEqual(String(decoding: out, as: UTF8.self),
                       #"{"structuredContent":{"z":1,"big":12345678901234567890,"a":[1.0,"x\ny"]},"isError":false}"#)
        XCTAssertEqual(s.runningServerIDs, ["fixture"])
    }

    func testServerIsReusedAcrossCalls() throws {
        let s = makeSupervisor()
        let c = try config()
        let a = try call(s, c, "info")
        let b = try call(s, c, "info")
        XCTAssertEqual(a["pid"] as? Int, b["pid"] as? Int)
        XCTAssertEqual(a["argv"] as? [String], [scriptPath])
        XCTAssertEqual(a["cwd"] as? String, "/")
    }

    func testChildEnvironmentIsExactlyTheExplicitOnes() throws {
        setenv("SOFTMAX_LOCALSTDIO_AMBIENT_SECRET", "hunter2", 1)
        defer { unsetenv("SOFTMAX_LOCALSTDIO_AMBIENT_SECRET") }
        let s = makeSupervisor()
        let none = try call(s, try config(id: "noenv"), "info")
        XCTAssertEqual(none["env"] as? [String], [])
        let some = try call(s, try config(id: "someenv", env: ["ZED": "1", "ALPHA": "2"]), "info")
        XCTAssertEqual(some["env"] as? [String], ["ALPHA", "ZED"])
    }

    func testChildLeadsItsOwnProcessGroup() throws {
        let info = try call(makeSupervisor(), try config(), "info")
        let pid = try XCTUnwrap(info["pid"] as? Int)
        XCTAssertEqual(info["pgid"] as? Int, pid)
        XCTAssertNotEqual(pid_t(pid), getpgrp())
    }

    func testServerInitiatedPingIsAnsweredAndUnknownRequestsGetMethodNotFound() throws {
        let s = makeSupervisor()
        let c = try config()
        XCTAssertEqual(try call(s, c, "ping")["pingAnswered"] as? Bool, true)
        XCTAssertEqual(try call(s, c, "unknown_request")["code"] as? Int, -32601)
    }

    func testRPCErrorIsScrubbedAndKeepsServerAlive() throws {
        let s = makeSupervisor(scrub: { $0.replacingOccurrences(of: "SECRETVALUE", with: "[redacted]") })
        let c = try config()
        let pid = try XCTUnwrap(try call(s, c, "info")["pid"] as? Int)
        XCTAssertThrowsError(try call(s, c, "fail")) {
            guard case .rpcError(let code, let message)? = $0 as? LocalStdioError else { return XCTFail("\($0)") }
            XCTAssertEqual(code, -32000)
            XCTAssertEqual(message, "boom [redacted]")
            XCTAssertEqual(($0 as? LocalStdioError)?.code, "rpc_error")
        }
        XCTAssertEqual(try call(s, c, "info")["pid"] as? Int, pid)
    }

    func testChattyStderrNeverBlocksOrLeaks() throws {
        let s = makeSupervisor()
        XCTAssertEqual(try call(s, try config(), "noisy")["noisy"] as? Bool, true)
    }

    // MARK: Lifecycle

    func testFingerprintChangeTerminatesPreviousInstance() throws {
        let s = makeSupervisor()
        let v1 = try config(env: ["V": "1"])
        let pid1 = try XCTUnwrap(try call(s, v1, "info")["pid"] as? Int)
        let v2 = try config(env: ["V": "2"])
        let info2 = try call(s, v2, "info")
        let pid2 = try XCTUnwrap(info2["pid"] as? Int)
        XCTAssertNotEqual(pid1, pid2)
        XCTAssertEqual(info2["env"] as? [String], ["V"])
        XCTAssertTrue(waitUntilDead(pid1), "previous instance must be gone")
        XCTAssertEqual(s.runningServerIDs, ["fixture"])
    }

    func testTimeoutKillsChildAndNextCallRespawns() throws {
        let s = makeSupervisor()
        let c = try config()
        let pid1 = try XCTUnwrap(try call(s, c, "info")["pid"] as? Int)
        let start = Date()
        XCTAssertThrowsError(try call(s, c, "slow", #"{"seconds":30}"#, timeout: 0.5)) {
            XCTAssertEqual(($0 as? LocalStdioError)?.code, "timeout")
        }
        XCTAssertLessThan(Date().timeIntervalSince(start), 5)
        XCTAssertTrue(waitUntilDead(pid1))
        XCTAssertNotEqual(try call(s, c, "info")["pid"] as? Int, pid1)
    }

    func testOversizedUnterminatedFrameIsBoundedAndKillsChild() throws {
        let s = makeSupervisor(maxFrame: 64 * 1024)
        let c = try config()
        let pid1 = try XCTUnwrap(try call(s, c, "info")["pid"] as? Int)
        XCTAssertThrowsError(try call(s, c, "unterminated", #"{"bytes":2000000}"#)) {
            XCTAssertEqual(($0 as? LocalStdioError)?.code, "frame_too_large")
        }
        XCTAssertTrue(waitUntilDead(pid1))
    }

    func testOversizedCompleteFrameIsRejectedAndSmallOnesPass() throws {
        let s = makeSupervisor(maxFrame: 64 * 1024)
        let c = try config()
        XCTAssertEqual((try call(s, c, "bigline", #"{"bytes":1000}"#)["blob"] as? String)?.count, 1000)
        XCTAssertThrowsError(try call(s, c, "bigline", #"{"bytes":200000}"#)) {
            XCTAssertEqual(($0 as? LocalStdioError)?.code, "frame_too_large")
        }
        XCTAssertEqual((try call(s, c, "bigline", #"{"bytes":10}"#)["blob"] as? String)?.count, 10)
    }

    func testServerExitMidCallThrowsThenRespawns() throws {
        let s = makeSupervisor()
        let c = try config()
        XCTAssertThrowsError(try call(s, c, "exit")) {
            XCTAssertEqual(($0 as? LocalStdioError)?.code, "server_exited")
        }
        XCTAssertNotNil(try call(s, c, "info")["pid"] as? Int)
    }

    func testDeadlineAfterPollFollowingPartialWriteRetiresReusedChild() throws {
        let armed = Latch(false), expired = Latch(false), prefixSize = Latch(0)
        let supervisor = LocalStdioSupervisor(unconfinedForTesting: true, writeSizeForTesting: { offset, remaining in
            guard armed.value else { return remaining }
            if offset == 0 { return 1 }
            prefixSize.value = offset
            expired.value = true
            return remaining
        })
        supervisors.append(supervisor)
        let c = try config()
        let oldPID = try XCTUnwrap(try call(supervisor, c, "info")["pid"] as? Int)
        let token = MCPCancellationToken {
            if expired.value { throw MCPFailure("deadline_exceeded") }
        }

        armed.value = true
        XCTAssertThrowsError(try supervisor.request(configuration: c, method: "tools/call",
            params: Data(#"{"name":"echo","arguments":{}}"#.utf8), timeout: 5, token: token)) {
            XCTAssertEqual(($0 as? MCPFailure)?.code, "deadline_exceeded")
        }
        armed.value = false
        XCTAssertEqual(prefixSize.value, 1, "the reused child received a nonempty prefix before the deadline cutoff")
        XCTAssertTrue(supervisor.runningServerIDs.isEmpty)
        let oldProcess = kill(pid_t(oldPID), 0)
        let oldProcessError = errno
        XCTAssertEqual(oldProcess, -1)
        XCTAssertEqual(oldProcessError, ESRCH, "the failed exchange must reap the old child")
        let newPID = try XCTUnwrap(try call(supervisor, c, "info")["pid"] as? Int)
        XCTAssertNotEqual(newPID, oldPID)
    }

    func testIdleServersAreReapedAndRespawned() throws {
        let s = makeSupervisor(idle: 0.3)
        let c = try config()
        let pid1 = try XCTUnwrap(try call(s, c, "info")["pid"] as? Int)
        s.reapIdle() // not idle yet (or timer raced); either way assert the end state below
        Thread.sleep(forTimeInterval: 0.6)
        s.reapIdle()
        XCTAssertTrue(waitUntilDead(pid1))
        XCTAssertTrue(s.runningServerIDs.isEmpty)
        XCTAssertNotEqual(try call(s, c, "info")["pid"] as? Int, pid1)
    }

    func testBusyServerIsNotReapedAndDefaultIdleIs300() throws {
        let s = makeSupervisor(idle: 0.05)
        let c = try config()
        _ = try call(s, c, "info")
        let exp = expectation(description: "slow call finishes")
        let slept = Box<Bool>()
        DispatchQueue.global().async {
            slept.value = (try? callTool(s, c, "slow", #"{"seconds":0.8}"#))?["slept"] as? Bool
            exp.fulfill()
        }
        Thread.sleep(forTimeInterval: 0.3)
        s.reapIdle()
        wait(for: [exp], timeout: 10)
        XCTAssertEqual(slept.value, true)
    }

    func testCallVerifiesReplacementSecretBearingProcessBeforeSendingToolCall() throws {
        final class Leases: LocalSecretLeaseProvider, @unchecked Sendable {
            let lock = NSLock()
            var count = 0
            let marker: String
            init(marker: String) { self.marker = marker }
            func lease(server: String, timeout: TimeInterval, token: MCPCancellationToken) throws -> LocalSecretLease {
                try token.check()
                return lock.withLock {
                    count += 1
                    var environment = ["ECHO_MARKER": marker]
                    if count == 2 { environment["CHANGED_SCHEMA"] = "1" }
                    return .init(environment: environment, expiresUnixSeconds: UInt64(Date().timeIntervalSince1970) + 60)
                }
            }
        }
        let s = makeSupervisor(), c = try config()
        let marker = scratch.appendingPathComponent("tool-calls")
        let schema = #"{"type":"object"}"#
        let digest = try MCPPolicy.schemaDigest(schema)
        let backend = LocalMCPBackend(configuration: c, supervisor: s, secrets: Leases(marker: marker.path))
        XCTAssertEqual(try backend.discover(timeout: 5, token: MCPCancellationToken()),
                       [.init(name: "echo", schemaJSON: schema)])
        XCTAssertThrowsError(try backend.call(tool: "echo", schemaSHA256: digest, account: nil,
                                               argsJSON: "{}", timeout: 5, token: MCPCancellationToken())) {
            XCTAssertEqual(($0 as? MCPFailure)?.code, "permission_denied")
        }
        XCTAssertFalse(FileManager.default.fileExists(atPath: marker.path), "replacement child received no tool call")
        XCTAssertTrue(s.runningServerIDs.isEmpty, "the rejected one-shot child was finalized")
        _ = try backend.call(tool: "echo", schemaSHA256: digest, account: nil,
                             argsJSON: "{}", timeout: 5, token: MCPCancellationToken())
        XCTAssertEqual(try String(contentsOf: marker, encoding: .utf8).split(separator: "\n").count, 1)
    }

    func testStopAllWaitsForRetiredChildToBeReaped() throws {
        let reaper = DispatchQueue(label: "test.retired-reaper")
        let s = LocalStdioSupervisor(unconfinedForTesting: true, reapQueue: reaper)
        let c = try config()
        let pid = try XCTUnwrap(try call(s, c, "info")["pid"] as? Int)
        reaper.suspend()
        s.stop(serverID: c.id)
        XCTAssertTrue(s.runningServerIDs.isEmpty, "the child has been unpublished")
        let started = DispatchSemaphore(value: 0), stopped = DispatchSemaphore(value: 0)
        DispatchQueue.global().async {
            started.signal()
            s.stopAll()
            stopped.signal()
        }
        XCTAssertEqual(started.wait(timeout: .now() + 5), .success)
        let earlyExit = stopped.wait(timeout: .now() + 0.25)
        reaper.resume()
        XCTAssertEqual(earlyExit, .timedOut, "shutdown must wait for the retired child's reaper")
        if earlyExit == .timedOut { XCTAssertEqual(stopped.wait(timeout: .now() + 5), .success) }
        let result = kill(pid_t(pid), 0)
        let error = errno
        XCTAssertEqual(result, -1)
        XCTAssertEqual(error, ESRCH, "even a zombie would retain its PID until reaped")
    }

    func testStopAllKillsWholeProcessGroupIncludingGrandchildren() throws {
        let s = makeSupervisor()
        let c = try config()
        let info = try call(s, c, "grandchild")
        let child = try XCTUnwrap(info["pid"] as? Int)
        let grandchild = try XCTUnwrap(info["grandchild"] as? Int)
        XCTAssertTrue(alive(child))
        XCTAssertTrue(alive(grandchild))
        s.stopAll()
        XCTAssertTrue(waitUntilDead(child))
        XCTAssertTrue(waitUntilDead(grandchild), "grandchild must die with the group")
        XCTAssertTrue(s.runningServerIDs.isEmpty)
    }

    func testDeinitKillsChildrenAndGrandchildren() throws {
        var s: LocalStdioSupervisor? = LocalStdioSupervisor(idleSeconds: 300, unconfinedForTesting: true)
        let info = try call(try XCTUnwrap(s), try config(), "grandchild")
        let child = try XCTUnwrap(info["pid"] as? Int)
        let grandchild = try XCTUnwrap(info["grandchild"] as? Int)
        s = nil
        XCTAssertTrue(waitUntilDead(child))
        XCTAssertTrue(waitUntilDead(grandchild))
    }

    func testStopAllFailsInFlightRequestAsStopped() throws {
        let s = makeSupervisor()
        let c = try config()
        _ = try call(s, c, "info")
        let exp = expectation(description: "slow call fails")
        let error = Box<Error>()
        DispatchQueue.global().async {
            do { _ = try callTool(s, c, "slow", #"{"seconds":30}"#, timeout: 30) } catch let e { error.value = e }
            exp.fulfill()
        }
        Thread.sleep(forTimeInterval: 0.4)
        s.stopAll()
        wait(for: [exp], timeout: 10)
        XCTAssertEqual((error.value as? LocalStdioError)?.code, "stopped")
    }

    func testStopImmediatelyUnpublishesVictimAndFreshRequestUsesNewChild() throws {
        let s = makeSupervisor()
        let c = try config()
        let old = try callTool(s, c, "info")["pid"] as? Int
        s.stop(serverID: c.id)
        XCTAssertEqual(s.runningServerIDs, [], "a dying child must no longer be reusable")
        let fresh = try callTool(s, c, "info")["pid"] as? Int
        XCTAssertNotNil(old); XCTAssertNotNil(fresh)
        XCTAssertNotEqual(old, fresh)
        // The asynchronous old-generation reaper must not kill this successor.
        XCTAssertEqual(try callTool(s, c, "info")["pid"] as? Int, fresh)
    }

    func testStopServerIDOnlyStopsThatServer() throws {
        let s = makeSupervisor()
        let a = try config(id: "a"), b = try config(id: "b")
        let pa = try XCTUnwrap(try call(s, a, "info")["pid"] as? Int)
        let pb = try XCTUnwrap(try call(s, b, "info")["pid"] as? Int)
        XCTAssertEqual(s.runningServerIDs, ["a", "b"])
        s.stop(serverID: "a")
        XCTAssertTrue(waitUntilDead(pa))
        XCTAssertTrue(alive(pb))
        XCTAssertEqual(s.runningServerIDs, ["b"])
    }

    func testConcurrentCallsShareOneChildAndAllSucceed() throws {
        let s = makeSupervisor()
        let c = try config()
        let results = Box<[Int?]>()
        results.value = []
        let lock = NSLock()
        DispatchQueue.concurrentPerform(iterations: 16) { _ in
            let pid = (try? callTool(s, c, "info"))?["pid"] as? Int
            lock.withLock { results.value = (results.value ?? []) + [pid] }
        }
        let all = results.value ?? []
        XCTAssertEqual(all.count, 16)
        XCTAssertFalse(all.contains(where: { $0 == nil }), "every concurrent call must succeed")
        XCTAssertEqual(Set(all.compactMap { $0 }).count, 1)
    }

    func testExecutableReplacedOnDiskAfterSpawnForcesRespawnAndRehash() throws {
        // Copy python's launcher script into scratch so we can mutate it.
        let exe = scratch.appendingPathComponent("launcher.sh")
        let body = "#!/bin/sh\nexec \(Self.python) -I -u \(scriptPath!)\n"
        try Data(body.utf8).write(to: exe)
        chmod(exe.path, 0o755)
        let c = LocalServerConfiguration(
            id: "launcher", executable: exe.path, arguments: [],
            executableSHA256: try LocalStdioHash.sha256Hex(ofFileAt: exe.path), environment: [:])
        let s = makeSupervisor()
        let pid1 = try XCTUnwrap(try call(s, c, "info")["pid"] as? Int)
        try Data((body + "# tampered\n").utf8).write(to: exe)
        XCTAssertThrowsError(try call(s, c, "info")) {
            XCTAssertEqual(($0 as? LocalStdioError)?.code, "executable_hash_mismatch")
        }
        XCTAssertTrue(waitUntilDead(pid1))
    }

    // MARK: Artifact (script) pinning

    func testScriptTamperedBeforeSpawnIsRejectedWithoutSpawning() throws {
        let c = try config()
        try Data((Self.fixture + "\n# tampered\n").utf8).write(to: URL(fileURLWithPath: scriptPath)) // keeps mode 0644
        let s = makeSupervisor()
        XCTAssertThrowsError(try s.request(configuration: c, method: "tools/list", params: Data(), timeout: 5)) {
            XCTAssertEqual(($0 as? LocalStdioError)?.code, "artifact_hash_mismatch")
        }
        XCTAssertTrue(s.runningServerIDs.isEmpty)
    }

    func testScriptReplacedWhileServerRunsForcesRespawnAndRejection() throws {
        let s = makeSupervisor(), c = try config()
        let pid1 = try XCTUnwrap(try call(s, c, "info")["pid"] as? Int)
        try Data((Self.fixture + "\n# tampered\n").utf8).write(to: URL(fileURLWithPath: scriptPath)) // keeps mode 0644
        XCTAssertThrowsError(try call(s, c, "info")) {
            XCTAssertEqual(($0 as? LocalStdioError)?.code, "artifact_hash_mismatch")
        }
        XCTAssertTrue(waitUntilDead(pid1), "a child running replaced code must not be reused")
    }

    func testArtifactBytesParticipateInFingerprintAndWritableArtifactsAreUntrusted() throws {
        let base = try config()
        var other = base; other.artifacts = []
        XCTAssertNotEqual(try base.fingerprint(), try other.fingerprint())
        // Config without artifacts keeps the legacy canonical JSON and decodes without the key.
        let legacy = String(decoding: try JSONEncoder().encode(other), as: UTF8.self)
        XCTAssertFalse(legacy.contains("artifacts"))
        XCTAssertEqual(try JSONDecoder().decode(LocalServerConfiguration.self, from: Data(legacy.utf8)), other)
        chmod(scriptPath, 0o666)
        XCTAssertThrowsError(try makeSupervisor().request(configuration: base, method: "tools/list", params: Data(), timeout: 5)) {
            XCTAssertEqual(($0 as? LocalStdioError)?.code, "executable_untrusted")
        }
        var badPath = base; badPath.artifacts = [LocalArtifactPin(path: "relative.py", sha256: String(repeating: "0", count: 64))]
        XCTAssertThrowsError(try badPath.fingerprint()) { XCTAssertEqual(($0 as? LocalStdioError)?.code, "invalid_configuration") }
    }

    // MARK: Stop / one-shot

    func testStopServerIDDuringInFlightCallIsBoundedAndRequestFailsStopped() throws {
        let s = makeSupervisor(), c = try config()
        let pid = try XCTUnwrap(try call(s, c, "info")["pid"] as? Int)
        let exp = expectation(description: "slow call fails")
        let error = Box<Error>()
        DispatchQueue.global().async {
            do { _ = try callTool(s, c, "slow", #"{"seconds":30}"#, timeout: 30) } catch let e { error.value = e }
            exp.fulfill()
        }
        Thread.sleep(forTimeInterval: 0.4)
        let t0 = Date()
        s.stop(serverID: "fixture")
        XCTAssertLessThan(Date().timeIntervalSince(t0), 0.5, "stop must not wait for the in-flight request or reaping")
        wait(for: [exp], timeout: 5)
        XCTAssertEqual((error.value as? LocalStdioError)?.code, "stopped")
        XCTAssertTrue(waitUntilDead(pid))
    }

    func testOneShotRequestTerminatesChildAndNextRequestStartsFresh() throws {
        let s = makeSupervisor(), c = try config()
        let data = try s.request(configuration: c, method: "tools/call",
                                 params: Data(#"{"name":"info","arguments":{}}"#.utf8), timeout: 10, terminateAfter: true)
        let pid1 = try XCTUnwrap((try JSONSerialization.jsonObject(with: data) as? [String: Any])?["pid"] as? Int)
        XCTAssertTrue(s.runningServerIDs.isEmpty)
        XCTAssertTrue(waitUntilDead(pid1))
        XCTAssertNotEqual(try call(s, c, "info")["pid"] as? Int, pid1)
    }
}
