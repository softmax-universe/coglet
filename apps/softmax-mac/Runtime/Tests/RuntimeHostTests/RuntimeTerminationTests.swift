import XCTest
import CogletTypes
import CogletSurface
@testable import SoftmaxRuntime

final class RuntimeTerminationTests: XCTestCase {
    private func provision(_ root: URL) throws -> (dir: URL, ledger: URL) {
        let source = try XCTUnwrap(ProcessInfo.processInfo.environment["SOFTMAX_ECHO_INSTALL"])
        let dir = root.appendingPathComponent("good")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        try FileManager.default.createDirectory(at: dir.appendingPathComponent("surface"), withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        let ledger = dir.appendingPathComponent("surface/ledger.cbor")
        try Data(CBORCodec.encodeProfile(.map([]))).write(to: ledger)
        try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: ledger.path)
        try FileManager.default.copyItem(at: URL(fileURLWithPath: source).appendingPathComponent("binding.json"), to: dir.appendingPathComponent("binding.json"))
        var config = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: URL(fileURLWithPath: source).appendingPathComponent("runtime.json"))) as? [String: Any])
        config["wal"] = dir.appendingPathComponent("state.wal").path
        try JSONSerialization.data(withJSONObject: config, options: [.sortedKeys]).write(to: dir.appendingPathComponent("runtime.json"))
        return (dir, ledger)
    }

    private func runningMarker(_ ledger: URL) throws -> Bool {
        guard case .map(let entries) = try CBORCodec.decodeProfile(Array(Data(contentsOf: ledger))),
              case .boolean(let value)? = entries.first(where: { $0.key == "running" })?.value else {
            XCTFail("durable ledger must contain a running marker")
            throw CocoaError(.fileReadCorruptFile)
        }
        return value
    }

    /// Healthy start -> ordinary OS termination -> next launch, against the real
    /// native runtime and the real durable ledger (no reset anywhere).
    @MainActor func testOrdinaryTerminationClosesSurfaceSoNextLaunchStartsClean() async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("runtime-term-" + UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: root) }
        let (dir, ledger) = try provision(root)

        let host = RuntimeHost(directory: dir)
        host.automaticallyPolls = false
        await host.start()
        XCTAssertEqual(host.state, .running, host.errorMessage ?? "")
        XCTAssertTrue(try runningMarker(ledger), "a live healthy runtime holds the durable running marker (what an exit without stop leaves)")
        let helperLog = try String(contentsOf: dir.appendingPathComponent("logs/cogletd.log"), encoding: .utf8)
        XCTAssertTrue(helperLog.contains("local retention restart: retired 0 expired dispatches; receipts retained"),
                      "ordinary start must request retention reconciliation before connecting")

        var quiesced = 0, finished = 0
        let coordinator = RuntimeTerminationCoordinator(host: host, quiesce: { quiesced += 1 }, finish: { finished += 1 })
        XCTAssertEqual(coordinator.request(), .terminateLater)
        XCTAssertEqual(quiesced, 1, "native input/speech stop is synchronous, before any await")
        XCTAssertEqual(coordinator.request(), .terminateLater, "reentrant request joins the pending stop")
        XCTAssertEqual(quiesced, 1)
        for _ in 0..<500 where finished == 0 { try await Task.sleep(for: .milliseconds(10)) }
        XCTAssertEqual(finished, 1, "AppKit is answered exactly once")
        XCTAssertEqual(host.state, .stopped)
        XCTAssertFalse(try runningMarker(ledger), "ordinary termination closes the surface session")
        XCTAssertTrue(FileManager.default.fileExists(atPath: dir.appendingPathComponent("state.wal").path), "WAL preserved")

        // Next launch: plain start, no explicit Restart / local reset.
        let next = RuntimeHost(directory: dir)
        next.automaticallyPolls = false
        await next.start()
        XCTAssertEqual(next.state, .running, next.errorMessage ?? "")

        // Crash/kill still fails closed: the marker a dead process leaves is refused.
        let live = try Data(contentsOf: ledger)
        await next.stop()
        try live.write(to: ledger)
        let afterKill = RuntimeHost(directory: dir)
        afterKill.automaticallyPolls = false
        await afterKill.start()
        XCTAssertEqual(afterKill.state, .error, "crash/kill must remain fail-closed")
        XCTAssertTrue(afterKill.errorMessage?.contains("Unclean surface restart") == true, afterKill.errorMessage ?? "")
        await afterKill.stop()
    }

    @MainActor func testAlreadyStoppedTerminatesImmediately() async {
        let host = RuntimeHost(directory: FileManager.default.temporaryDirectory.appendingPathComponent("runtime-term-none-" + UUID().uuidString))
        let coordinator = RuntimeTerminationCoordinator(host: host, quiesce: {}, finish: { XCTFail("no deferred reply expected") })
        XCTAssertEqual(coordinator.request(), .terminateNow)
    }

    /// Logout during startup waits for the in-flight boot, then closes it.
    @MainActor func testTerminationDuringStartupWaitsAndCloses() async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("runtime-term-boot-" + UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: root) }
        let (dir, ledger) = try provision(root)
        let host = RuntimeHost(directory: dir)
        host.automaticallyPolls = false
        var finished = 0
        let coordinator = RuntimeTerminationCoordinator(host: host, quiesce: {}, finish: { finished += 1 })
        var release: CheckedContinuation<Void, Never>?
        host.afterBootHandoff = { await withCheckedContinuation { release = $0 } }
        let boot = Task { @MainActor in await host.start() }
        for _ in 0..<500 where release == nil { try await Task.sleep(for: .milliseconds(10)) }
        guard let unblock = release else { XCTFail("native boot never reached barrier"); return }
        XCTAssertTrue(try runningMarker(ledger))
        XCTAssertEqual(coordinator.request(), .terminateLater)
        unblock.resume()
        await boot.value
        for _ in 0..<500 where finished == 0 { try await Task.sleep(for: .milliseconds(10)) }
        XCTAssertEqual(finished, 1)
        XCTAssertEqual(host.state, .stopped)
        XCTAssertFalse(try runningMarker(ledger))
    }

    /// The bound releases AppKit even if the stop is still in flight; reply is once.
    @MainActor func testBoundRepliesOnceEvenWhenStopOutlivesIt() async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("runtime-term-bound-" + UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: root) }
        let (dir, _) = try provision(root)
        let host = RuntimeHost(directory: dir)
        host.automaticallyPolls = false
        await host.start()
        var finished = 0
        let coordinator = RuntimeTerminationCoordinator(host: host, bound: .zero, quiesce: {}, finish: { finished += 1 })
        XCTAssertEqual(coordinator.request(), .terminateLater)
        try await Task.sleep(for: .milliseconds(500))
        XCTAssertEqual(finished, 1)
        await host.stop()
    }

    @MainActor func testStoppedRequestLatchesBeforeReentrantQuiesce() {
        let host = RuntimeHost(directory: FileManager.default.temporaryDirectory.appendingPathComponent("runtime-term-reentrant-" + UUID().uuidString))
        var coordinator: RuntimeTerminationCoordinator!
        var quiesced = 0
        coordinator = RuntimeTerminationCoordinator(host: host, quiesce: {
            quiesced += 1
            if quiesced == 1 { XCTAssertEqual(coordinator.request(), .terminateLater) }
        }, finish: { XCTFail("stopped runtime needs no deferred reply") })
        XCTAssertEqual(coordinator.request(), .terminateNow)
        XCTAssertEqual(quiesced, 1, "latch must precede synchronous callbacks")
        XCTAssertEqual(coordinator.request(), .terminateNow)
        XCTAssertEqual(quiesced, 1, "completed request never quiesces twice")
    }

    @MainActor func testTerminationIsLatchedAgainstLaterStartAndRestart() async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("runtime-term-latch-" + UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: root) }
        let (dir, ledger) = try provision(root)
        let host = RuntimeHost(directory: dir)
        host.automaticallyPolls = false
        await host.start()
        var finished = 0
        let coordinator = RuntimeTerminationCoordinator(host: host, quiesce: {}, finish: { finished += 1 })
        XCTAssertEqual(coordinator.request(), .terminateLater)
        for _ in 0..<500 where finished == 0 { try await Task.sleep(for: .milliseconds(10)) }
        XCTAssertEqual(finished, 1)
        let closed = try Data(contentsOf: ledger)
        XCTAssertEqual(coordinator.request(), .terminateNow, "completed request cannot start a second attempt")
        await host.start()
        await host.restart()
        XCTAssertEqual(host.state, .stopped, "no admission after termination latch")
        XCTAssertEqual(try Data(contentsOf: ledger), closed, "termination must not perform operator reset")
        await host.stop()
    }

    @MainActor func testTimeoutWhileBootIsBlockedHasNoSecondReplyOrAdmission() async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("runtime-term-barrier-" + UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: root) }
        let (dir, ledger) = try provision(root)
        let originalLedger = try Data(contentsOf: ledger)
        let host = RuntimeHost(directory: dir)
        host.automaticallyPolls = false
        var release: CheckedContinuation<Void, Never>?
        host.beforeBootHandoff = { await withCheckedContinuation { release = $0 } }
        let boot = Task { @MainActor in await host.start() }
        for _ in 0..<500 where release == nil { try await Task.sleep(for: .milliseconds(10)) }
        guard let unblock = release else { XCTFail("boot never reached controlled barrier"); return }
        var finished = 0
        let coordinator = RuntimeTerminationCoordinator(host: host, bound: .zero, quiesce: {}, finish: { finished += 1 })
        XCTAssertTrue(host.isTransitioning)
        XCTAssertEqual(coordinator.request(), .terminateLater)
        for _ in 0..<500 where finished == 0 { try await Task.sleep(for: .milliseconds(10)) }
        XCTAssertEqual(finished, 1, "timeout replies while boot remains outstanding")
        XCTAssertTrue(host.isTransitioning)
        XCTAssertEqual(coordinator.request(), .terminateNow, "no new attempt after timeout")
        unblock.resume()
        await boot.value
        host.beforeBootHandoff = nil
        // The timeout reply and boot completion do not join the independent
        // native stop. Join its original observer, including the late complete()
        // attempt, before checking cleanup and exactly-once reply invariants.
        // Never repair the outcome by issuing a fallback stop.
        let cleanup = try XCTUnwrap(coordinator.cleanupTask)
        let cleaned = expectation(description: "original termination cleanup completed")
        Task { @MainActor in
            await cleanup.value
            cleaned.fulfill()
        }
        await fulfillment(of: [cleaned], timeout: 5)
        XCTAssertFalse(host.isTransitioning)
        XCTAssertEqual(try Data(contentsOf: ledger), originalLedger, "termination before handoff never opens or resets the ledger")
        XCTAssertEqual(finished, 1, "late completion must not reply a second time")
        XCTAssertEqual(host.state, .stopped)
        await host.start()
        XCTAssertEqual(host.state, .stopped, "startup must remain fenced after bound expires")
        await host.stop()
    }
}
