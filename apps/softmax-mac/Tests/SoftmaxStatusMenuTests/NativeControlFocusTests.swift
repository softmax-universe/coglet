import AppKit
import XCTest
@testable import Softmax

@MainActor
final class NativeControlFocusTests: XCTestCase {
    /// The witness must not depend on an identifier on the native field: SwiftUI
    /// does not reliably set one. It must still name exactly one field, so a
    /// binding that moved ahead of AppKit never reports the next field as focused.
    func testTextFocusNeedsBindingAndTheRequestedFieldsEditor() {
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 200, height: 100),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        defer { window.close() }
        let plain = NSTextField(), secure = NSSecureTextField()
        let fields: [NSTextField] = [plain, secure]
        let anchors = [NSView(), NSView()]
        for (index, field) in fields.enumerated() {
            field.frame = NSRect(x: 0, y: index * 40, width: 100, height: 24)
            anchors[index].frame = field.frame
            window.contentView?.addSubview(anchors[index])
            window.contentView?.addSubview(field)
        }
        func witness(_ index: Int, bound: Bool = true, key: NSWindow?) -> Bool {
            NativeControlFocus.isTextFocus(bound, field: anchors[index], in: window, keyWindow: key, ordered: [window])
        }
        for (focused, other) in [(0, 1), (1, 0), (0, 1)] {
            XCTAssertTrue(window.makeFirstResponder(fields[focused]))
            XCTAssertTrue(witness(focused, key: window))
            XCTAssertFalse(witness(other, key: window))
            XCTAssertFalse(witness(focused, bound: false, key: window))
            // An inactive app has no key window; another key window supersedes.
            XCTAssertTrue(witness(focused, key: nil))
            XCTAssertFalse(witness(other, key: nil))
            XCTAssertFalse(witness(focused, key: NSWindow()))
            XCTAssertFalse(NativeControlFocus.isTextFocus(true, field: nil, in: window, keyWindow: window))
            XCTAssertFalse(NativeControlFocus.isTextFocus(true, field: anchors[focused], in: nil, keyWindow: window))
        }
        XCTAssertTrue(window.makeFirstResponder(nil))
        XCTAssertFalse(witness(0, key: window))
        XCTAssertFalse(witness(1, key: window))
    }

    /// Every window keeps its own first responder, so with no key window two
    /// fields are being edited at once. Only the frontmost may report focus.
    func testWithoutAKeyWindowOnlyTheFrontmostEditingWindowReportsFocus() {
        var windows: [NSWindow] = []
        var anchors: [NSView] = []
        defer { windows.forEach { $0.close() } }
        for _ in 0..<2 {
            let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 200, height: 100),
                                  styleMask: [.titled], backing: .buffered, defer: false)
            window.isReleasedWhenClosed = false
            let field = NSTextField(frame: NSRect(x: 0, y: 0, width: 100, height: 24))
            let anchor = NSView(frame: field.frame)
            window.contentView?.addSubview(anchor)
            window.contentView?.addSubview(field)
            XCTAssertTrue(window.makeFirstResponder(field))
            windows.append(window)
            anchors.append(anchor)
        }
        func witness(_ index: Int, ordered: [NSWindow]) -> Bool {
            NativeControlFocus.isTextFocus(true, field: anchors[index], in: windows[index],
                                           keyWindow: nil, ordered: ordered)
        }
        for (front, back) in [(0, 1), (1, 0)] {
            let ordered = [windows[front], windows[back]]
            XCTAssertTrue(witness(front, ordered: ordered))
            XCTAssertFalse(witness(back, ordered: ordered))
        }
        // A window in front that is not editing text does not take ownership.
        XCTAssertTrue(windows[0].makeFirstResponder(nil))
        XCTAssertTrue(witness(1, ordered: windows))
        XCTAssertFalse(witness(1, ordered: []))
    }
}
