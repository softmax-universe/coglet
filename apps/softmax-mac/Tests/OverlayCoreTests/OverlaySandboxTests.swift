import Foundation
import XCTest
@testable import SoftmaxOverlay
import OverlayWorkerSupport

/// Real JavaScriptCore execution in the isolated executable; Node is not used as a sandbox proof.
final class OverlaySandboxTests: XCTestCase, @unchecked Sendable {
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
        d.line([0,0],[10000,10000]);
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
        let data = try await worker.build(.sketch, input: "d.line([0,0],[10000,10000]);")
        XCTAssertEqual(try OverlaySketchDocument.decodeScriptOutput(data).partIDs, ["p1"])
    }

    func test64MBPhysicalFootprintKillsAllocationWithoutCrashingParent() async throws {
        let worker = try supervisor()
        do {
            _ = try await worker.build(.sketch, input: "globalThis.hold = new Uint8Array(96*1024*1024); hold.fill(7); while(true) {}")
            XCTFail("physical footprint breach must be killed")
        } catch { XCTAssertEqual(error as? OverlayWorkerFailure, .resourceExhausted) }
        let data = try await worker.build(.sketch, input: "d.line([0,0],[100,100]);")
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
    }
}
