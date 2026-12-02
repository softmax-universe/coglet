import Foundation
import Testing
import CoreAudio
@testable import FaceAudioKit

private func diagnosticPair() throws -> DiagnosticDuplexRoute.Pair {
    try .init(input: .init(id: 94, uid: "usb-input", hasInput: true, hasOutput: false),
              output: .init(id: 79, uid: "lg-output", hasInput: false, hasOutput: true))
}

@Suite struct DiagnosticDuplexRouteTests {
    @Test func optInIsSoundlessOnlyAndRejectsAECOrExplicitInput() throws {
        let config = AudioConfiguration(outputUID: "lg-output", echoCancellation: false)
        let args = ["face-acoustic", "--diagnose-reused-host-lifecycle"]
        #expect(try !DiagnosticDuplexRoute.requested(configuration: config, environment: [:], arguments: []))
        #expect(try DiagnosticDuplexRoute.requested(configuration: config,
            environment: ["FACE_AUDIO_DIAGNOSTIC_EXACT_PAIR": "1"], arguments: args))
        for c in [AudioConfiguration(outputUID: "lg-output", echoCancellation: true),
                  AudioConfiguration(inputUID: "usb-input", outputUID: "lg-output", echoCancellation: false),
                  AudioConfiguration(echoCancellation: false)] {
            #expect(throws: (any Error).self) {
                try DiagnosticDuplexRoute.requested(configuration: c,
                    environment: ["FACE_AUDIO_DIAGNOSTIC_EXACT_PAIR": "1"], arguments: args)
            }
        }
        #expect(throws: (any Error).self) {
            try DiagnosticDuplexRoute.requested(configuration: config,
                environment: ["FACE_AUDIO_DIAGNOSTIC_EXACT_PAIR": "1"], arguments: ["face-acoustic", "--calibrate-only"])
        }
    }
    @Test func exactPairDescriptionIsPrivateAndNonStacked() throws {
        let pair = try diagnosticPair(); let d = pair.description(uid: "unique-owned-id")
        #expect(d[kAudioAggregateDeviceUIDKey] as? String == "unique-owned-id")
        #expect(d[kAudioAggregateDeviceIsPrivateKey] as? Bool == true)
        #expect(d[kAudioAggregateDeviceIsStackedKey] as? Bool == false)
        #expect(d[kAudioAggregateDeviceMainSubDeviceKey] as? String == "lg-output")
        let members = try #require(d[kAudioAggregateDeviceSubDeviceListKey] as? [[String: Any]])
        #expect(members.count == 2)
        #expect(members[0][kAudioSubDeviceUIDKey] as? String == "usb-input")
        #expect(members[0][kAudioSubDeviceDriftCompensationKey] as? Bool == true)
        #expect(members[1][kAudioSubDeviceUIDKey] as? String == "lg-output")
        #expect(members[1][kAudioSubDeviceDriftCompensationKey] as? Bool == false)
    }
    @Test func rejectsUnknownSameDeviceAndAmbiguousDirections() throws {
        let pair = try diagnosticPair()
        for input in [
            DiagnosticDuplexRoute.Endpoint(id: 0, uid: "usb-input", hasInput: true, hasOutput: false),
            .init(id: 79, uid: "usb-input", hasInput: true, hasOutput: false),
            .init(id: 94, uid: "lg-output", hasInput: true, hasOutput: false),
            .init(id: 94, uid: "usb-input", hasInput: true, hasOutput: true),
            .init(id: 94, uid: "usb-input", hasInput: false, hasOutput: false)] {
            #expect(throws: (any Error).self) { try DiagnosticDuplexRoute.Pair(input: input, output: pair.output) }
        }
        #expect(throws: (any Error).self) {
            try DiagnosticDuplexRoute.Pair(input: pair.input,
                output: .init(id: 79, uid: "lg-output", hasInput: true, hasOutput: true))
        }
    }
    @Test func validatesExactMembershipAndRejectsMissingExtraWrongOrReorderedUIDs() throws {
        let pair = try diagnosticPair()
        try pair.validate(activeUIDs: ["lg-output", "usb-input"], fullUIDs: ["usb-input", "lg-output"])
        let invalidActive = [["usb-input"], ["usb-input", "default-output"],
                             ["usb-input", "lg-output", "default-output"], ["usb-input", "usb-input"]]
        for active in invalidActive {
            #expect(throws: (any Error).self) { try pair.validate(activeUIDs: active, fullUIDs: ["usb-input", "lg-output"]) }
        }
        for uids in [["lg-output", "usb-input"], ["usb-input", "default-output"], ["usb-input"]] {
            #expect(throws: (any Error).self) { try pair.validate(activeUIDs: ["usb-input", "lg-output"], fullUIDs: uids) }
        }
    }
    @Test func createFailureWithAllocatedIDDestroysItOnce() throws {
        var destroyed: [AudioDeviceID] = []; var validations = 0
        #expect(throws: (any Error).self) {
            try DiagnosticDuplexRoute(pair: diagnosticPair(), create: { _, id in id = 300; return -1 },
                destroy: { destroyed.append($0); return noErr }, validate: { _, _ in validations += 1 })
        }
        #expect(destroyed == [300]); #expect(validations == 0)
    }
    @Test func validationFailureDestroysItOnceAndDoesNotReturnRoute() throws {
        var destroyed: [AudioDeviceID] = []
        #expect(throws: (any Error).self) {
            try DiagnosticDuplexRoute(pair: diagnosticPair(), create: { _, id in id = 301; return noErr },
                destroy: { destroyed.append($0); return noErr },
                validate: { _, _ in throw FaceAudioError.deviceUnavailable("bad membership") })
        }
        #expect(destroyed == [301])
    }
    @Test func successfulOwnerDestroysOnlyItsOwnDeviceOnRelease() throws {
        var destroyed: [AudioDeviceID] = []; var createdUID = ""; var validations = 0
        var route: DiagnosticDuplexRoute? = try .init(pair: diagnosticPair(), create: { d, id in
            createdUID = (d as NSDictionary)[kAudioAggregateDeviceUIDKey] as? String ?? ""
            id = 302; return noErr
        }, destroy: { destroyed.append($0); return noErr }, validate: { id, _ in
            #expect(id == 302); validations += 1
        })
        #expect(route?.device == 302 && destroyed.isEmpty && validations == 1)
        #expect(createdUID.hasPrefix("com.softmax.coglet.face-route-diagnostic."))
        route = nil
        #expect(destroyed == [302])
    }
    @Test func missingCreatedIDFailsWithoutDestroyingUnknown() throws {
        var destroys = 0
        #expect(throws: (any Error).self) {
            try DiagnosticDuplexRoute(pair: diagnosticPair(), create: { _, _ in noErr },
                destroy: { _ in destroys += 1; return noErr }, validate: { _, _ in Issue.record("must not validate unknown ID") })
        }
        #expect(destroys == 0)
    }
}
