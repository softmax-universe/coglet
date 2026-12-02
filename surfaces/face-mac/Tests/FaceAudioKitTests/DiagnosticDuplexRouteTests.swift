import Foundation
import Testing
import CoreAudio
@testable import FaceAudioKit

private func diagnosticPair() throws -> DiagnosticDuplexRoute.Pair {
    try .init(input: .init(id: 94, uid: "usb-input", hasInput: true, hasOutput: false),
              output: .init(id: 79, uid: "lg-output", hasInput: false, hasOutput: true))
}

@Suite struct DiagnosticDuplexRouteTests {
    @Test func normalAECOFFDefaultInputExplicitOutputUsesExactPairWithoutEnvironmentFlag() throws {
        let pair = try diagnosticPair(); var creates = 0; var destroys = 0
        var route = try DiagnosticDuplexRoute.make(
            configuration: .init(outputUID: "lg-output", echoCancellation: false), environment: [:], arguments: [],
            input: { pair.input }, output: { uid in #expect(uid == "lg-output"); return pair.output },
            create: { p in
                creates += 1
                return try .init(pair: p, create: { _, id in id = 303; return noErr },
                                 destroy: { _ in destroys += 1; return noErr }, validate: { _, _ in })
            })
        #expect(creates == 1 && route?.device == 303 && destroys == 0)
        route = nil
        #expect(destroys == 1)
    }
    @Test func defaultAECAndExplicitInputModesDoNotReadOrCreateAggregate() throws {
        for c in [AudioConfiguration(), AudioConfiguration(echoCancellation: false),
                  AudioConfiguration(outputUID: "lg-output"),
                  AudioConfiguration(inputUID: "usb-input", outputUID: "lg-output", echoCancellation: false)] {
            let route = try DiagnosticDuplexRoute.make(configuration: c, environment: [:], arguments: [],
                input: { Issue.record("unexpected default input read"); throw FaceAudioError.invalidFormat },
                output: { _ in Issue.record("unexpected output read"); throw FaceAudioError.invalidFormat },
                create: { _ in Issue.record("unexpected aggregate creation"); throw FaceAudioError.invalidFormat })
            #expect(route == nil)
        }
    }
    @Test func normalModeRejectsAmbiguousPairBeforeCreatingAggregate() throws {
        let pair = try diagnosticPair(); var creates = 0
        #expect(throws: (any Error).self) {
            try DiagnosticDuplexRoute.make(configuration: .init(outputUID: "lg-output", echoCancellation: false),
                environment: [:], arguments: [],
                input: { .init(id: 94, uid: "usb-input", hasInput: true, hasOutput: true) },
                output: { _ in pair.output }, create: { _ in creates += 1; throw FaceAudioError.invalidFormat })
        }
        #expect(creates == 0)
    }
    @Test func retentionGuardIsLazyForNilAndAcceptsOnlyExactValidReadback() throws {
        try AudioDevices.requireRetained(nil, input: false,
            resolve: { _, _ in Issue.record("nil UID resolved"); return 0 },
            read: { _, _ in Issue.record("nil UID materialized unit"); return noErr })
        try AudioDevices.requireRetained("lg-output", input: false,
            resolve: { uid, input in #expect(uid == "lg-output" && !input); return 79 },
            read: { current, _ in current = 79; return noErr })
        let cases: [(AudioDeviceID, UInt32, OSStatus)] = [(153, 4, 0), (79, 0, 0), (79, 4, -1), (0, 4, 0)]
        for (device, bytes, status) in cases {
            #expect(throws: (any Error).self) {
                try AudioDevices.requireRetained("lg-output", input: false, resolve: { _, _ in 79 },
                    read: { current, n in current = device; n = bytes; return status })
            }
        }
    }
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
