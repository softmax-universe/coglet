import AVFoundation
import AudioToolbox
import CoreAudio

/// Bounded opt-in experiment, NOT the production route selector. AVAudioEngine
/// creates a default aggregate when inputNode is materialized after outputNode.
/// Test an owned exact pair only in the soundless reused-host diagnostic. Do not
/// silently generalize input-only/output-only hardware to arbitrary duplex rigs.
final class DiagnosticDuplexRoute {
    struct Endpoint: Equatable {
        let id: AudioDeviceID
        let uid: String
        let hasInput: Bool
        let hasOutput: Bool
    }
    struct Pair {
        let input: Endpoint
        let output: Endpoint
        init(input: Endpoint, output: Endpoint) throws {
            guard input.id != kAudioObjectUnknown, output.id != kAudioObjectUnknown,
                  input.id != output.id, input.uid != output.uid,
                  input.hasInput, !input.hasOutput, !output.hasInput, output.hasOutput else {
                throw FaceAudioError.deviceUnavailable("diagnostic requires distinct input-only/output-only devices")
            }
            self.input = input; self.output = output
        }
        func description(uid: String) -> [String: Any] {
            [kAudioAggregateDeviceUIDKey: uid,
             kAudioAggregateDeviceNameKey: "Face soundless route diagnostic",
             kAudioAggregateDeviceIsPrivateKey: true,
             kAudioAggregateDeviceIsStackedKey: false,
             kAudioAggregateDeviceMainSubDeviceKey: output.uid,
             kAudioAggregateDeviceSubDeviceListKey: [
                [kAudioSubDeviceUIDKey: input.uid, kAudioSubDeviceDriftCompensationKey: true],
                [kAudioSubDeviceUIDKey: output.uid, kAudioSubDeviceDriftCompensationKey: false]]]
        }
        func validate(activeUIDs: [String], fullUIDs: [String]) throws {
            guard activeUIDs.count == 2, Set(activeUIDs) == Set([input.uid, output.uid]),
                  fullUIDs == [input.uid, output.uid] else {
                throw FaceAudioError.deviceUnavailable("diagnostic aggregate membership differs from exact pair")
            }
        }
    }

