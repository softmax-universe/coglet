import Testing
import CoreAudio
import Foundation
@testable import FaceAudioKit

@Suite struct RouteStageTraceTests {
    @Test func validReadPreservesDeviceStatusAndSize() {
        var calls = 0
        let value = RouteStageTrace.reading { id, bytes in
            calls += 1
            #expect(id == kAudioObjectUnknown && bytes == 4)
            id = 79
            return noErr
        }
        #expect(value == .init(status: noErr, bytes: 4, device: 79))
        #expect(calls == 1)
    }
    @Test func failedMalformedAndUnknownReadsDoNotInventADevice() {
        let cases: [(OSStatus, UInt32, AudioDeviceID)] =
            [(-50, 4, 79), (noErr, 0, 79), (noErr, 8, 79), (noErr, 4, kAudioObjectUnknown)]
        for (status, size, device) in cases {
            var calls = 0
            let value = RouteStageTrace.reading { id, bytes in
                calls += 1; id = device; bytes = size; return status
            }
            #expect(value.status == status && value.bytes == size && value.device == nil)
            #expect(calls == 1)
        }
    }
    @Test func disabledTraceDoesNotAccessUnitSuppliers() {
        RouteStageTrace.emit("test", running: false, enabled: false,
            input: { Issue.record("disabled input supplier evaluated"); return nil },
            output: { Issue.record("disabled output supplier evaluated"); return nil })
    }
    @Test func eventJSONDistinguishesAbsentUnitAndFailedRead() throws {
        let event = RouteStageTrace.Event(stage: "after-start", wallSeconds: 123,
            running: true, input: nil, output: .init(status: -50, bytes: 4, device: nil))
        let data = try JSONEncoder().encode(event)
        let json = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
        #expect(json["kind"] as? String == "face-audio-route-stage")
        #expect(json["stage"] as? String == "after-start")
        #expect(json["running"] as? Bool == true)
        #expect(json["input"] == nil)
        let output = try #require(json["output"] as? [String: Any])
        #expect(output["status"] as? Int == -50)
        #expect(output["bytes"] as? Int == 4)
        #expect(output["device"] == nil)
    }
}
