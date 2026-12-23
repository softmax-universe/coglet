/// Readable names for a recorded push-to-talk key, such as "⌃⇧Space".
public enum HotkeyName {
    /// `modifiers` holds the raw `CGEventFlags` bits that `GlobalTalkKey` records.
    public static func describe(keyCode: Int, modifiers: UInt64) -> String {
        let symbols: [(UInt64, String)] = [(0x800000, "fn "), (0x40000, "⌃"), (0x80000, "⌥"), (0x20000, "⇧"), (0x100000, "⌘")]
        // macOS sets the fn bit by itself on function, arrow and paging keys.
        let implied: UInt64 = functionKeys.contains(keyCode) ? 0x800000 : 0
        return symbols.filter { modifiers & ~implied & $0.0 != 0 }.map(\.1).joined() + (names[keyCode] ?? "Key \(keyCode)")
    }
    private static let functionKeys: Set<Int> = [96, 97, 98, 99, 100, 101, 103, 105, 106, 107, 109, 111, 113, 114, 115,
        116, 117, 118, 119, 120, 121, 122, 123, 124, 125, 126]
    /// Letters and symbols are named by their place on a US keyboard.
    private static let names: [Int: String] = [
        54: "Right Command", 55: "Left Command", 56: "Left Shift", 60: "Right Shift", 58: "Left Option",
        61: "Right Option", 59: "Left Control", 62: "Right Control", 63: "Fn",
        49: "Space", 36: "Return", 48: "Tab", 51: "Delete", 53: "Escape", 57: "Caps Lock", 76: "Enter",
        115: "Home", 119: "End", 116: "Page Up", 121: "Page Down", 117: "Forward Delete", 114: "Help",
        123: "←", 124: "→", 125: "↓", 126: "↑",
        122: "F1", 120: "F2", 99: "F3", 118: "F4", 96: "F5", 97: "F6", 98: "F7", 100: "F8", 101: "F9", 109: "F10",
        103: "F11", 111: "F12", 105: "F13", 107: "F14", 113: "F15", 106: "F16",
        0: "A", 11: "B", 8: "C", 2: "D", 14: "E", 3: "F", 5: "G", 4: "H", 34: "I", 38: "J", 40: "K", 37: "L", 46: "M",
        45: "N", 31: "O", 35: "P", 12: "Q", 15: "R", 1: "S", 17: "T", 32: "U", 9: "V", 13: "W", 7: "X", 16: "Y", 6: "Z",
        29: "0", 18: "1", 19: "2", 20: "3", 21: "4", 23: "5", 22: "6", 26: "7", 28: "8", 25: "9",
        27: "-", 24: "=", 33: "[", 30: "]", 42: "\\", 41: ";", 39: "'", 43: ",", 47: ".", 44: "/", 50: "`",
    ]
}
