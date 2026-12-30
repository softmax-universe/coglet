import XCTest
import FaceMac
import CogletSurface
import CogletTypes
@testable import SoftmaxCore

final class HandsFreeInputTests: XCTestCase {
    func testSDKPublishesExactlyOneEmptyCaptureMarkerAfterEpochReplacement() throws {
        final class Store: SurfaceLedgerStore {
            var bytes: [UInt8] = [0xa0]
            func load() throws -> [UInt8] { bytes }
            func save(_ bytes: [UInt8]) throws { self.bytes = bytes }
        }
        final class Backend: SurfaceNativeBackend {
            var stops = 0
            func preflight(action: CBORValue, now: UInt64) throws {}
            func begin(action: CBORValue, epoch: UInt64, now: UInt64) throws -> NativeSurfaceResult? { nil }
            func read(operation: String, args: CBORValue, owner: String, now: UInt64) throws -> CBORValue { .map([]) }
            func stop(owner: String?) { stops += 1 }
        }
        let store = Store(), backend = Backend()
        let owner = "coglet:" + String(repeating: "b", count: 64)
        let identity = "surface:" + String(repeating: "a", count: 64)
        let ops = SurfaceOperation.builtins.filter { $0.entry == "speech.control" }
        let grant = EffectiveSurfaceGrant(coglet: owner, operations: Set(ops.map(\.name)),
            resources: ["audio.mic", "audio.speaker"], expires: 10_000_000)
        var epoch: UInt64 = 0, work: UInt64 = 0
        for mode in [SurfaceCaptureMode.pushToTalk, .handsFree, .pushToTalk] {
            let session = try SurfaceSession(identity: identity, boundCoglets: [owner], operations: ops,
                store: store, backend: backend, initialGrants: [grant], captureMode: mode, clock: { 100 },
                correlation: { String(repeating: "c", count: 32) })
            XCTAssertGreaterThan(session.grantEpoch, epoch); epoch = session.grantEpoch
            XCTAssertGreaterThan(session.workEpoch, work); work = session.workEpoch
            try session.start(); _ = session.drain()
            try session.receive(SurfaceWire.encode(.message("hello_reply", .record([
                ("selection", .record([("version", .text("0.1"))])),
                ("correlation_id", .text(String(repeating: "c", count: 32)))])), from: .runtime))
            let messages = try session.drain().map { try SurfaceWire.decode($0, from: .surface) }
            guard case .array(let entries)? = messages.first?["body"]?["entries"] else { return XCTFail("caps") }
            let markers = entries.filter { $0["name"] == .text("speech.hands_free") || $0["name"] == .text("speech.push_to_talk") }
            XCTAssertEqual(markers.count, 1); XCTAssertEqual(markers.first?["name"], .text(mode.rawValue))
            for field in ["events", "reads", "actions", "exclusive"] { XCTAssertEqual(markers.first?[field], .array([])) }
            XCTAssertEqual(markers.first?["schemas"], .map([]))
            try session.close()
        }
        XCTAssertGreaterThanOrEqual(backend.stops, 3)
    }
    func testExplicitModeDecouplesOpenFromPTTState() {
        XCTAssertFalse(SpeechCaptureMode.pushToTalk.isOpen(pttListening: false, handsFreeRunning: true))
        XCTAssertTrue(SpeechCaptureMode.handsFree.isOpen(pttListening: false, handsFreeRunning: true))
        XCTAssertFalse(SpeechCaptureMode.handsFree.isOpen(pttListening: true, handsFreeRunning: false))
        XCTAssertEqual(SpeechCaptureMode.pushToTalk.rawValue, "speech.push_to_talk")
    }
    func testEndpointResetFencesOldAudioAndSilenceDoesNotStart() {
        var input = HandsFreeInput()
        let silence = PCMFrame(samples: Array(repeating: 0, count: 2400), sampleRate: 24000, timestamp: 0)
        XCTAssertFalse(input.accept(silence, operation: 1).started)
        let speech = PCMFrame(samples: Array(repeating: 0.2, count: 2400), sampleRate: 24000, timestamp: 0)
        XCTAssertTrue(input.accept(speech, operation: 1).started)
        input.reset()
        XCTAssertFalse(input.speaking)
        XCTAssertNil(input.accept(silence, operation: 2).utterance)
        XCTAssertTrue(input.accept(speech, operation: 2).started)
    }
}
