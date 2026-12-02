import AVFoundation
import AudioToolbox
import CoreAudio

public struct AudioDevice: Equatable, Sendable {
    public let uid: String
    public let name: String
    public let hasInput: Bool
    public let hasOutput: Bool
}

struct DeviceSelectionError: Error, CustomStringConvertible {
    let operation: String
    let uid: String
    let status: OSStatus
    var diagnostic: String? = nil
    var description: String {
        let base = "CoreAudio \(operation) [\(uid)]: OSStatus \(status)"
        return diagnostic.map { base + " (" + $0 + ")" } ?? base
    }
}

/// Setter failures accepted only after the requested route was read back.
/// The acoustic harness drains this into each trial row so none are hidden.
public enum RouteSetterRecoveries {
    private static let lock = NSLock()
    nonisolated(unsafe) private static var items: [String] = []
    // Bounded: production Face never drains, so keep only the newest entries.
    static func record(_ item: String) {
        lock.lock(); items.append(item)
        if items.count > 256 { items.removeFirst(items.count - 256) }
        lock.unlock()
    }
    static func snapshot() -> [String] { lock.lock(); defer { lock.unlock() }; return items }
    public static func drain() -> [String] {
        lock.lock(); defer { lock.unlock() }
        let out = items; items = []; return out
    }
}

