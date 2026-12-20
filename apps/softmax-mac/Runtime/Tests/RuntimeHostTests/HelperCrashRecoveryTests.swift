import XCTest
import Darwin
@testable import SoftmaxRuntime

/// S5a named proof: a real SIGKILL against the live `cogletd` child. The test
/// process (standing in for Softmax.app) survives, output halts immediately,
/// state becomes `error` with no automatic recovery, and only an explicit
/// Restart re-establishes authority with a NEW helper process.
final class HelperCrashRecoveryTests: XCTestCase {
    // DispatchSemaphore.wait is noasync even for an immediate probe. Keep the
    // zero-timeout check synchronous; async callers yield between probes.
    private func hasEntered(_ semaphore: DispatchSemaphore) -> Bool {
        semaphore.wait(timeout: .now()) == .success
    }

    /// A wedged actor cannot hold the child past AppKit's final termination
    /// reply. The original cleanup still completes after the actor is released.
    @MainActor func testQuitDeadlineReapsHelperWhileExecutorIsBlocked() async throws {
        #if COGLET_RUNTIME_TEST_HOOKS
        let source = try XCTUnwrap(ProcessInfo.processInfo.environment["SOFTMAX_ECHO_INSTALL"])
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("helper-quit-" + UUID().uuidString.prefix(8))
        defer { try? FileManager.default.removeItem(at: root) }
        try RuntimeHostTests.provision(root, from: source)
        let host = RuntimeHost(directory: root)
        host.automaticallyPolls = false
        await host.start()
        XCTAssertEqual(host.state, .running, host.errorMessage ?? "")
        let helperPID = await host.helperPIDForTesting()
        let pid = try XCTUnwrap(helperPID)
        let entered = DispatchSemaphore(value: 0), release = DispatchSemaphore(value: 0)
        let blocked = Task { await host.blockExecutorForTesting(entered: entered, release: release) }
        // Never block MainActor: the process exit notification and reply run here.
        var isBlocked = false
        for _ in 0..<500 {
            if hasEntered(entered) { isBlocked = true; break }
            try await Task.sleep(for: .milliseconds(10))
        }
        defer { release.signal() }
        XCTAssertTrue(isBlocked)
        var replies = 0
        let coordinator = RuntimeTerminationCoordinator(host: host, bound: .zero, quiesce: {}, finish: {
            replies += 1
            let result = kill(pid, 0), savedErrno = errno
            XCTAssertEqual(result, -1, "helper must be reaped BEFORE the app may exit")
            XCTAssertEqual(savedErrno, ESRCH)
        })
        XCTAssertEqual(coordinator.request(), .terminateLater)
        for _ in 0..<500 where replies == 0 { try await Task.sleep(for: .milliseconds(10)) }
        XCTAssertEqual(replies, 1)
        release.signal()
        await blocked.value
        await coordinator.cleanupTask?.value
        XCTAssertEqual(host.state, .stopped)
        await host.restart()
        XCTAssertEqual(host.state, .stopped, "no spawn after the termination fence")
        #else
        XCTFail("Native acceptance must enable COGLET_RUNTIME_TEST_HOOKS")
        #endif
    }

    @MainActor func testHelperExitHaltsCaptureBeforeBlockedExecutorReturns() async throws {
        #if COGLET_RUNTIME_TEST_HOOKS
        let source = try XCTUnwrap(ProcessInfo.processInfo.environment["SOFTMAX_ECHO_INSTALL"])
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("helper-busy-" + UUID().uuidString.prefix(8))
        defer { try? FileManager.default.removeItem(at: root) }
        try RuntimeHostTests.provision(root, from: source)
        let host = RuntimeHost(directory: root)
        host.automaticallyPolls = false
        var halts = 0, stops = 0
        host.onHelperFault = { halts += 1 }
        host.onStopOutput = { stops += 1 }
        await host.start()
        XCTAssertEqual(host.state, .running, host.errorMessage ?? "")
        let helperPID = await host.helperPIDForTesting()
        let pid = try XCTUnwrap(helperPID)
        let entered = DispatchSemaphore(value: 0), release = DispatchSemaphore(value: 0)
        let blocked = Task { await host.blockExecutorForTesting(entered: entered, release: release) }
        defer { release.signal() }
        var isBlocked = false
        for _ in 0..<500 {
            if hasEntered(entered) { isBlocked = true; break }
            try await Task.sleep(for: .milliseconds(10))
        }
        XCTAssertTrue(isBlocked)
        let stopsBefore = stops
        XCTAssertEqual(kill(pid, SIGKILL), 0)
        // Must reach error and stop native effects without waiting for this
        // actor's semaphore. Only the exit monitor can satisfy this proof.
        try await RuntimeHostTests.waitForState(host, .error)
        XCTAssertEqual(halts, 1)
        XCTAssertGreaterThan(stops, stopsBefore)
        release.signal()
        await blocked.value
        await host.stop()
        host.onHelperFault = nil; host.onStopOutput = nil
        #else
        XCTFail("Native acceptance must enable COGLET_RUNTIME_TEST_HOOKS")
        #endif
    }

