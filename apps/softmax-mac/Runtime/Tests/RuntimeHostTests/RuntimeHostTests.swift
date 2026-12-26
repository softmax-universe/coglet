import XCTest
import CogletTypes
import CogletSurface
import SoftmaxCore
import struct SoftmaxAppSurface.AppSurfaceProvisioning
import FaceMac
@testable import SoftmaxRuntime

private struct NativeRuntimeBoundaryFailure: Swift.Error {}

final class RuntimeHostTests: XCTestCase {
    @MainActor static func waitForState(_ host: RuntimeHost, _ state: RuntimeState, seconds: Double = 10) async throws {
        let deadline = Date().addingTimeInterval(seconds)
        while host.state != state, Date() < deadline { try await Task.sleep(for: .milliseconds(10)) }
    }
    @MainActor private static func stopForTeardown(_ host: RuntimeHost) async {
        await host.stop()
        host.onAction = nil
        host.onStopOutput = nil
    }

    static func provision(_ directory: URL, from source: String) throws {
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        try FileManager.default.createDirectory(at: directory.appendingPathComponent("surface"), withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        try Data(CBORCodec.encodeProfile(.map([]))).write(to: directory.appendingPathComponent("surface/ledger.cbor"))
        try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: directory.appendingPathComponent("surface/ledger.cbor").path)
        try FileManager.default.copyItem(at: URL(fileURLWithPath: source).appendingPathComponent("binding.json"), to: directory.appendingPathComponent("binding.json"))
        let data = try Data(contentsOf: URL(fileURLWithPath: source).appendingPathComponent("runtime.json"))
        var config = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        config["wal"] = directory.appendingPathComponent("state.wal").path
        try JSONSerialization.data(withJSONObject: config, options: [.sortedKeys]).write(to: directory.appendingPathComponent("runtime.json"))
    }

