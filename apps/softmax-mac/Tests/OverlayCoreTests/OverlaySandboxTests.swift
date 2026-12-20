import Foundation
import AppKit
import XCTest
import Darwin
@testable import SoftmaxOverlay
import OverlayWorkerSupport

/// Real JavaScriptCore execution in the isolated executable; Node is not used as a sandbox proof.
final class OverlaySandboxTests: XCTestCase, @unchecked Sendable {
    @MainActor
    private final class Displays: OverlayDisplayProvider {
        func activeDisplays() -> [OverlayDisplayDescriptor] {
            [OverlayDisplayDescriptor(displayID: 1, frame: CGRect(x: 0, y: 0, width: 1000, height: 700), scaleMilli: 1000)]
        }
    }

    @MainActor
    func testLiveAdapterEditUndoPacingAndEscapeClear() async throws {
        let adapter = OverlayAdapter(windowManager: OverlayWindowManager(displayProvider: Displays(), observeScreenChanges: false))
        defer { adapter.shutdown() }
        let source = #"{"v":1,"marks":[{"k":"line","pts":[[100,100],[9000,9000]],"w":20}]}"#
        let native: [String: Any] = ["id": "s", "display_id": 1,
            "bounds_milli": ["x": 0, "y": 0, "w": 5000, "h": 5000],
            "format": "marks_v1", "source": source, "sound_cues": false,
            "pace_stream": String(repeating: "a", count: 32), "say_index": 1]
        let wire = try OverlayWireValue.parseJSON(JSONSerialization.data(withJSONObject: native))
        _ = try await adapter.performOverlayOperation("overlay.sketch", payload: wire, owner: "face")
        let runtime = try XCTUnwrap(adapter.sketches["s"])
        XCTAssertEqual(runtime.partIDs, ["p1"])
        XCTAssertFalse(runtime.isFullyRevealed)
        adapter.receiveSpeechPosition(OverlaySpeechPositionEvent(stream: String(repeating: "a", count: 32), chunk: 1,
            item: "spoken", playedMS: 100, positionMS: 100, state: .playing))
        XCTAssertTrue(runtime.isFullyRevealed)
        let before = runtime.document
        let recolor = try OverlayWireValue.parseJSON(#"{"id":"s","op":"recolor","target_part":"p1","params":[{"name":"tone","value":"coral"}]}"#)
        _ = try adapter.editSketch(recolor, owner: "face")
        XCTAssertEqual(runtime.marks[0].tone, .coral)
        _ = try adapter.editSketch(OverlayWireValue.parseJSON(#"{"id":"s","op":"undo","params":[]}"#), owner: "face")
        XCTAssertEqual(runtime.document, before)
        XCTAssertTrue(adapter.triggerEscapeKillSwitch())
        XCTAssertTrue(adapter.sketches.isEmpty)
        XCTAssertTrue(runtime.marks.isEmpty)
        XCTAssertNil(runtime.rootLayer?.superlayer)
        XCTAssertTrue(try adapter.state().items.isEmpty)
    }

    private func workerLocations() throws -> (helper: URL, resources: URL) {
        // On macOS CommandLine.arguments[0] is Apple's xctest runner, not the test
        // bundle. SwiftPM places helper products beside the .xctest bundle.
        var location = Bundle(for: OverlaySandboxTests.self).bundleURL
        var executable: URL?
        for _ in 0..<7 {
            let candidate = location.appendingPathComponent("SoftmaxOverlayWorker")
            if FileManager.default.isExecutableFile(atPath: candidate.path) { executable = candidate; break }
            location.deleteLastPathComponent()
        }
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
        return (try XCTUnwrap(executable, "SwiftPM must build the real helper"), root.appendingPathComponent("Resources/Overlay"))
    }

    private func supervisor(testBuildBudgetNanoseconds: UInt64? = nil) throws -> OverlayWorkerSupervisor {
        let locations = try workerLocations()
        return OverlayWorkerSupervisor(unsignedTestHelper: locations.helper, resources: locations.resources,
            testBuildBudgetNanoseconds: testBuildBudgetNanoseconds)
    }

    // Trusted native-test resource injection, not a production guest operation. The real
    // helper, sandbox, authenticated socket and parent watchdog are unchanged.
    private func figureFaultResources(_ body: String) throws -> URL {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("overlay-fault-" + UUID().uuidString)
        try FileManager.default.copyItem(at: workerLocations().resources, to: root)
        try ("var OverlayThree = { build: function() { " + body + " } };")
            .write(to: root.appendingPathComponent("three-parts.js"), atomically: true, encoding: .utf8)
        return root
    }

    func testRealOSFileNetworkSpawnSignalAndMachDenialsBeforeReadiness() async throws {
        // main.swift probes actual file open, TCP connect, UDP send, spawn, parent
        // signal authorization and Mach-service lookup after sandbox entry. Readiness
        // fails closed unless the forbidden operations are denied.
        let data = try await supervisor().build(.sketch, input: "d.line(0,0,100,100);")
        XCTAssertEqual(try OverlaySketchDocument.decodeScriptOutput(data).partIDs, ["p1"])
    }

    func testUTF8ByteLimitAndEscapedTransportAt32768Bytes() async throws {
        let worker = try supervisor()
        let boundary = "//" + String(repeating: "é", count: 16_383)
        XCTAssertEqual(boundary.utf8.count, 32_768)
        let accepted = try await worker.build(.sketch, input: boundary)
        XCTAssertTrue(try OverlaySketchDocument.decodeScriptOutput(accepted).partIDs.isEmpty)
        for input in [boundary + "a", String(repeating: "é", count: 16_385), ""] {
            do { _ = try await worker.build(.sketch, input: input); XCTFail("invalid byte length admitted") }
            catch { XCTAssertEqual(error as? OverlayWorkerFailure, .invalidArgument) }
        }
        let escaped = "//" + String(repeating: "\u{1}", count: 32_766)
        let response = try await worker.build(.sketch, input: escaped)
        XCTAssertTrue(try OverlaySketchDocument.decodeScriptOutput(response).partIDs.isEmpty)
    }

    func test500msFigureWatchdogAndNextBuildRecovery() async throws {
        let resources = try figureFaultResources("while (true) {}")
        defer { try? FileManager.default.removeItem(at: resources) }
        let locations = try workerLocations()
        let worker = OverlayWorkerSupervisor(unsignedTestHelper: locations.helper, resources: resources)
        do { _ = try await worker.build(.figure, input: "[]"); XCTFail("infinite figure build survived") }
        catch { XCTAssertEqual(error as? OverlayWorkerFailure, .deadlineExceeded) }
        let recovered = try await worker.build(.sketch, input: "d.line(0,0,100,100);")
        XCTAssertEqual(try OverlaySketchDocument.decodeScriptOutput(recovered).partIDs, ["p1"])
    }

    func test256MBFigurePhysicalFootprintAndNextBuildRecovery() async throws {
        // Isolate footprint enforcement from the competing wall deadline; the
        // separate infinite-loop proof above uses the production 500 ms budget.
        let resources = try figureFaultResources("globalThis.hold = new Uint8Array(320*1024*1024); hold.fill(7); while (true) {}")
        defer { try? FileManager.default.removeItem(at: resources) }
        let locations = try workerLocations()
        let worker = OverlayWorkerSupervisor(unsignedTestHelper: locations.helper, resources: resources,
            testBuildBudgetNanoseconds: 5_000_000_000)
        do { _ = try await worker.build(.figure, input: "[]"); XCTFail("figure footprint breach survived") }
        catch { XCTAssertEqual(error as? OverlayWorkerFailure, .resourceExhausted) }
        let recovered = try await worker.build(.sketch, input: "d.line(0,0,100,100);")
        XCTAssertEqual(try OverlaySketchDocument.decodeScriptOutput(recovered).partIDs, ["p1"])
    }

    func testTransportRejectsBadPathsAndOversizedFramesWithoutAllocation() throws {
        for path in ["", "a\0b", String(repeating: "é", count: 104)] {
            XCTAssertThrowsError(try OverlayWorkerProtocol.address(path))
        }
        var pair: [Int32] = [-1, -1]
        guard socketpair(AF_UNIX, SOCK_STREAM, 0, &pair) == 0 else { throw OverlayWorkerFailure.unavailable }
        defer { close(pair[0]); close(pair[1]) }
        for fd in pair { OverlayWorkerProtocol.configure(fd) }
        try OverlayWorkerProtocol.writeAll(pair[0], Data([0xff, 0xff, 0xff, 0xff]))
        XCTAssertThrowsError(try OverlayWorkerProtocol.receive(pair[1], cap: 32)) {
            XCTAssertEqual($0 as? OverlayWorkerFailure, .resourceExhausted)
        }
        XCTAssertThrowsError(try OverlayWorkerProtocol.send(pair[0], data: Data(), cap: 32))
        XCTAssertThrowsError(try OverlayWorkerProtocol.readExactly(pair[0], count: -1))
    }

    func testPeerAuthenticationRejectsWrongPIDAndSigningRequirement() throws {
        // socketpair may not provide LOCAL_PEERPID on every Darwin release. A real
        // connected AF_UNIX socket exercises the exact transport used in production.
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent("oa-" + String(UUID().uuidString.prefix(8)))
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: directory) }
        let path = directory.appendingPathComponent("s").path
        let server = socket(AF_UNIX, SOCK_STREAM, 0)
        let client = socket(AF_UNIX, SOCK_STREAM, 0)
        defer { close(server); close(client) }
        guard server >= 0, client >= 0,
              try OverlayWorkerProtocol.withAddress(path, { Darwin.bind(server, $0, $1) }) == 0,
              listen(server, 1) == 0,
              try OverlayWorkerProtocol.withAddress(path, { Darwin.connect(client, $0, $1) }) == 0 else {
            throw OverlayWorkerFailure.unavailable
        }
        let peer = accept(server, nil, nil)
        guard peer >= 0 else { throw OverlayWorkerFailure.unavailable }
        defer { close(peer) }
        XCTAssertNoThrow(try OverlayWorkerProtocol.authenticate(peer, expectedPID: getpid(), requirement: nil))
        for (pid, requirement) in [(getpid() + 1, Optional<String>.none), (getpid(), Optional("identifier \"invalid.overlay.test\""))] {
            XCTAssertThrowsError(try OverlayWorkerProtocol.authenticate(peer, expectedPID: pid, requirement: requirement)) {
                XCTAssertEqual($0 as? OverlayWorkerFailure, .permissionDenied)
            }
        }
    }

    func testBearerTokenRejectsWrongAndTruncatedSessions() throws {
        let token = Data(repeating: 0xa5, count: 32)
        XCTAssertNoThrow(try OverlayWorkerProtocol.authenticateToken(token, expected: token))
        for invalid in [Data(), Data(token.dropLast()), Data(repeating: 0, count: 32), token + Data([0])] {
            XCTAssertThrowsError(try OverlayWorkerProtocol.authenticateToken(invalid, expected: token)) {
                XCTAssertEqual($0 as? OverlayWorkerFailure, .permissionDenied)
            }
        }
    }

    func testJSCNoNetworkFilesystemProcessSurface() async throws {
        let worker = try supervisor()
        let source = """
        for (const key of ['fetch','XMLHttpRequest','WebSocket','require','process','Deno','Bun','readFile','load','importScripts','ObjC','console']) {
          if (typeof globalThis[key] !== 'undefined') throw new Error('ambient authority: '+key);
        }
        if (Object.keys(__host).sort().join(',') !== 'drain,measureText,now') throw new Error('host surface');
        d.line(0,0,10000,10000);
        """
        let data = try await worker.build(.sketch, input: source)
        XCTAssertEqual(try OverlaySketchDocument.decodeScriptOutput(data).partIDs, ["p1"])
    }

    func test50msWallWatchdogKillsInfiniteJSCAndNextBuildRecovers() async throws {
        let worker = try supervisor()
        do {
            _ = try await worker.build(.sketch, input: "while(true) {}")
            XCTFail("infinite loop must be killed")
        } catch { XCTAssertEqual(error as? OverlayWorkerFailure, .deadlineExceeded) }
        let data = try await worker.build(.sketch, input: "d.line(0,0,10000,10000);")
        XCTAssertEqual(try OverlaySketchDocument.decodeScriptOutput(data).partIDs, ["p1"])
    }

    func test64MBPhysicalFootprintKillsAllocationWithoutCrashingParent() async throws {
        // A correct production build may hit either limit first on a slow runner.
        // Keep the real 64 MB process ceiling, but isolate this memory proof from
        // the wall watchdog. The 50 ms default is independently proved above.
        let worker = try supervisor(testBuildBudgetNanoseconds: 5_000_000_000)
        do {
            _ = try await worker.build(.sketch, input: "globalThis.hold = new Uint8Array(96*1024*1024); hold.fill(7); while(true) {}")
            XCTFail("physical footprint breach must be killed")
        } catch { XCTAssertEqual(error as? OverlayWorkerFailure, .resourceExhausted) }
        let data = try await worker.build(.sketch, input: "d.line(0,0,100,100);")
        XCTAssertEqual(try OverlaySketchDocument.decodeScriptOutput(data).partIDs, ["p1"])
    }

    func testRealJSCFigureBuffersAnd32PartCap() async throws {
        let worker = try supervisor()
        let part: [String: Any] = ["part_id": "p1", "kind": "box", "params": []]
        let source = String(decoding: try JSONSerialization.data(withJSONObject: [part]), as: UTF8.self)
        let data = try await worker.build(.figure, input: source)
        XCTAssertEqual(try OverlayThreeKernel.decode(data).parts.first?.vertex_count, 24)
        let overflow = (1...33).map { ["part_id": "p\($0)", "kind": "box", "params": []] as [String: Any] }
        let invalid = String(decoding: try JSONSerialization.data(withJSONObject: overflow), as: UTF8.self)
        let rejection = try await worker.build(.figure, input: invalid)
        let json = try JSONSerialization.jsonObject(with: rejection) as? [String: [String: String]]
        XCTAssertEqual(json?["error"]?["code"], "resource_exhausted")
        let vertexOverflow = #"[{"part_id":"oversized","kind":"sphere","params":[{"name":"segments","value":512},{"name":"rings","value":512}]}]"#
        let vertexRejection = try await worker.build(.figure, input: vertexOverflow)
        XCTAssertThrowsError(try OverlayThreeKernel.decode(vertexRejection)) { error in
            XCTAssertEqual(error as? OverlayThreeError, .resourceExhausted)
        }
    }
}
