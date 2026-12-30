import XCTest
import CogletSurface
@testable import SoftmaxRuntime

final class CaptureModeLifecycleTests: XCTestCase {
    @MainActor func testHelperExitWithHandsFreeDoesNotAutomaticallyRelaunch() async throws {
        #if COGLET_RUNTIME_TEST_HOOKS
        let source = try XCTUnwrap(ProcessInfo.processInfo.environment["SOFTMAX_ECHO_INSTALL"])
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("capture-fault-" + UUID().uuidString)
        addTeardownBlock { try? FileManager.default.removeItem(at: root) }
        try RuntimeHostTests.provision(root, from: source)
        let host = RuntimeHost(directory: root)
        host.automaticallyPolls = false
        addTeardownBlock { @MainActor in host.onHelperFault = nil; await host.stop() }
        _ = await host.selectCaptureMode(.handsFree)
        await host.start()
        XCTAssertEqual(host.state, .running, host.errorMessage ?? "")
        var mute: Task<Bool, Never>?
        // The app's fault callback synchronously mutes capture, then schedules
        // this mode selection. Join that exact task rather than sleeping past it.
        host.onHelperFault = { mute = Task { @MainActor in await host.selectCaptureMode(.pushToTalk) } }
        let killed = await host.killHelperForTesting()
        XCTAssertNotNil(killed)
        try await RuntimeHostTests.waitForState(host, .error)
        let selection = try XCTUnwrap(mute)
        let selected = await selection.value
        XCTAssertFalse(selected)
        XCTAssertEqual(host.state, .error, "mute must not clear a helper fault")
        XCTAssertNotNil(host.errorMessage)
        let pid = await host.helperPIDForTesting()
        XCTAssertNil(pid, "only explicit Restart may launch a replacement child")
        let mode = await host.captureModeForTesting()
        XCTAssertEqual(mode, .pushToTalk)
        await host.restart()
        XCTAssertEqual(host.state, .running, host.errorMessage ?? "")
        let replacement = await host.helperPIDForTesting()
        XCTAssertNotNil(replacement)
        XCTAssertNotEqual(replacement, killed)
        #else
        XCTFail("Native acceptance must enable COGLET_RUNTIME_TEST_HOOKS")
        #endif
    }

    @MainActor func testFailedExplicitStartMuteDoesNotRetryBoot() async throws {
        #if COGLET_RUNTIME_TEST_HOOKS
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("capture-start-failure-" + UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: root) }
        let host = RuntimeHost(directory: root)
        _ = await host.selectCaptureMode(.handsFree)
        var mute: Task<Bool, Never>?
        host.onHelperFault = { mute = Task { @MainActor in await host.selectCaptureMode(.pushToTalk) } }
        await host.start() // No installed runtime configuration: expected failure.
        let generation = host.generation
        let selection = try XCTUnwrap(mute)
        let selected = await selection.value
        XCTAssertFalse(selected)
        XCTAssertEqual(host.state, .error)
        XCTAssertEqual(host.generation, generation, "mute cannot retry a failed enable")
        let mode = await host.captureModeForTesting()
        XCTAssertEqual(mode, .pushToTalk)
        host.onHelperFault = nil
        await host.stop()
        #else
        XCTFail("Native acceptance must enable COGLET_RUNTIME_TEST_HOOKS")
        #endif
    }

    @MainActor func testStoppedSelectionOnlyRecordsMode() async throws {
        #if COGLET_RUNTIME_TEST_HOOKS
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("capture-stopped-" + UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: root) }
        let host = RuntimeHost(directory: root)
        let selected = await host.selectCaptureMode(.handsFree)
        XCTAssertFalse(selected)
        XCTAssertEqual(host.state, .stopped)
        XCTAssertEqual(host.generation, 0)
        let mode = await host.captureModeForTesting()
        XCTAssertEqual(mode, .handsFree)
        let pid = await host.helperPIDForTesting()
        XCTAssertNil(pid)
        XCTAssertFalse(FileManager.default.fileExists(atPath: root.path))
        #else
        XCTFail("Native acceptance must enable COGLET_RUNTIME_TEST_HOOKS")
        #endif
    }

    @MainActor func testMuteDuringBusyBootRecordsPushToTalkWithoutRestart() async throws {
        #if COGLET_RUNTIME_TEST_HOOKS
        let source = try XCTUnwrap(ProcessInfo.processInfo.environment["SOFTMAX_ECHO_INSTALL"])
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("capture-busy-" + UUID().uuidString)
        addTeardownBlock { try? FileManager.default.removeItem(at: root) }
        try RuntimeHostTests.provision(root, from: source)
        let host = RuntimeHost(directory: root)
        host.automaticallyPolls = false
        addTeardownBlock { @MainActor in await host.stop() }
        _ = await host.selectCaptureMode(.handsFree)
        var release: CheckedContinuation<Void, Never>?
        host.beforeBootHandoff = { await withCheckedContinuation { release = $0 } }
        let boot = Task { @MainActor in await host.start() }
        for _ in 0..<500 where release == nil { try await Task.sleep(for: .milliseconds(10)) }
        guard let unblock = release else { XCTFail("boot never reached controlled barrier"); return }
        let generation = host.generation
        let selected = await host.selectCaptureMode(.pushToTalk)
        let mode = await host.captureModeForTesting()
        XCTAssertFalse(selected)
        XCTAssertEqual(mode, .pushToTalk, "a refused restart must still retire the hands-free selection")
        XCTAssertEqual(host.generation, generation)
        host.beforeBootHandoff = nil
        unblock.resume()
        await boot.value
        XCTAssertEqual(host.state, .running, host.errorMessage ?? "")
        XCTAssertEqual(host.generation, generation, "selection must not queue an extra boot")
        await host.stop()
        await host.start()
        let nextMode = await host.captureModeForTesting()
        XCTAssertEqual(nextMode, .pushToTalk, "the next explicit start keeps the muted selection")
        XCTAssertEqual(host.state, .running, host.errorMessage ?? "")
        #else
        XCTFail("Native acceptance must enable COGLET_RUNTIME_TEST_HOOKS")
        #endif
    }
}