    let pair: Pair
    let device: AudioDeviceID
    private let destroy: (AudioDeviceID) -> OSStatus
    /// Retain ownership even if create reports an error with a nonzero ID.
    init(pair: Pair,
         create: (CFDictionary, inout AudioDeviceID) -> OSStatus = { AudioHardwareCreateAggregateDevice($0, &$1) },
         destroy: @escaping (AudioDeviceID) -> OSStatus = { AudioHardwareDestroyAggregateDevice($0) },
         validate: ((AudioDeviceID, Pair) throws -> Void)? = nil) throws {
        var id = AudioDeviceID(kAudioObjectUnknown)
        let status = create(pair.description(uid: "com.softmax.coglet.face-route-diagnostic.\(UUID().uuidString)") as CFDictionary, &id)
        do {
            guard status == noErr else { throw FaceAudioError.coreAudio(status) }
            guard id != kAudioObjectUnknown else { throw FaceAudioError.deviceUnavailable("missing diagnostic aggregate") }
            try (validate ?? Self.validateMembership)(id, pair)
        } catch {
            if id != kAudioObjectUnknown { Self.reportDestroy(destroy(id)) }
            throw error
        }
        self.pair = pair; self.device = id; self.destroy = destroy
    }
    deinit { Self.reportDestroy(destroy(device)) }
    private static func reportDestroy(_ status: OSStatus) {
        if status != noErr {
            // Preserve cleanup failures without converting them into route success.
            FileHandle.standardError.write(Data("diagnostic aggregate destroy OSStatus=\(status)\n".utf8))
        }
    }
    private static func address(_ selector: AudioObjectPropertySelector,
                                scope: AudioObjectPropertyScope = kAudioObjectPropertyScopeGlobal) -> AudioObjectPropertyAddress {
        .init(mSelector: selector, mScope: scope, mElement: kAudioObjectPropertyElementMain)
    }
    private static func check(_ status: OSStatus) throws {
        guard status == noErr else { throw FaceAudioError.coreAudio(status) }
    }
    private static func uid(_ id: AudioObjectID) throws -> String {
        var a = address(kAudioDevicePropertyDeviceUID)
        var value: Unmanaged<CFString>?
        var bytes = UInt32(MemoryLayout<Unmanaged<CFString>?>.size)
        try check(AudioObjectGetPropertyData(id, &a, 0, nil, &bytes, &value))
        guard let value else { throw FaceAudioError.deviceUnavailable("missing diagnostic endpoint UID") }
        let uid = value.takeRetainedValue() as String
        guard bytes == UInt32(MemoryLayout<Unmanaged<CFString>?>.size) else { throw FaceAudioError.invalidFormat }
        return uid
    }
    private static func endpoint(_ id: AudioDeviceID) throws -> Endpoint {
        let uid = try uid(id)
        func supports(_ scope: AudioObjectPropertyScope) throws -> Bool {
            var a = address(kAudioDevicePropertyStreams, scope: scope); var n: UInt32 = 0
            try check(AudioObjectGetPropertyDataSize(id, &a, 0, nil, &n))
            guard n % UInt32(MemoryLayout<AudioStreamID>.size) == 0 else { throw FaceAudioError.invalidFormat }
            return n > 0
        }
        return try Endpoint(id: id, uid: uid, hasInput: supports(kAudioDevicePropertyScopeInput),
                            hasOutput: supports(kAudioDevicePropertyScopeOutput))
    }
    private static func defaultInput() throws -> AudioDeviceID {
        var a = address(kAudioHardwarePropertyDefaultInputDevice)
        var id = AudioDeviceID(kAudioObjectUnknown); var n = UInt32(MemoryLayout<AudioDeviceID>.size)
        try check(AudioObjectGetPropertyData(AudioObjectID(kAudioObjectSystemObject), &a, 0, nil, &n, &id))
        guard n == UInt32(MemoryLayout<AudioDeviceID>.size), id != kAudioObjectUnknown else {
            throw FaceAudioError.deviceUnavailable("missing default diagnostic input")
        }
        return id
    }
    static func requested(configuration: AudioConfiguration, environment: [String: String], arguments: [String]) throws -> Bool {
        guard environment["FACE_AUDIO_DIAGNOSTIC_EXACT_PAIR"] == "1" else { return false }
        guard arguments.contains("--diagnose-reused-host-lifecycle"),
              !configuration.echoCancellation, configuration.inputUID == nil,
              configuration.outputUID != nil else {
            throw FaceAudioError.deviceUnavailable("exact-pair experiment requires soundless default-input AEC-off diagnostic")
        }
        return true
    }
    static func make(configuration: AudioConfiguration) throws -> DiagnosticDuplexRoute? {
        guard try requested(configuration: configuration, environment: ProcessInfo.processInfo.environment,
                            arguments: CommandLine.arguments) else { return nil }
        guard let outputUID = configuration.outputUID else { throw FaceAudioError.invalidFormat }
        let inputID = try defaultInput()
        let outputID = try AudioDevices.resolve(outputUID, input: false)
        let pair = try Pair(input: endpoint(inputID), output: endpoint(outputID))
        return try DiagnosticDuplexRoute(pair: pair)
    }
    private static func validateMembership(_ id: AudioDeviceID, _ pair: Pair) throws {
        var a = address(kAudioAggregateDevicePropertyFullSubDeviceList)
        var values: Unmanaged<CFArray>?; var n = UInt32(MemoryLayout<Unmanaged<CFArray>?>.size)
        try check(AudioObjectGetPropertyData(id, &a, 0, nil, &n, &values))
        guard let values else { throw FaceAudioError.deviceUnavailable("missing full diagnostic membership") }
        let full = values.takeRetainedValue() as NSArray
        guard n == UInt32(MemoryLayout<Unmanaged<CFArray>?>.size) else { throw FaceAudioError.invalidFormat }
        guard let uids = full as? [String] else { throw FaceAudioError.invalidFormat }
        a = address(kAudioAggregateDevicePropertyActiveSubDeviceList); n = 0
        try check(AudioObjectGetPropertyDataSize(id, &a, 0, nil, &n))
        guard n == 2 * UInt32(MemoryLayout<AudioDeviceID>.size) else {
            throw FaceAudioError.deviceUnavailable("wrong active diagnostic membership size")
        }
        var active = [AudioDeviceID](repeating: 0, count: 2)
        let expected = n
        try active.withUnsafeMutableBytes {
            try check(AudioObjectGetPropertyData(id, &a, 0, nil, &n, $0.baseAddress!))
        }
        guard n == expected else { throw FaceAudioError.invalidFormat }
        // Active IDs identify AudioSubDevice objects, NOT physical AudioDevices.
        // Resolve their inherited device UID instead of comparing unlike IDs.
        try pair.validate(activeUIDs: active.map { try uid($0) }, fullUIDs: uids)
    }
    @MainActor func bind(engine: AVAudioEngine) throws {
        // Materialize BOTH nodes and disable VP before binding their shared I/O.
        // No formats, graph connections, taps or prepare calls have run yet.
        let input = engine.inputNode; let output = engine.outputNode
        try input.setVoiceProcessingEnabled(false)
        guard !input.isVoiceProcessingEnabled, !output.isVoiceProcessingEnabled else { throw FaceAudioError.aecUnavailable }
        for unit in [input.audioUnit, output.audioUnit] {
            guard let unit else { throw FaceAudioError.deviceUnavailable("missing diagnostic I/O unit") }
            var id = device
            try Self.check(AudioUnitSetProperty(unit, kAudioOutputUnitProperty_CurrentDevice,
                                               kAudioUnitScope_Global, 0, &id, UInt32(MemoryLayout<AudioDeviceID>.size)))
        }
        try validate(engine: engine)
    }
    @MainActor func validate(engine: AVAudioEngine) throws {
        try Self.validateMembership(device, pair)
        for unit in [engine.inputNode.audioUnit, engine.outputNode.audioUnit] {
            guard let unit else { throw FaceAudioError.deviceUnavailable("missing diagnostic I/O unit") }
            var id = AudioDeviceID(kAudioObjectUnknown); var n = UInt32(MemoryLayout<AudioDeviceID>.size)
            try Self.check(AudioUnitGetProperty(unit, kAudioOutputUnitProperty_CurrentDevice,
                                               kAudioUnitScope_Global, 0, &id, &n))
            guard n == UInt32(MemoryLayout<AudioDeviceID>.size), id == device else {
                throw FaceAudioError.deviceUnavailable("diagnostic engine did not retain exact-pair aggregate")
            }
        }
    }
}
