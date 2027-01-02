import AppKit
import CoreGraphics
import SoftmaxCore

/// Listen-only: never consumes another app's keystrokes. Tap lives on main run loop.
@MainActor final class GlobalTalkKey: PushToTalkKeySource {
    var onEvent: ((PushToTalkKeyEvent) -> Void)?
    var onRecorded: ((Int, UInt64) -> Void)?
    private(set) var eventTimestamp: TimeInterval?
    var onHide: (() -> Void)?
    var onType: (() -> Void)?
    private var typingChord = CommandOptionChord()
    private func resetTypingChord() { typingChord.reset() }
    private func observeTypingChord(_ type: CGEventType, _ event: CGEvent, code: Int) -> Bool {
        let wasSuppressing = typingChord.suppressesTalk
        var action = CommandOptionChord.Action.none
        if type == .flagsChanged {
            action = typingChord.receive(code: code, flags: event.flags.rawValue)
        } else if type == .keyDown || type == .leftMouseDown || type == .rightMouseDown || type == .otherMouseDown {
            typingChord.interrupt(flags: event.flags.rawValue)
        }
        guard wasSuppressing || typingChord.suppressesTalk else { return false }
        // Command may have joined a provisional Option push-to-talk or second tap.
        // Never resume the suppressed Option: the whole chord belongs to typing.
        if !wasSuppressing {
            down = false; onEvent?(.cancelled)
            _ = gesture.interrupt(); gestureTimer?.cancel(); suppressedOption = nil
        }
        if action == .type { onType?() }
        return true
    }
    private var gesture = OptionDoubleTap()
    private var gestureTimer: Task<Void, Never>?
    private var suppressedOption: Int?
    var now: () -> TimeInterval = { ProcessInfo.processInfo.systemUptime }
    var allowsLiveFrames: Bool { !gesture.provisional(at: now()) }
    var recording = false { didSet {
        resetTypingChord()
        _ = gesture.interrupt(); gestureTimer?.cancel(); suppressedOption = nil
        down = false; pendingModifier = nil; onEvent?(.cancelled)
    } }
    /// Asked as each event arrives while recording. The tap sees every app's keys, so a key is
    /// saved only while this holds.
    var mayRecord: () -> Bool = { false }
    /// Recording ended without a new shortcut.
    var onRecordingCancelled: (() -> Void)?
    private static let escapeKeyCode = 53
    private var pendingModifier: Int?
    var keyCode: Int = 61
    var modifiers: UInt64 = 0
    private var down = false
    private var tap: CFMachPort?
    private var source: CFRunLoopSource?
    static let modifierMask: UInt64 = CGEventFlags.maskCommand.rawValue | CGEventFlags.maskControl.rawValue |
        CGEventFlags.maskAlternate.rawValue | CGEventFlags.maskShift.rawValue | CGEventFlags.maskSecondaryFn.rawValue
    // Device-specific bits distinguish left/right modifiers, including both Options held.
    private static let sideBits: [Int: UInt64] = [54: 0x10, 55: 0x8, 56: 0x2, 60: 0x4,
        58: 0x20, 61: 0x40, 59: 0x1, 62: 0x2000, 63: 0x800000]

