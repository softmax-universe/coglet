import AppKit
import XCTest
@testable import Softmax

@MainActor
final class NativeControlFocusTests: XCTestCase {
    /// The witness must not depend on an identifier on the native field: SwiftUI
    /// does not reliably set one.
    func testTextFocusNeedsBindingKeyWindowAndTextEditor() {
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 200, height: 100),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        defer { window.close() }
        for field in [NSTextField(), NSSecureTextField()] {
            field.frame = NSRect(x: 0, y: 0, width: 100, height: 24)
            window.contentView?.addSubview(field)
            XCTAssertTrue(window.makeFirstResponder(field))
            XCTAssertTrue(NativeControlFocus.isTextFocus(true, in: window, keyWindow: window))
            XCTAssertFalse(NativeControlFocus.isTextFocus(false, in: window, keyWindow: window))
            XCTAssertFalse(NativeControlFocus.isTextFocus(true, in: window, keyWindow: nil))
            XCTAssertFalse(NativeControlFocus.isTextFocus(true, in: nil, keyWindow: window))
            XCTAssertTrue(window.makeFirstResponder(nil))
            XCTAssertFalse(NativeControlFocus.isTextFocus(true, in: window, keyWindow: window))
            field.removeFromSuperview()
        }
    }
}
