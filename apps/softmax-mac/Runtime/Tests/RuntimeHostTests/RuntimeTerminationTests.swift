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
            throw XCTSkip("no running marker")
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
        let boot = Task { @MainActor in await host.start() }
        await Task.yield()
        XCTAssertEqual(coordinator.request(), .terminateLater)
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
}
