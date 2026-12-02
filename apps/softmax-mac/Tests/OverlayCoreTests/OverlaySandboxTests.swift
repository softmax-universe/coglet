import Foundation
import AppKit
import XCTest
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

    private func supervisor() throws -> OverlayWorkerSupervisor {
        var location = URL(fileURLWithPath: CommandLine.arguments[0]).deletingLastPathComponent()
        var executable: URL?
        for _ in 0..<7 {
            let candidate = location.appendingPathComponent("SoftmaxOverlayWorker")
            if FileManager.default.isExecutableFile(atPath: candidate.path) { executable = candidate; break }
            location.deleteLastPathComponent()
        }
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
        return OverlayWorkerSupervisor(unsignedTestHelper: try XCTUnwrap(executable, "SwiftPM must build the real helper"),
                                       resources: root.appendingPathComponent("Resources/Overlay"))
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
        let worker = try supervisor()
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
