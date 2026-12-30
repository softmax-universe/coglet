import AudioToolbox
import Combine
import CoreAudio
import Foundation
import SoftmaxCore

/// The voice and text reply choices, whether this Mac can be heard, and the reply being shown.
@MainActor
final class ReplyController: ObservableObject {
    let presenter: ReplyPresenter
    @Published private(set) var modes = ReplyModes()
    /// Called with the previous modes after every change.
    var onModes: ((ReplyModes) -> Void)?
    private let defaults: UserDefaults?
    private var mute: OutputMuteObserver?

    /// Without `defaults` nothing is read or saved.
    init(defaults: UserDefaults?, observesOutput: Bool, presenter: ReplyPresenter? = nil) {
        self.presenter = presenter ?? ReplyPresenter()
        self.defaults = defaults
        modes.voice = defaults?.object(forKey: "voiceReplies") as? Bool ?? false
        modes.text = defaults?.object(forKey: "textReplies") as? Bool ?? true
        if observesOutput {
            let observer = OutputMuteObserver()
            observer.onChange = { [weak self] in self?.outputMuted = $0 }
            observer.start()
            mute = observer
            modes.outputMuted = observer.muted
        }
        self.presenter.modes = modes
    }

    var voice: Bool {
        get { modes.voice }
        set { defaults?.set(newValue, forKey: "voiceReplies"); change { $0.voice = newValue } }
    }
    var text: Bool {
        get { modes.text }
        set { defaults?.set(newValue, forKey: "textReplies"); change { $0.text = newValue } }
    }
    var outputMuted: Bool {
        get { modes.outputMuted }
        set { change { $0.outputMuted = newValue } }
    }
    private func change(_ edit: (inout ReplyModes) -> Void) {
        let old = modes
        var next = old
        edit(&next)
        guard next != old else { return }
        modes = next
        presenter.modes = next
        onModes?(old)
    }
}

/// Watches whether the default output device is muted or turned all the way down.
@MainActor
final class OutputMuteObserver {
    private(set) var muted = false
    var onChange: ((Bool) -> Void)?
    private var device = AudioObjectID(kAudioObjectUnknown)
    // CoreAudio matches a listener by block identity, so one stored block is reused.
    private lazy var listener: AudioObjectPropertyListenerBlock = { [weak self] _, _ in
        MainActor.assumeIsolated { () -> Void in self?.refresh() }
    }
    private static let system = AudioObjectID(kAudioObjectSystemObject)
    private static let defaultOutput = address(kAudioHardwarePropertyDefaultOutputDevice, kAudioObjectPropertyScopeGlobal)
    private static let volume = address(kAudioHardwareServiceDeviceProperty_VirtualMainVolume)
    private static func address(_ selector: AudioObjectPropertySelector,
                                _ scope: AudioObjectPropertyScope = kAudioDevicePropertyScopeOutput,
                                element: AudioObjectPropertyElement = kAudioObjectPropertyElementMain) -> AudioObjectPropertyAddress {
        .init(mSelector: selector, mScope: scope, mElement: element)
    }
    private static func mute(_ element: AudioObjectPropertyElement) -> AudioObjectPropertyAddress {
        address(kAudioDevicePropertyMute, element: element)
    }

    func start() {
        var address = Self.defaultOutput
        AudioObjectAddPropertyListenerBlock(Self.system, &address, DispatchQueue.main, listener)
        refresh()
    }

    private func refresh() {
        let current: AudioObjectID = Self.read(Self.system, Self.defaultOutput) ?? AudioObjectID(kAudioObjectUnknown)
        if current != device {
            // Stereo devices without a main mute expose one per channel.
            let watched = [Self.mute(kAudioObjectPropertyElementMain), Self.mute(1), Self.mute(2), Self.volume]
            for property in watched {
                var address = property
                if device != kAudioObjectUnknown, AudioObjectHasProperty(device, &address) {
                    AudioObjectRemovePropertyListenerBlock(device, &address, DispatchQueue.main, listener)
                }
                if current != kAudioObjectUnknown, AudioObjectHasProperty(current, &address) {
                    AudioObjectAddPropertyListenerBlock(current, &address, DispatchQueue.main, listener)
                }
            }
            device = current
        }
        let now = Self.isMuted(device)
        guard now != muted else { return }
        muted = now
        onChange?(now)
    }

    private static func isMuted(_ device: AudioObjectID) -> Bool {
        guard device != kAudioObjectUnknown else { return false }
        if let level: Float32 = read(device, volume), level <= 0 { return true }
        if let main: UInt32 = read(device, mute(kAudioObjectPropertyElementMain)) { return main != 0 }
        let left: UInt32? = read(device, mute(1)), right: UInt32? = read(device, mute(2))
        let channels = [left, right].compactMap { $0 }
        return !channels.isEmpty && channels.allSatisfy { $0 != 0 }
    }

    private static func read<Value: ExpressibleByIntegerLiteral>(_ object: AudioObjectID, _ address: AudioObjectPropertyAddress) -> Value? {
        var address = address
        guard AudioObjectHasProperty(object, &address) else { return nil }
        var value: Value = 0
        var size = UInt32(MemoryLayout<Value>.size)
        let status = withUnsafeMutablePointer(to: &value) {
            AudioObjectGetPropertyData(object, &address, 0, nil, &size, $0)
        }
        return status == noErr ? value : nil
    }
}
