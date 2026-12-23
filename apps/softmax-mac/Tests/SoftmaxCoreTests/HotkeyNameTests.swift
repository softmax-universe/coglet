import XCTest
@testable import SoftmaxCore

final class HotkeyNameTests: XCTestCase {
    func testRecordedKeysReadLikeShortcuts() {
        for (code, modifiers, name) in [
            (61, UInt64(0), "Right Option"), (54, 0, "Right Command"), (49, 0x40000 | 0x20000, "⌃⇧Space"),
            (40, 0x100000, "⌘K"), (96, 0x800000, "F5"), (96, 0x800000 | 0x80000, "⌥F5"),
            (49, 0x800000, "fn Space"), (200, 0x100000, "⌘Key 200")
        ] { XCTAssertEqual(HotkeyName.describe(keyCode: code, modifiers: modifiers), name) }
    }

    func testVoiceFallbackReasonsAreWordsNotCodes() {
        XCTAssertEqual(VoiceNotices.fallback("hub_disconnected"), "the router is offline")
        XCTAssertEqual(VoiceNotices.fallback("something_new"), "something new")
    }
}
