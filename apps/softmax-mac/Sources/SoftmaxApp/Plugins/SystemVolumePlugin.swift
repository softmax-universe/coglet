import AudioToolbox
import CoreAudio
import Foundation
import SoftmaxCore

/// Narrow HAL seam: tests exercise the real controller without changing the host's sound.
@MainActor protocol SystemVolumeDevice {
    func defaultOutput() -> AudioObjectID?
    func isSettable(_ device: AudioObjectID, _ selector: AudioObjectPropertySelector) -> Bool
    func level(_ device: AudioObjectID) -> Float32?
    func muted(_ device: AudioObjectID) -> UInt32?
    func setLevel(_ device: AudioObjectID, _ value: Float32) -> Bool
    func setMuted(_ device: AudioObjectID, _ value: UInt32) -> Bool
}

/// Uses CoreAudio on one captured output device, including when the default changes mid-call.
/// A numeric value alone is not evidence of software volume support (HDMI may return one).
@MainActor final class SystemVolumeController: VolumeControlling {
    private let device: any SystemVolumeDevice

    init(device: (any SystemVolumeDevice)? = nil) { self.device = device ?? HALSystemVolumeDevice() }

    func run(_ change: VolumeChange, within limit: Duration) async -> VolumeOutcome {
        guard let output = device.defaultOutput() else { return .failed }
        // Preflight *all* requested properties before either setter. Read-only or absent
        // controls must never turn a combined request into a partial change.
        let canLevel = device.isSettable(output, kAudioHardwareServiceDeviceProperty_VirtualMainVolume)
        let canMute = device.isSettable(output, kAudioDevicePropertyMute)
        guard (change.level == nil || canLevel), (change.muted == nil || canMute),
              change != VolumeChange() || canLevel else { return .noVolumeControl }
        if let level = change.level, !(0...100).contains(level) { return .failed }
        // Check readable state before writing too: a broken driver must not cause a
        // combined request to mutate one setting before discovering the other is absent.
        guard change.level == nil || device.level(output) != nil,
              change.muted == nil || device.muted(output) != nil else { return .failed }
        if let level = change.level {
            guard device.setLevel(output, Float32(level) / 100) else { return .failed }
        }
        if let muted = change.muted {
            guard device.setMuted(output, muted ? 1 : 0) else { return .failed }
        }
        let level = device.level(output)
        let muted = device.muted(output)
        if let level, !level.isFinite || !(0...1).contains(level) { return .failed }
        if let muted, muted > 1 { return .failed }
        guard (change.level == nil || level != nil), (change.muted == nil || muted != nil),
              change != VolumeChange() || level != nil else { return .failed }
        return .settings(VolumeSettings(level: level.map { Int(($0 * 100).rounded()) }, muted: muted.map { $0 != 0 }))
    }
}

/// Only the system's existing output controls; no capture, permission, or entitlement.
@MainActor final class HALSystemVolumeDevice: SystemVolumeDevice {
    private func address(_ selector: AudioObjectPropertySelector,
                         scope: AudioObjectPropertyScope = kAudioDevicePropertyScopeOutput) -> AudioObjectPropertyAddress {
        .init(mSelector: selector, mScope: scope, mElement: kAudioObjectPropertyElementMain)
    }

    func defaultOutput() -> AudioObjectID? {
        let output: AudioObjectID? = read(AudioObjectID(kAudioObjectSystemObject),
            address(kAudioHardwarePropertyDefaultOutputDevice, scope: kAudioObjectPropertyScopeGlobal))
        return output == AudioObjectID(kAudioObjectUnknown) ? nil : output
    }

    func isSettable(_ device: AudioObjectID, _ selector: AudioObjectPropertySelector) -> Bool {
        var property = address(selector)
        var settable = DarwinBoolean(false)
        return AudioObjectHasProperty(device, &property)
            && AudioObjectIsPropertySettable(device, &property, &settable) == noErr && settable.boolValue
    }

    func level(_ device: AudioObjectID) -> Float32? {
        read(device, address(kAudioHardwareServiceDeviceProperty_VirtualMainVolume))
    }
    func muted(_ device: AudioObjectID) -> UInt32? { read(device, address(kAudioDevicePropertyMute)) }
    func setLevel(_ device: AudioObjectID, _ value: Float32) -> Bool {
        write(device, address(kAudioHardwareServiceDeviceProperty_VirtualMainVolume), value)
    }
    func setMuted(_ device: AudioObjectID, _ value: UInt32) -> Bool {
        write(device, address(kAudioDevicePropertyMute), value)
    }

    private func read<Value: ExpressibleByIntegerLiteral>(_ device: AudioObjectID,
                                                         _ property: AudioObjectPropertyAddress) -> Value? {
        var property = property
        guard AudioObjectHasProperty(device, &property) else { return nil }
        var value: Value = 0
        var size = UInt32(MemoryLayout<Value>.size)
        let status = withUnsafeMutablePointer(to: &value) {
            AudioObjectGetPropertyData(device, &property, 0, nil, &size, $0)
        }
        return status == noErr && size == MemoryLayout<Value>.size ? value : nil
    }

    private func write<Value>(_ device: AudioObjectID, _ property: AudioObjectPropertyAddress, _ value: Value) -> Bool {
        var property = property
        var value = value
        return withUnsafePointer(to: &value) {
            AudioObjectSetPropertyData(device, &property, 0, nil, UInt32(MemoryLayout<Value>.size), $0) == noErr
        }
    }
}
