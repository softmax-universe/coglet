import AppKit
import XCTest
@testable import Softmax

/// Events are made here and handed to the key source, so no event tap is started.
@MainActor
final class ShortcutRecordingTests: XCTestCase {
    @MainActor private final class Recorder {
        let key = GlobalTalkKey()
        var allowed = true
        var saved: [[UInt64]] = []
        var cancelled = 0
        var presses = 0

        @MainActor init() {
            key.mayRecord = { [unowned self] in allowed }
            key.onRecorded = { [unowned self] code, modifiers in saved.append([UInt64(code), modifiers]) }
            key.onRecordingCancelled = { [unowned self] in cancelled += 1 }
            key.onEvent = { [unowned self] event in if case .press = event { presses += 1 } }
            key.recording = true
        }

        @MainActor func send(_ code: CGKeyCode, _ type: CGEventType = .keyDown, flags: UInt64 = 0) throws {
            let event = try XCTUnwrap(CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: type != .keyUp))
            event.type = type
            event.flags = CGEventFlags(rawValue: flags)
            key.receive(type, event)
        }
    }

    private let rightOption = CGEventFlags.maskAlternate.rawValue | 0x40

    func testKeyAndModifierAreSavedWhileAllowed() throws {
        let letter = Recorder()
        try letter.send(0, flags: CGEventFlags.maskCommand.rawValue)
        XCTAssertEqual(letter.saved, [[0, CGEventFlags.maskCommand.rawValue]])
        XCTAssertFalse(letter.key.recording)

        let modifier = Recorder()
        try modifier.send(61, .flagsChanged, flags: rightOption)
        try modifier.send(61, .flagsChanged)
        XCTAssertEqual(modifier.saved, [[61, 0]])
        XCTAssertEqual(letter.cancelled + modifier.cancelled, 0)
    }

    func testEscapeCancelsAndKeepsTheShortcut() throws {
        for flags in [0, CGEventFlags.maskCommand.rawValue] {
            let recorder = Recorder()
            try recorder.send(53, flags: flags)
            try recorder.send(53, .keyUp)
            XCTAssertFalse(recorder.key.recording)
            XCTAssertEqual(recorder.cancelled, 1)
            XCTAssertEqual(recorder.saved, [])
            XCTAssertEqual(recorder.key.keyCode, 61)
        }
    }

    func testKeyTypedElsewhereIsNeverSaved() throws {
        let letter = Recorder()
        letter.allowed = false
        try letter.send(0)
        XCTAssertFalse(letter.key.recording)
        XCTAssertEqual(letter.cancelled, 1)
        XCTAssertEqual(letter.saved, [])

        // Pressed in Settings, released in another app.
        let modifier = Recorder()
        try modifier.send(54, .flagsChanged, flags: CGEventFlags.maskCommand.rawValue | 0x10)
        modifier.allowed = false
        try modifier.send(54, .flagsChanged)
        XCTAssertEqual(modifier.cancelled, 1)
        XCTAssertEqual(modifier.saved, [])
    }

    func testOldShortcutStillTalksWhenItArrivesElsewhere() throws {
        let recorder = Recorder()
        recorder.allowed = false
        try recorder.send(61, .flagsChanged, flags: rightOption)
        XCTAssertEqual(recorder.presses, 1)
        XCTAssertEqual(recorder.saved, [])
    }

    func testOnlyTheKeyVoiceTabOfActiveSettingsMayRecord() {
        func allows(_ active: Bool, _ window: String?, _ tab: SettingsTab) -> Bool {
            ShellModel.mayRecordHotkey(appIsActive: active, keyWindow: window, tab: tab)
        }
        XCTAssertTrue(allows(true, "softmax.settings", .voice))
        XCTAssertFalse(allows(false, "softmax.settings", .voice))
        XCTAssertFalse(allows(true, nil, .voice))
        XCTAssertFalse(allows(true, "softmax.other", .voice))
        XCTAssertFalse(allows(true, "softmax.settings", .general))
    }

    func testLeavingSettingsCancelsRecording() {
        let model = ShellModel(testing: true)
        let settings = NSWindow(), other = NSWindow()
        settings.identifier = NSUserInterfaceItemIdentifier("softmax.settings")
        let name = model.hotkeyName
        func record() {
            model.selectedTab = .voice
            model.recordHotkey()
            XCTAssertTrue(model.recordingKey)
        }
        func assertCancelled(_ reason: String) {
            XCTAssertFalse(model.recordingKey, reason)
            XCTAssertFalse(model.keySource.recording, reason)
            XCTAssertEqual(model.hotkeyName, name, reason)
        }
        let center = NotificationCenter.default

        record()
        center.post(name: NSApplication.didResignActiveNotification, object: NSApp)
        assertCancelled("app resigned active")
        for notification in [NSWindow.didResignKeyNotification, NSWindow.willCloseNotification] {
            record()
            center.post(name: notification, object: other)
            XCTAssertTrue(model.recordingKey, "another window")
            center.post(name: notification, object: settings)
            assertCancelled(notification.rawValue)
        }
        record()
        model.selectedTab = .general
        assertCancelled("tab changed")
    }
}
