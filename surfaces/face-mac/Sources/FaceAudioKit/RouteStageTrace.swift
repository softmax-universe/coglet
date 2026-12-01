import AVFoundation
import AudioToolbox
import CoreAudio
import Foundation

/// Opt-in startup diagnostics only. Never materializes a node, sets a device,
/// retries a setter, or reads/writes room PCM. These are AU readbacks, NOT proof
/// of physical I/O; correlate them with an external process-device observer.
enum RouteStageTrace {
    struct Reading: Codable, Equatable {
        let status: OSStatus
        let bytes: UInt32
        let device: AudioDeviceID?
    }
    struct Event: Encodable {
        let kind = "face-audio-route-stage"
        let stage: String
        let wallSeconds: Double
        let running: Bool
        let input: Reading?
        let output: Reading?
    }
    static func reading(_ read: (inout AudioDeviceID, inout UInt32) -> OSStatus) -> Reading {
        var id = AudioDeviceID(kAudioObjectUnknown)
        let expected = UInt32(MemoryLayout<AudioDeviceID>.size)
        var bytes = expected
        let status = read(&id, &bytes)
        return Reading(status: status, bytes: bytes,
                       device: status == noErr && bytes == expected && id != kAudioObjectUnknown ? id : nil)
    }
    private static func reading(unit: AudioUnit?) -> Reading? {
        guard let unit else { return nil }
        return reading { id, bytes in
            AudioUnitGetProperty(unit, kAudioOutputUnitProperty_CurrentDevice,
                                 kAudioUnitScope_Global, 0, &id, &bytes)
        }
    }
    /// Unit suppliers are lazy: disabled tracing must add no node/unit access.
    static func emit(_ stage: String, running: Bool,
                     enabled: Bool = ProcessInfo.processInfo.environment["FACE_AUDIO_ROUTE_TRACE"] == "1",
                     input: () -> AudioUnit? = { nil }, output: () -> AudioUnit? = { nil }) {
        guard enabled else { return }
        let event = Event(stage: stage, wallSeconds: Date().timeIntervalSince1970,
                          running: running, input: reading(unit: input()), output: reading(unit: output()))
        // Diagnostic failures cannot change graph behavior or conceal a start error.
        if let data = try? JSONEncoder().encode(event) {
            try? FileHandle.standardError.write(contentsOf: data + Data([10]))
        }
    }
}