    @MainActor func testNativeRuntimeBootsWithMCPManifestAndControlWithoutMCPOnFace() async throws {
        let source = try XCTUnwrap(ProcessInfo.processInfo.environment["SOFTMAX_ECHO_INSTALL"])
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("runtime-mcp-" + UUID().uuidString)
        addTeardownBlock { try? FileManager.default.removeItem(at: root) }
        for needsMCP in [true, false] {
            let directory = root.appendingPathComponent(needsMCP ? "requires-mcp" : "speech-only")
            try Self.provision(directory, from: source)
            let host = RuntimeHost(directory: directory)
            addTeardownBlock { @MainActor in await Self.stopForTeardown(host) }
            let configuration = directory.appendingPathComponent("runtime.json")
            var config = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: configuration)) as? [String: Any])
            var setup = try XCTUnwrap(config["setup"] as? [String: Any])
            var manifest = try XCTUnwrap(setup["manifest"] as? [String: Any])
            var required = try XCTUnwrap(manifest["required_capabilities"] as? [String])
            if needsMCP { required += ["mcp.accounts", "mcp.write_call"] }
            manifest["required_capabilities"] = required
            setup["manifest"] = manifest
            setup["contract_profile"] = "surface-0.2"
            config["setup"] = setup
            let resources = URL(fileURLWithPath: #filePath)
                .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
                .deletingLastPathComponent().appendingPathComponent("../../spec/catalogs")
            config["trusted_extension_catalog"] = ["json": try String(contentsOf: resources.appendingPathComponent("mcp.catalog.v1.json"), encoding: .utf8),
                                                   "sha256": AppSurfaceProvisioning.mcpCatalogPin]
            try JSONSerialization.data(withJSONObject: config).write(to: configuration)
            host.automaticallyPolls = false
            await host.start()
            XCTAssertEqual(host.state, .running, host.errorMessage ?? "")
            XCTAssertNotNil(host.mcpControl())
            let submittedAt = ContinuousClock.now
            await host.submitTranscript("Test Face scheduling", generation: host.generation)
            XCTAssertEqual(host.state, .running, host.errorMessage ?? "")
            if needsMCP {
                XCTAssertGreaterThan(ContinuousClock.now - submittedAt, .seconds(3),
                    "The no-output wait must cross the peer health timeout with background polling disabled")
                XCTAssertTrue(host.actions.isEmpty, "required MCP grants cannot be satisfied by Face")
            } else {
                XCTAssertEqual(host.actions.first?.capability, "speech.speak_chunk")
            }
            await host.stop()
            XCTAssertNil(host.mcpControl())
        }
    }

    @MainActor func testNativeEarlyBoundaryFailureReleasesRuntimeForFreshHost() async throws {
        let source = try XCTUnwrap(ProcessInfo.processInfo.environment["SOFTMAX_ECHO_INSTALL"])
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("runtime-early-failure-" + UUID().uuidString)
        addTeardownBlock { try? FileManager.default.removeItem(at: root) }
        try Self.provision(root, from: source)
        let first = RuntimeHost(directory: root)
        first.automaticallyPolls = false
        addTeardownBlock { @MainActor in await Self.stopForTeardown(first) }
        // Model a throw at the first assertion boundary while the real C ABI
        // runtime is still running. Use exactly the unconditional cleanup below.
        do {
            await first.start()
            XCTAssertEqual(first.state, .running)
            guard first.state == .running else { return }
            first.onAction = { action in first.complete(action, error: "unavailable") }
            throw NativeRuntimeBoundaryFailure()
        } catch is NativeRuntimeBoundaryFailure {
            await Self.stopForTeardown(first)
        }
        XCTAssertEqual(first.state, .stopped)
        XCTAssertNil(first.onAction, "teardown must break the host callback cycle")
        let successor = RuntimeHost(directory: root)
        successor.automaticallyPolls = false
        addTeardownBlock { @MainActor in await Self.stopForTeardown(successor) }
        await successor.start()
        XCTAssertEqual(successor.state, .running, "fresh host must reacquire the actual runtime and ledger lock")
        await Self.stopForTeardown(successor)
    }

    @MainActor func testNativeEchoGuestTrapCaughtPanicAndRestart() async throws {
        let env = ProcessInfo.processInfo.environment
        let source = try XCTUnwrap(env["SOFTMAX_ECHO_INSTALL"])
        let trap = try XCTUnwrap(env["SOFTMAX_TRAP_INSTALL"])
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("runtime-host-" + UUID().uuidString)
        // Registered first: XCTest executes teardown blocks in reverse order,
        // so every async host stop below completes BEFORE evidence/file cleanup.
        addTeardownBlock {
            var returnFromPreservationFailure = false
            if let path = env["SOFTMAX_RUNTIME_DIAGNOSTICS_DIR"] {
                let target = URL(fileURLWithPath: path).appendingPathComponent(root.lastPathComponent)
                do {
                    try FileManager.default.createDirectory(at: target.deletingLastPathComponent(), withIntermediateDirectories: true)
                    try FileManager.default.copyItem(at: root, to: target)
                } catch {
                    XCTFail("Runtime diagnostics copy failed; original retained at \(root.path): \(error)")
                    // Never delete the sole copy of first-failure evidence.
                    returnFromPreservationFailure = true
                }
            }
            if !returnFromPreservationFailure { try? FileManager.default.removeItem(at: root) }
        }
        @MainActor func makeHost(_ subdir: String, from install: String, wireSpeech: Bool = true, automaticallyPolls: Bool = false) async throws -> (host: RuntimeHost, device: RuntimeNativePlaybackDevice, speech: FaceSpeechSink) {
            let dir = root.appendingPathComponent(subdir)
            try Self.provision(dir, from: install)
            let created = RuntimeHost(directory: dir)
            addTeardownBlock { @MainActor in await Self.stopForTeardown(created) }
            created.automaticallyPolls = automaticallyPolls
            #if COGLET_RUNTIME_TEST_HOOKS
            await created.configureTimingForTesting(helperReadyPollMicroseconds: 1_000, settledPollMicroseconds: 500, healthPollInterval: .milliseconds(20))
            #endif
            let dev = RuntimeNativePlaybackDevice()
            let sp = FaceSpeechSink(device: dev)
            if wireSpeech {
                let ptt = PushToTalk(keys: RuntimeNativeKeys(), audio: RuntimeNativeCapture())
                let pl = RuntimeSpeechPlayback(session: FacePlaybackSession(ptt: ptt, speech: sp), synthesis: RuntimeNativeSynthesis())
                created.onStopOutput = { pl.stop() }
                created.onAction = { action in
                    guard let text = action.text, let stream = action.stream, let chunk = action.chunk else {
                        created.complete(action, error: "unavailable"); return
                    }
                    pl.enqueue(text: text, stream: stream, chunk: chunk, final: action.final, deadline: action.deadline) { created.complete(action, error: $0) }
                }
            }
            return (created, dev, sp)
        }
        let (host, device, speech) = try await makeHost("good", from: source)
        let good = host.directory
        func requireRunning(_ checked: RuntimeHost, boundary: String, file: StaticString = #filePath, line: UInt = #line) async throws {
            guard checked.state == .running else {
                #if COGLET_RUNTIME_TEST_HOOKS
                let trace = await checked.diagnosticsForTesting()
                try Data(trace.joined(separator: "\n").utf8).write(to: checked.directory.appendingPathComponent("pump-first-state-failure.log"))
                #endif
                XCTFail("First state failure at \(boundary): \(checked.errorMessage ?? "no error"); no further lifecycle actions", file: file, line: line)
                throw NativeRuntimeBoundaryFailure()
            }
        }
        // XCTest assertions normally continue; stop at the first failed receipt
        // before any subsequent poll, lifecycle action or destructive fixture step.
        func stopOnAssertionFailure(_ checked: RuntimeHost) async throws {
            guard (self.testRun?.totalFailureCount ?? 0) > 0 else { return }
            #if COGLET_RUNTIME_TEST_HOOKS
            let trace = await checked.diagnosticsForTesting()
            try Data(trace.joined(separator: "\n").utf8).write(to: checked.directory.appendingPathComponent("pump-first-assertion-failure.log"))
            #endif
            throw NativeRuntimeBoundaryFailure()
        }
        await host.start()
        try await requireRunning(host, boundary: "initial start")
        XCTAssertEqual(host.coglets.count, 1)
        try await stopOnAssertionFailure(host)
        XCTAssertEqual(host.coglets.first?.version, "1.0")
        try await stopOnAssertionFailure(host)
        let text = "Native Swift SDK → Wasm → speak — 世界"
        let accepted = await host.submitTranscript(text, generation: host.generation)
        XCTAssertTrue(accepted)
        let stale = await host.submitTranscript("stale", generation: host.generation &+ 1)
        XCTAssertFalse(stale)
        try await requireRunning(host, boundary: "after poll or transcript handoff")
        try await requireRunning(host, boundary: "expected running")
        XCTAssertEqual(host.actions.first?.capability, "speech.speak_chunk")
        try await stopOnAssertionFailure(host)
        XCTAssertEqual(host.actions.first?.text, text)
        try await stopOnAssertionFailure(host)
        let firstAction = try XCTUnwrap(host.actions.first)
        XCTAssertNotNil(firstAction.observedAt, "delivery records when the action was accepted")
        func outcome(_ action: RuntimeAction, in directory: URL = good) throws -> CBORValue? {
            let ledger = try CBORCodec.decodeProfile(Array(Data(contentsOf: directory.appendingPathComponent("surface/ledger.cbor"))))
            guard case .text(let encoded) = ledger["records"]?[action.owner + "/" + action.id]?["outcome"],
                  let receipt = Data(base64Encoded: encoded) else { return nil }
            return try CBORCodec.decodeProfile(Array(receipt))
        }
        XCTAssertEqual(device.callbacks.count, 1, "real Wasm output reaches FacePlaybackSession and FaceSpeechSink")
        try await stopOnAssertionFailure(host)
        await host.poll()
        try await requireRunning(host, boundary: "after poll or transcript handoff")
        XCTAssertNil(try outcome(firstAction), "synthesized/scheduled PCM cannot complete the durable action")
        try await stopOnAssertionFailure(host)
        device.renderedFrames = 2; device.callbacks[0]()
        await host.poll()
        try await requireRunning(host, boundary: "after poll or transcript handoff")
        XCTAssertEqual(try outcome(firstAction)?["status"], .text("succeeded"))
        try await stopOnAssertionFailure(host)
        let beforeBarge = host.actions.count
        await host.submitTranscript("Barge this reply", generation: host.generation)
        try await requireRunning(host, boundary: "after poll or transcript handoff")
        XCTAssertEqual(host.actions.count, beforeBarge + 1)
        try await stopOnAssertionFailure(host)
        let interrupted = try XCTUnwrap(host.actions.last)
        let late = try XCTUnwrap(device.callbacks.last)
        host.cancelOutput()
        XCTAssertFalse(speech.active)
        try await stopOnAssertionFailure(host)
        late(); host.complete(interrupted)
        await host.poll()
        try await requireRunning(host, boundary: "after poll or transcript handoff")
        XCTAssertEqual(try outcome(interrupted)?["error"]?["code"], .text("cancelled"))
        try await stopOnAssertionFailure(host)
        let cancelledActionCount = host.actions.count, cancelledCallbackCount = device.callbacks.count
        host.beforeTranscriptHandoff = { host.cancelOutput() }
        let cancelledAccepted = await host.submitTranscript("Submitted before local Stop", generation: host.generation)
        XCTAssertFalse(cancelledAccepted)
        try await requireRunning(host, boundary: "after poll or transcript handoff")
        host.beforeTranscriptHandoff = nil
        await host.poll()
        try await requireRunning(host, boundary: "after poll or transcript handoff")
        XCTAssertEqual(host.actions.count, cancelledActionCount, "older submission must not reopen a newer suspension")
        try await stopOnAssertionFailure(host)
        XCTAssertEqual(device.callbacks.count, cancelledCallbackCount)
        try await stopOnAssertionFailure(host)
        host.cancelOutput()
        await host.poll()
        try await requireRunning(host, boundary: "after poll or transcript handoff")
        // A rendered receipt is terminal even if lifecycle teardown beats the
        // polling task. Exercise the real ledger, not only the output mailbox.
        let stopActionCount = host.actions.count, stopCallbackCount = device.callbacks.count
        await host.submitTranscript("Rendered immediately before stop", generation: host.generation)
        try await requireRunning(host, boundary: "after poll or transcript handoff")
        XCTAssertEqual(host.actions.count, stopActionCount + 1)
        try await stopOnAssertionFailure(host)
        XCTAssertEqual(device.callbacks.count, stopCallbackCount + 1)
        try await stopOnAssertionFailure(host)
        let beforeStop = try XCTUnwrap(host.actions.last)
        XCTAssertEqual(beforeStop.text, "Rendered immediately before stop")
        try await stopOnAssertionFailure(host)
        XCTAssertNil(try outcome(beforeStop))
        try await stopOnAssertionFailure(host)
        device.renderedFrames = 2
        try XCTUnwrap(device.callbacks.last)()
        XCTAssertNil(try outcome(beforeStop), "native receipt has not been reconciled")
        try await stopOnAssertionFailure(host)
        await host.stop() // Deliberately no poll between native callback and stop.
        XCTAssertEqual(try outcome(beforeStop)?["status"], .text("succeeded"))
        try await stopOnAssertionFailure(host)

        // Isolate independent restart, crash-recovery, generation-fencing, and
        // ledger-tamper checks into fresh WAL directories so restarts do not
        // re-replay unrelated prior steps.
        let (restartHost, restartDevice, _) = try await makeHost("restart", from: source)
        await restartHost.start()
        try await requireRunning(restartHost, boundary: "expected running")
        let restartActionCount = restartHost.actions.count, restartCallbackCount = restartDevice.callbacks.count
        await restartHost.submitTranscript("Rendered immediately before restart", generation: restartHost.generation)
        try await requireRunning(restartHost, boundary: "after poll or transcript handoff")
        XCTAssertEqual(restartHost.actions.count, restartActionCount + 1)
        try await stopOnAssertionFailure(restartHost)
        XCTAssertEqual(restartDevice.callbacks.count, restartCallbackCount + 1)
        try await stopOnAssertionFailure(restartHost)
        let beforeRestartReceipt = try XCTUnwrap(restartHost.actions.last)
        XCTAssertEqual(beforeRestartReceipt.text, "Rendered immediately before restart")
        try await stopOnAssertionFailure(restartHost)
        XCTAssertNil(try outcome(beforeRestartReceipt, in: restartHost.directory))
        try await stopOnAssertionFailure(restartHost)
        restartDevice.renderedFrames = 2
        try XCTUnwrap(restartDevice.callbacks.last)()
        XCTAssertNil(try outcome(beforeRestartReceipt, in: restartHost.directory), "native receipt has not been reconciled")
        try await stopOnAssertionFailure(restartHost)
        await restartHost.restart() // Deliberately no poll before restarting either.

        try await requireRunning(restartHost, boundary: "expected running")
        XCTAssertEqual(try outcome(beforeRestartReceipt, in: restartHost.directory)?["status"], .text("succeeded"))
        try await stopOnAssertionFailure(restartHost)
        await restartHost.stop()
        XCTAssertEqual(restartHost.state, .stopped)
        try await stopOnAssertionFailure(restartHost)

        let (helperCrashHost, _, _) = try await makeHost("helper-crash", from: source)
        await helperCrashHost.start()
        try await requireRunning(helperCrashHost, boundary: "helper-crash expected running")
        // No synthetic UI-success path: a real helper SIGKILL becomes an error.
        #if COGLET_RUNTIME_TEST_HOOKS
        await helperCrashHost.killHelperForTesting()
        try await Self.waitForState(helperCrashHost, .error)
        XCTAssertEqual(helperCrashHost.state, .error)
        try await stopOnAssertionFailure(helperCrashHost)
        await helperCrashHost.restart()
        try await requireRunning(helperCrashHost, boundary: "expected running")
        await helperCrashHost.submitTranscript("After helper crash", generation: helperCrashHost.generation)
        try await requireRunning(helperCrashHost, boundary: "after poll or transcript handoff")
        XCTAssertEqual(helperCrashHost.actions.last?.text, "After helper crash")
        try await stopOnAssertionFailure(helperCrashHost)
        #else
        XCTFail("Native acceptance must enable COGLET_RUNTIME_TEST_HOOKS")
        #endif
        await helperCrashHost.stop()
        XCTAssertEqual(helperCrashHost.state, .stopped)
        try await stopOnAssertionFailure(helperCrashHost)

        let (generationHost, _, _) = try await makeHost("generation", from: source)
        await generationHost.start()
        try await requireRunning(generationHost, boundary: "expected running")
        await generationHost.stop()
        let oldGeneration = generationHost.generation
        await generationHost.start()
        try await requireRunning(generationHost, boundary: "expected running")
        let beforeStale = generationHost.actions.count
        let staleAccepted = await generationHost.submitTranscript("Old recognition callback", generation: oldGeneration)
        XCTAssertFalse(staleAccepted)
        try await requireRunning(generationHost, boundary: "after poll or transcript handoff")
        XCTAssertEqual(generationHost.actions.count, beforeStale)
        try await stopOnAssertionFailure(generationHost)
        let beforeRestart = generationHost.generation
        await generationHost.restart()
        try await requireRunning(generationHost, boundary: "expected running")
        let restartAccepted = await generationHost.submitTranscript("Pre-restart callback", generation: beforeRestart)
        XCTAssertFalse(restartAccepted)
        try await requireRunning(generationHost, boundary: "after poll or transcript handoff")
        XCTAssertEqual(generationHost.actions.count, beforeStale)
        try await stopOnAssertionFailure(generationHost)
        #if COGLET_RUNTIME_TEST_HOOKS
        let entered = DispatchSemaphore(value: 0), release = DispatchSemaphore(value: 0)
        let blocking = Task { await generationHost.blockExecutorForTesting(entered: entered, release: release) }
        defer { release.signal() }
        let isBlocked = await withCheckedContinuation { continuation in
            DispatchQueue.global().async {
                continuation.resume(returning: entered.wait(timeout: .now() + 5) == .success)
            }
        }
        guard isBlocked else { XCTFail("Executor barrier not reached"); return }
        let stopping = Task { await generationHost.stop() }
        for _ in 0..<500 where !generationHost.isTransitioning { try await Task.sleep(for: .milliseconds(10)) }
        XCTAssertTrue(generationHost.isTransitioning)
        XCTAssertEqual(generationHost.state, .running)
        var busyAccepted: Bool?
        let submitting = Task { busyAccepted = await generationHost.submitTranscript("Busy", generation: generationHost.generation) }
        for _ in 0..<500 where busyAccepted == nil { try await Task.sleep(for: .milliseconds(1)) }
        XCTAssertFalse(busyAccepted ?? true, "Busy refusal must return without waiting for the blocked executor")
        release.signal(); await blocking.value; await stopping.value
        await submitting.value
        #else
        await generationHost.stop()
        #endif
        let stoppedAccepted = await generationHost.submitTranscript("Stopped", generation: generationHost.generation)
        XCTAssertFalse(stoppedAccepted)

        let (crashHost, _, _) = try await makeHost("crash", from: source, wireSpeech: false)
        let crashDir = crashHost.directory
        await crashHost.start()
        try await requireRunning(crashHost, boundary: "crash host expected running")
        await crashHost.stop()
        // Simulate the exact durable running marker left by a process crash.
        let ledger = crashDir.appendingPathComponent("surface/ledger.cbor")
        let saved = try Data(contentsOf: ledger)
        guard case .map(var entries) = try CBORCodec.decodeProfile(Array(saved)),
              let running = entries.firstIndex(where: { $0.key == "running" }) else {
            return XCTFail("Missing real SDK running marker")
        }
        entries[running].value = .boolean(true)
        try Data(CBORCodec.encodeProfile(.map(entries))).write(to: ledger)
        await crashHost.start()
        XCTAssertEqual(crashHost.state, .error, "Unclean restart must fail closed")
        try await stopOnAssertionFailure(crashHost)
        await crashHost.restart()
        try await requireRunning(crashHost, boundary: "expected running")
        await crashHost.stop()
        // Loss of the entire ledger directory cannot mean a NEW identity.
        try FileManager.default.removeItem(at: crashDir.appendingPathComponent("surface"))
        await crashHost.start()
        XCTAssertEqual(crashHost.state, .error)
        try await stopOnAssertionFailure(crashHost)
        XCTAssertFalse(FileManager.default.fileExists(atPath: ledger.path))
        try await stopOnAssertionFailure(crashHost)
        await crashHost.stop()

        let (faultHost, _, _) = try await makeHost("trap", from: trap, wireSpeech: false, automaticallyPolls: true)
        let bad = faultHost.directory
        func trapJournal() throws -> [CBORValue] {
            let bytes = Array(try Data(contentsOf: bad.appendingPathComponent("state.wal")))
            var records: [CBORValue] = []
            var offset = 0
            while offset < bytes.count {
                guard bytes.count - offset >= 4 else { throw NativeRuntimeBoundaryFailure() }
                let length = bytes[offset..<(offset + 4)].reduce(0) { ($0 << 8) | Int($1) }
                offset += 4
                guard length > 0, length <= bytes.count - offset else { throw NativeRuntimeBoundaryFailure() }
                let frame = try CBORCodec.decodeProfile(Array(bytes[offset..<(offset + length)]))
                if let record = frame["journal"], record != .null {
                    records.append(record)
                } else if case .map(let edits) = frame["journal_delta_v2"] {
                    // This test inspects trap metadata, not filesystem snapshots.
                    // Large ABI records physically factor input/output files;
                    // metadata absent from that basis is a singleton replacement.
                    let keys: Set<String> = ["status", "failure", "actions", "events", "record_hash"]
                    var metadata: [CBORMapEntry] = []
                    for entry in edits {
                        guard keys.contains(entry.key),
                              case .array(let replacement) = entry.value, replacement.count == 1
                        else { continue }
                        metadata.append(CBORMapEntry(entry.key, replacement[0]))
                    }
                    records.append(.map(metadata))
                }
                offset += length
            }
            return records
        }
        await faultHost.start()
        try await requireRunning(faultHost, boundary: "trap host expected running")
        let trapText = "This executes unreachable in the guest"
        await faultHost.submitTranscript(trapText, generation: faultHost.generation)
        let failedAttempts = try trapJournal()
        XCTAssertEqual(failedAttempts.count, 1, "The submitted transcript must execute and record one failed attempt")
        let failed = try XCTUnwrap(failedAttempts.first)
        XCTAssertEqual(failed["status"], .text("aborted"))
        XCTAssertEqual(failed["failure"]?["kind"], .text("trap"))
        XCTAssertEqual(failed["failure"]?["error"]?["message"], .text("Trap(\"Exception: unreachable\")"))
        let helperDiagnostic = try String(contentsOf: bad.appendingPathComponent("logs/cogletd.log"), encoding: .utf8)
        XCTAssertTrue(helperDiagnostic.contains("surface connection: app guest trapped (recorded in WAL)"),
            "The app-only trap policy must close the helper link; a later health timeout is not trap propagation")
        XCTAssertEqual(failed["actions"], .array([]))
        guard case .array(let events) = failed["events"] else { throw NativeRuntimeBoundaryFailure() }
        XCTAssertTrue(events.contains { $0["kind"] == .text("speech.end") && $0["payload"]?["text"] == .text(trapText) })
        XCTAssertEqual(faultHost.state, .error)
        try await stopOnAssertionFailure(faultHost)
        XCTAssertTrue(faultHost.actions.isEmpty)
        try await stopOnAssertionFailure(faultHost)
        await faultHost.restart()
        try await requireRunning(faultHost, boundary: "trap host expected running")
        XCTAssertTrue(faultHost.actions.isEmpty, "Restart must not replay a failed batch")
        try await stopOnAssertionFailure(faultHost)
        await faultHost.stop()
        XCTAssertEqual(try trapJournal(), failedAttempts, "Restart must preserve the trap record without replaying its input")
        try await stopOnAssertionFailure(faultHost)
        XCTAssertTrue(FileManager.default.fileExists(atPath: bad.appendingPathComponent("logs/runtime.log").path))
        try await stopOnAssertionFailure(faultHost)
    }

    @MainActor func testMissingInstallIsErrorAndStopIsSafe() async {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("runtime-missing-" + UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: root) }
        let host = RuntimeHost(directory: root)
        await host.start()
        XCTAssertEqual(host.state, .error)
        XCTAssertNotNil(host.errorMessage)
        await host.stop()
        XCTAssertEqual(host.state, .stopped)
    }
}
