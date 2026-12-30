import XCTest
import CogletSurface
@testable import SoftmaxRuntime

final class CaptureModeLifecycleTests: XCTestCase {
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