public enum AudioDevices {
    private static func address(_ selector: AudioObjectPropertySelector,
                                scope: AudioObjectPropertyScope = kAudioObjectPropertyScopeGlobal)
        -> AudioObjectPropertyAddress {
        AudioObjectPropertyAddress(mSelector: selector, mScope: scope,
                                   mElement: kAudioObjectPropertyElementMain)
    }
    private static func ids() throws -> [AudioDeviceID] {
        var a = address(kAudioHardwarePropertyDevices)
        var size: UInt32 = 0
        try check(AudioObjectGetPropertyDataSize(AudioObjectID(kAudioObjectSystemObject), &a, 0, nil, &size))
        guard size > 0 else { return [] }
        var devices = [AudioDeviceID](repeating: 0, count: Int(size) / MemoryLayout<AudioDeviceID>.size)
        try devices.withUnsafeMutableBytes {
            try check(AudioObjectGetPropertyData(AudioObjectID(kAudioObjectSystemObject), &a, 0, nil, &size, $0.baseAddress!))
        }
        return devices
    }
    private static func text(_ id: AudioDeviceID, _ selector: AudioObjectPropertySelector) throws -> String {
        var a = address(selector)
        var result: Unmanaged<CFString>?
        var size = UInt32(MemoryLayout<Unmanaged<CFString>?>.size)
        try check(AudioObjectGetPropertyData(id, &a, 0, nil, &size, &result))
        guard let result else { throw FaceAudioError.deviceUnavailable("missing device property") }
        return result.takeRetainedValue() as String
    }
    private static func supports(_ id: AudioDeviceID, _ scope: AudioObjectPropertyScope) -> Bool {
        var a = address(kAudioDevicePropertyStreams, scope: scope)
        var size: UInt32 = 0
        return AudioObjectGetPropertyDataSize(id, &a, 0, nil, &size) == noErr && size > 0
    }
    public static func list() throws -> [AudioDevice] {
        try ids().map { id in
            AudioDevice(uid: try text(id, kAudioDevicePropertyDeviceUID),
                        name: try text(id, kAudioObjectPropertyName),
                        hasInput: supports(id, kAudioDevicePropertyScopeInput),
                        hasOutput: supports(id, kAudioDevicePropertyScopeOutput))
        }
    }
    // Resolve only the requested UID. Enumerating and querying every device can
    // fail on an unrelated aggregate disappearing during graph teardown.
    // These closures keep the actual qualifier ABI exercised by unit tests.
    typealias PropertyRead = (AudioObjectID, inout AudioObjectPropertyAddress, UInt32,
                             UnsafeRawPointer?, inout UInt32, UnsafeMutableRawPointer) -> OSStatus
    typealias PropertySize = (AudioObjectID, inout AudioObjectPropertyAddress, UInt32,
                             UnsafeRawPointer?, inout UInt32) -> OSStatus
    static func resolve(_ uid: String, input: Bool,
                        read: PropertyRead = { AudioObjectGetPropertyData($0, &$1, $2, $3, &$4, $5) },
                        size: PropertySize = { AudioObjectGetPropertyDataSize($0, &$1, $2, $3, &$4) }) throws -> AudioDeviceID {
        var a = address(kAudioHardwarePropertyTranslateUIDToDevice)
        var qualifier = uid as CFString
        var id = AudioDeviceID(kAudioObjectUnknown)
        var bytes = UInt32(MemoryLayout<AudioDeviceID>.size)
        let status = withUnsafePointer(to: &qualifier) { q in
            read(AudioObjectID(kAudioObjectSystemObject), &a,
                 UInt32(MemoryLayout<CFString>.size), q, &bytes, &id)
        }
        try checkSelection(status, operation: "translate UID", uid: uid)
        guard bytes == UInt32(MemoryLayout<AudioDeviceID>.size), id != kAudioObjectUnknown else {
            throw FaceAudioError.deviceUnavailable(uid)
        }
        var streams = address(kAudioDevicePropertyStreams,
                              scope: input ? kAudioDevicePropertyScopeInput : kAudioDevicePropertyScopeOutput)
        var streamBytes: UInt32 = 0
        try checkSelection(size(id, &streams, 0, nil, &streamBytes), operation: "query target streams", uid: uid)
        guard streamBytes > 0 else { throw FaceAudioError.deviceUnavailable(uid) }
        return id
    }
    // Read-only guard for diagnostics using the system-default input path.
    // A matching physical UID does not make explicit input selection equivalent:
    // materializing inputNode first can change AVAudioEngine's shared I/O unit.
    public static func requireDefaultInput(_ uid: String) throws {
        try requireDefaultInput(resolve(uid, input: true), uid: uid)
    }
    static func requireDefaultInput(_ expected: AudioDeviceID, uid: String,
                                   read: PropertyRead = { AudioObjectGetPropertyData($0, &$1, $2, $3, &$4, $5) }) throws {
        var a = address(kAudioHardwarePropertyDefaultInputDevice)
        var current = AudioDeviceID(kAudioObjectUnknown)
        var bytes = UInt32(MemoryLayout<AudioDeviceID>.size)
        try checkSelection(read(AudioObjectID(kAudioObjectSystemObject), &a, 0, nil, &bytes, &current),
                           operation: "read default input device", uid: uid)
        guard bytes == UInt32(MemoryLayout<AudioDeviceID>.size), current != kAudioObjectUnknown,
              current == expected else {
            throw FaceAudioError.deviceUnavailable("default input differs from expected UID: \(uid)")
        }
    }
    private static func checkSelection(_ status: OSStatus, operation: String, uid: String) throws {
        if status != noErr {
            throw DeviceSelectionError(operation: operation, uid: uid, status: status)
        }
    }
    // Diagnose a failed CurrentDevice write without retrying, changing the
    // route, or allowing a failed diagnostic read to mask the original status.
    static func setDevice(_ requested: AudioDeviceID, uid: String, input: Bool, running: Bool,
                          write: (AudioDeviceID, UInt32) -> OSStatus,
                          read: (inout AudioDeviceID, inout UInt32) -> OSStatus) throws {
        let expected = UInt32(MemoryLayout<AudioDeviceID>.size)
        let status = write(requested, expected)
        guard status != noErr else { return }
        var current = AudioDeviceID(kAudioObjectUnknown)
        var bytes = expected
        let readStatus = read(&current, &bytes)
        // CoreAudio can report kAudioHardwareIllegalOperationError ('nope') even
        // though the AUHAL is left on exactly the requested device. Accept only
        // that status, only when an independent read confirms the requested ID,
        // and record it so every accepted occurrence stays visible in the run log.
        // No retry, no alternate device: any other status or route still throws.
        // Output only: the observed failure is on the output unit; input is unproven.
        if !input, status == kAudioHardwareIllegalOperationError, readStatus == noErr, bytes == expected,
           current == requested {
            RouteSetterRecoveries.record(
                "set output device [\(uid)]: OSStatus \(status) "
                + "route_verified requested=\(requested) current=\(current) running=\(running)")
            return
        }
        let value = readStatus == noErr && bytes == expected && current != kAudioObjectUnknown
            ? String(current) : "unknown"
        throw DeviceSelectionError(operation: input ? "set input device" : "set output device",
            uid: uid, status: status,
            diagnostic: "requested=\(requested) current=\(value) getter_status=\(readStatus) getter_bytes=\(bytes) running=\(running)")
    }
    // A nil UID keeps the engine's system default. Called before VoiceProcessingIO
    // is enabled, because enabling it can replace the underlying AudioUnit.
    public static func select(_ uid: String?, input: Bool, engine: AVAudioEngine) throws {
        guard let uid else { return }
        let id = try resolve(uid, input: input)
        let unit = input ? engine.inputNode.audioUnit : engine.outputNode.audioUnit
        guard let unit else { throw FaceAudioError.deviceUnavailable(uid) }
        try setDevice(id, uid: uid, input: input, running: engine.isRunning,
            write: { requested, bytes in
                var value = requested
                return AudioUnitSetProperty(unit, kAudioOutputUnitProperty_CurrentDevice,
                                            kAudioUnitScope_Global, 0, &value, bytes)
            }, read: { current, bytes in
                AudioUnitGetProperty(unit, kAudioOutputUnitProperty_CurrentDevice,
                                     kAudioUnitScope_Global, 0, &current, &bytes)
            })
    }
    /// Conservative AU retention guard, not independent physical-route proof.
    /// A default aggregate that happens to include the requested device is still
    /// rejected: its membership/direction has not been validated by this path.
    static func requireRetained(_ uid: String?, input: Bool,
                                resolve: (String, Bool) throws -> AudioDeviceID,
                                read: (inout AudioDeviceID, inout UInt32) throws -> OSStatus) throws {
        guard let uid else { return } // never materialize a node for a nil UID
        let expected = try resolve(uid, input)
        var current = AudioDeviceID(kAudioObjectUnknown)
        var bytes = UInt32(MemoryLayout<AudioDeviceID>.size)
        let status = try read(&current, &bytes)
        guard status == noErr, bytes == UInt32(MemoryLayout<AudioDeviceID>.size),
              current == expected, current != kAudioObjectUnknown else {
            throw FaceAudioError.deviceUnavailable("explicit route not retained [\(uid)]: requested=\(expected) observed=\(current) status=\(status) bytes=\(bytes); aggregate/AEC routing unvalidated")
        }
    }
    @MainActor static func requireRetained(_ configuration: AudioConfiguration, engine: AVAudioEngine) throws {
        for (uid, input) in [(configuration.inputUID, true), (configuration.outputUID, false)] {
            try requireRetained(uid, input: input, resolve: { try resolve($0, input: $1) }) { current, bytes in
                let unit = input ? engine.inputNode.audioUnit : engine.outputNode.audioUnit
                guard let unit else { throw FaceAudioError.deviceUnavailable("missing explicit-route unit") }
                return AudioUnitGetProperty(unit, kAudioOutputUnitProperty_CurrentDevice,
                                            kAudioUnitScope_Global, 0, &current, &bytes)
            }
        }
    }
    private static func check(_ status: OSStatus) throws {
        if status != noErr { throw FaceAudioError.coreAudio(status) }
    }
}

public enum MicrophonePermission {
    public static var status: AVAuthorizationStatus { AVCaptureDevice.authorizationStatus(for: .audio) }
    public static func request() async -> Bool { await AVCaptureDevice.requestAccess(for: .audio) }
}