    func start() -> Bool {
        if tap != nil { return true }
        guard CGPreflightListenEventAccess() else { return false }
        let mask = (1 << CGEventType.keyDown.rawValue) | (1 << CGEventType.keyUp.rawValue) |
            (1 << CGEventType.flagsChanged.rawValue) | (1 << CGEventType.leftMouseDown.rawValue) |
            (1 << CGEventType.rightMouseDown.rawValue) | (1 << CGEventType.otherMouseDown.rawValue)
        let pointer = Unmanaged.passUnretained(self).toOpaque()
        guard let tap = CGEvent.tapCreate(tap: .cgSessionEventTap, place: .headInsertEventTap,
            options: .listenOnly, eventsOfInterest: CGEventMask(mask), callback: { _, type, event, pointer in
                guard let pointer else { return Unmanaged.passUnretained(event) }
                MainActor.assumeIsolated {
                    Unmanaged<GlobalTalkKey>.fromOpaque(pointer).takeUnretainedValue().receive(type, event)
                }
                return Unmanaged.passUnretained(event)
            }, userInfo: pointer) else { return false }
        self.tap = tap
        source = CFMachPortCreateRunLoopSource(kCFAllocatorDefault, tap, 0)
        CFRunLoopAddSource(CFRunLoopGetMain(), source, .commonModes)
        CGEvent.tapEnable(tap: tap, enable: true)
        return true
    }
    private func resumeSuppressedOption() {
        guard let code = suppressedOption else { return }
        suppressedOption = nil
        if code == keyCode, modifiers == 0 { down = true; onEvent?(.press) }
    }
    private func observeGesture(_ type: CGEventType, _ event: CGEvent, code: Int) -> Bool {
        let time = eventTimestamp ?? ProcessInfo.processInfo.systemUptime
        let action: OptionDoubleTap.Action
        if type == .flagsChanged, code == 58 || code == 61 {
            let side = Self.sideBits[code]!
            let pressed = event.flags.rawValue & side != 0
            let otherSide: UInt64 = code == 58 ? 0x40 : 0x20
            let others = Self.modifierMask & ~CGEventFlags.maskAlternate.rawValue
            let clean = event.flags.rawValue & (others | otherSide | CGEventFlags.maskAlphaShift.rawValue) == 0
            action = gesture.receive(code: code, down: pressed, clean: clean, at: time)
        } else { action = gesture.interrupt() }
        switch action {
        case .secondPress:
            // Cancel the first toggle capture before its second press can finish/send it.
            down = false; onEvent?(.cancelled); suppressedOption = code
            gestureTimer?.cancel()
            gestureTimer = Task { [weak self] in
                try? await Task.sleep(for: .seconds(OptionDoubleTap.maximumTapDuration))
                guard !Task.isCancelled, let self else { return }
                _ = gesture.interrupt()
                eventTimestamp = ProcessInfo.processInfo.systemUptime
                resumeSuppressedOption()
            }
            return true
        case .hide:
            gestureTimer?.cancel(); suppressedOption = nil; down = false
            onEvent?(.cancelled); onHide?(); return true
        case .resume:
            gestureTimer?.cancel(); resumeSuppressedOption()
        case .none: break
        }
        return suppressedOption != nil
    }
    func stop() {
        resetTypingChord()
        _ = gesture.interrupt(); gestureTimer?.cancel(); suppressedOption = nil
        if let source { CFRunLoopRemoveSource(CFRunLoopGetMain(), source, .commonModes) }
        if let tap { CFMachPortInvalidate(tap) }
        source = nil; tap = nil; down = false; onEvent?(.cancelled)
    }
    func cancelRecording() {
        guard recording else { return }
        recording = false; onRecordingCancelled?()
    }
    /// What the tap calls for each event. Tests call it with events they make.
    func receive(_ type: CGEventType, _ event: CGEvent) {
        // What Softmax types for itself is not the talk key.
        guard event.getIntegerValueField(.eventSourceUserData) != InputInterlockState.syntheticTag else { return }
        eventTimestamp = Double(event.timestamp) / 1_000_000_000
        if type == .tapDisabledByTimeout || type == .tapDisabledByUserInput {
            resetTypingChord()
            _ = gesture.interrupt(); gestureTimer?.cancel(); suppressedOption = nil
            down = false; onEvent?(.cancelled)
            if CGPreflightListenEventAccess(), let tap { CGEvent.tapEnable(tap: tap, enable: true) }
            else { onEvent?(.permissionDenied) }
            return
        }
        let code = Int(event.getIntegerValueField(.keyboardEventKeycode))
        let repeatKey = event.getIntegerValueField(.keyboardEventAutorepeat) != 0
        // A key that arrives elsewhere ends recording, then counts as an ordinary key.
        if recording && !mayRecord() { cancelRecording() }
        if recording {
            guard !repeatKey else { return }
            if type == .keyDown && code == Self.escapeKeyCode { cancelRecording(); return }
            if type == .flagsChanged, let side = Self.sideBits[code] {
                if event.flags.rawValue & side != 0 { pendingModifier = code; return }
                guard pendingModifier == code else { return }
                recording = false; onRecorded?(code, 0); return
            }
            guard type == .keyDown else { return }
            var flags = event.flags.rawValue & Self.modifierMask
            if Self.sideBits[code] != nil { flags = 0 }
            recording = false; onRecorded?(code, flags); return
        }
        if observeTypingChord(type, event, code: code) { return }
        if observeGesture(type, event, code: code) { return }
        guard type == .keyDown || type == .keyUp || type == .flagsChanged else { return }
        let required = event.flags.rawValue & modifiers == modifiers
        let active: Bool
        if let side = Self.sideBits[keyCode] {
            active = event.flags.rawValue & side != 0 && required
        } else if code == keyCode {
            active = type == .keyDown && required
        } else {
            active = down && required
        }
        if active && !down && !repeatKey && code == keyCode { down = true; onEvent?(.press) }
        else if !active && down { down = false; onEvent?(.release) }
        // A held modifier talk key with a new key is a character or a shortcut.
        else if down && type == .keyDown && !repeatKey && Self.sideBits[keyCode] != nil { onEvent?(.otherKey) }
    }
}
