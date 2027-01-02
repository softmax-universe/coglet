import AppKit
import Carbon
import SoftmaxCore

/// The events of one step, posted at the HID tap so that the menu bar, Dock and Spotlight work too.
extension MacOSUIControl {
    private static let modifierKeys: [String: (code: CGKeyCode, flag: CGEventFlags)] = [
        "command": (55, .maskCommand), "control": (59, .maskControl),
        "option": (58, .maskAlternate), "shift": (56, .maskShift)
    ]
    /// Longer text is pasted.
    static let pasteThreshold = 1000

    func perform(_ step: UIStep, _ interlock: MacOSUIInterlock, reader: MacOSAXReader,
                 start: CGPoint?, end: CGPoint?) async throws {
        guard let source = CGEventSource(stateID: .privateState) else { throw AXRefusal("Unavailable") }
        func send(_ event: CGEvent?, hold: (Int, CGEvent?)? = nil, letsGo: Int? = nil) throws {
            guard let event else { throw AXRefusal("Unavailable") }
            try Task.checkCancellation()
            guard !IsSecureEventInputEnabled() else { throw AXRefusal("SecureInput") }
            let held = hold.flatMap { pair in pair.1.map { (key: pair.0, release: $0) } }
            guard interlock.send(event, hold: held, letsGo: letsGo) else {
                throw AXRefusal(interlock.isStopped ? "Stopped" : "UserTookOver")
            }
        }
        func mouse(_ type: CGEventType, _ point: CGPoint, _ button: CGMouseButton = .left, clicks: Int = 1) -> CGEvent? {
            let event = CGEvent(mouseEventSource: source, mouseType: type, mouseCursorPosition: point, mouseButton: button)
            event?.setIntegerValueField(.mouseEventClickState, value: Int64(clicks))
            return event
        }
        func keyboard(_ code: CGKeyCode, down: Bool, flags: CGEventFlags = []) -> CGEvent? {
            let event = CGEvent(keyboardEventSource: source, virtualKey: code, keyDown: down)
            event?.flags = flags
            return event
        }
        func tap(_ code: CGKeyCode, flags: CGEventFlags = []) async throws {
            try send(keyboard(code, down: true, flags: flags), hold: (Int(code), keyboard(code, down: false, flags: flags)))
            try await Task.sleep(for: .milliseconds(20))
            try send(keyboard(code, down: false, flags: flags), letsGo: Int(code))
        }
        func checkKeys() async throws {
            guard let front = NSWorkspace.shared.frontmostApplication?.processIdentifier else {
                throw AXRefusal("UnknownTarget")
            }
            try await reader.checkKeyboard(frontmost: front)
        }

        switch step.action {
        case .move:
            guard let start else { throw AXRefusal("Unavailable") }
            try send(mouse(.mouseMoved, start))
        case .click, .double_click, .triple_click, .right_click:
            guard let start else { throw AXRefusal("Unavailable") }
            let right = step.action == .right_click
            let count = step.action == .double_click ? 2 : step.action == .triple_click ? 3 : 1
            let button: CGMouseButton = right ? .right : .left
            try send(mouse(.mouseMoved, start))
            for click in 1...count {
                let up = mouse(right ? .rightMouseUp : .leftMouseUp, start, button, clicks: click)
                try send(mouse(right ? .rightMouseDown : .leftMouseDown, start, button, clicks: click), hold: (-1, up))
                try await Task.sleep(for: .milliseconds(20))
                try send(mouse(right ? .rightMouseUp : .leftMouseUp, start, button, clicks: click), letsGo: -1)
                try await Task.sleep(for: .milliseconds(30))
            }
        case .drag:
            guard let start, let end else { throw AXRefusal("Unavailable") }
            try send(mouse(.mouseMoved, start))
            try send(mouse(.leftMouseDown, start), hold: (-1, mouse(.leftMouseUp, start)))
            for index in 1...16 {
                try await Task.sleep(for: .milliseconds(16))
                let part = CGFloat(index) / 16
                let point = CGPoint(x: start.x + (end.x - start.x) * part, y: start.y + (end.y - start.y) * part)
                // If stopped here, the button is let go where the pointer is.
                try send(mouse(.leftMouseDragged, point), hold: (-1, mouse(.leftMouseUp, point)))
            }
            try send(mouse(.leftMouseUp, end), letsGo: -1)
        case .scroll:
            if let start { try send(mouse(.mouseMoved, start)) }
            let event = CGEvent(scrollWheelEvent2Source: source, units: .pixel, wheelCount: 2,
                                wheel1: Int32(-step.deltaY), wheel2: Int32(-step.deltaX), wheel3: 0)
            if let start { event?.location = start }
            try send(event)
        case .key_press, .key_chord:
            try await checkKeys()
            guard let key = step.key else { throw AXRefusal("Unavailable") }
            var flags: CGEventFlags = []
            var held: [(CGKeyCode, CGEventFlags)] = []
            for name in step.modifiers {
                guard let modifier = Self.modifierKeys[name] else { throw AXRefusal("Unavailable") }
                let before = flags
                flags.insert(modifier.flag)
                let down = keyboard(modifier.code, down: true, flags: flags)
                let up = keyboard(modifier.code, down: false, flags: before)
                down?.type = .flagsChanged
                up?.type = .flagsChanged
                try send(down, hold: (Int(modifier.code), up))
                held.append((modifier.code, before))
            }
            try await tap(CGKeyCode(key), flags: flags)
            for (code, before) in held.reversed() {
                let up = keyboard(code, down: false, flags: before)
                up?.type = .flagsChanged
                try send(up, letsGo: Int(code))
            }
        case .type:
            try await checkKeys()
            if step.text.utf16.count > Self.pasteThreshold {
                // The clipboard is put back unless somebody else has changed it meanwhile.
                let board = NSPasteboard.general
                let saved = (board.pasteboardItems ?? []).map { item in
                    let copy = NSPasteboardItem()
                    for type in item.types { if let data = item.data(forType: type) { copy.setData(data, forType: type) } }
                    return copy
                }
                board.clearContents()
                board.setString(step.text, forType: .string)
                let ours = board.changeCount
                defer {
                    if board.changeCount == ours {
                        board.clearContents()
                        board.writeObjects(saved)
                    }
                }
                try await tap(9, flags: .maskCommand)
                try await Task.sleep(for: .milliseconds(400))
                return
            }
            for (index, character) in step.text.enumerated() {
                if index % 50 == 49 { try await checkKeys() }
                // Return and Tab can move the focus, to a password field too.
                if character == "\n" || character == "\t" {
                    try await tap(character == "\n" ? 36 : 48)
                    try await Task.sleep(for: .milliseconds(100))
                    try await checkKeys()
                    continue
                }
                let units = Array(String(character).utf16)
                let down = keyboard(0, down: true), up = keyboard(0, down: false)
                units.withUnsafeBufferPointer {
                    down?.keyboardSetUnicodeString(stringLength: $0.count, unicodeString: $0.baseAddress)
                    up?.keyboardSetUnicodeString(stringLength: $0.count, unicodeString: $0.baseAddress)
                }
                try send(down, hold: (0, up))
                try send(up, letsGo: 0)
                try await Task.sleep(for: .milliseconds(8))
            }
        case .wait_settle:
            break
        }
    }
}