    @MainActor func testSIGKILLHelperContainsFaultAndExplicitRestartRecovers() async throws {
        #if COGLET_RUNTIME_TEST_HOOKS
        let source = try XCTUnwrap(ProcessInfo.processInfo.environment["SOFTMAX_ECHO_INSTALL"])
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("helper-crash-" + UUID().uuidString.prefix(8))
        addTeardownBlock { try? FileManager.default.removeItem(at: root) }
        try RuntimeHostTests.provision(root, from: source)
        let host = RuntimeHost(directory: root)
        host.automaticallyPolls = false
        var stops = 0
        var rendered: [String] = []
        var captureHalts = 0
        host.onStopOutput = { stops += 1 }
        host.onHelperFault = { captureHalts += 1 }
        host.onAction = { action in
            if let text = action.text { rendered.append(text) }
            host.complete(action)
        }
        addTeardownBlock { @MainActor in await host.stop(); host.onAction = nil; host.onStopOutput = nil; host.onHelperFault = nil }

        await host.start()
        XCTAssertEqual(host.state, .running, String(describing: host.errorMessage))
        let firstPID = await host.helperPIDForTesting()
        let first = try XCTUnwrap(firstPID)
        // Private runtime directory and socket modes.
        let mode = { (path: String) -> Int in
            (try? FileManager.default.attributesOfItem(atPath: path))?[.posixPermissions] as? Int ?? -1
        }
        XCTAssertEqual(mode(root.path), 0o700)
        if root.appendingPathComponent("run").path.utf8.count <= 96 {
            XCTAssertEqual(mode(root.appendingPathComponent("run").path), 0o700)
            XCTAssertEqual(mode(root.appendingPathComponent("run/s").path) & 0o777, 0o600)
        }
        await host.submitTranscript("Before crash", generation: host.generation)
        XCTAssertEqual(host.state, .running)
        XCTAssertEqual(rendered.last, "Before crash")

        let stopsBefore = stops
        let killed = await host.killHelperForTesting()
        XCTAssertEqual(killed, first)
        try await RuntimeHostTests.waitForState(host, .error)
        XCTAssertEqual(host.state, .error, "helper death must be reported honestly")
        XCTAssertGreaterThan(stops, stopsBefore, "active speech/overlays must halt")
        XCTAssertEqual(captureHalts, 1, "active microphone capture must halt exactly once")
        XCTAssertTrue(host.coglets.allSatisfy { $0.status == .error })
        // The helper is reaped (no zombie/orphan) and the app process is alive.
        let probe = kill(first, 0), probeErrno = errno
        XCTAssertEqual(probe, -1)
        XCTAssertEqual(probeErrno, ESRCH)
        let faultedPID = await host.helperPIDForTesting()
        XCTAssertNil(faultedPID)
        XCTAssertEqual(captureHalts, 1, "no second capture halt after containment")

        // No fake recovery: polling or speech does not resurrect the runtime.
        try await Task.sleep(for: .milliseconds(300))
        await host.poll()
        let renderedBefore = rendered.count
        await host.submitTranscript("Must not render", generation: host.generation)
        XCTAssertEqual(host.state, .error)
        XCTAssertEqual(rendered.count, renderedBefore)

        // Explicit Restart reconciles over a fresh helper and fresh authority.
        await host.restart()
        XCTAssertEqual(host.state, .running, String(describing: host.errorMessage))
        let secondPID = await host.helperPIDForTesting()
        let second = try XCTUnwrap(secondPID)
        XCTAssertNotEqual(second, first)
        await host.submitTranscript("After restart", generation: host.generation)
        XCTAssertEqual(host.state, .running)
        XCTAssertEqual(rendered.last, "After restart")

        // Clean shutdown terminates and reaps the helper: no orphan.
        await host.stopForTermination()
        XCTAssertEqual(kill(second, 0), -1)
        let stoppedPID = await host.helperPIDForTesting()
        XCTAssertNil(stoppedPID)
        XCTAssertEqual(captureHalts, 1, "clean shutdown is not a fault")
        #else
        XCTFail("Native acceptance must enable COGLET_RUNTIME_TEST_HOOKS")
        #endif
    }
}
