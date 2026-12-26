import AppKit
import WebKit
import XCTest
@testable import Softmax

/// The page's shortcuts work only while its web view has the keyboard: it has it as soon as the
/// real Console window is shown, without a click.
@MainActor
final class ConsoleKeyboardFocusTests: XCTestCase {
    func testWebViewHasTheKeyboardAfterEveryShow() throws {
        let controller = ConsoleWindowController(model: ShellModel(testing: true), onVisibilityChanged: {})
        controller.show()
        defer { controller.window?.close() }
        let window = try XCTUnwrap(controller.window)
        let webView = try XCTUnwrap(window.contentView as? WKWebView)
        assertHasKeyboard(webView, in: window, "first show()")

        window.close()
        controller.show()
        assertHasKeyboard(webView, in: window, "show() after close")
    }

    private func assertHasKeyboard(_ webView: WKWebView, in window: NSWindow, _ what: String,
                                   file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertTrue((window.firstResponder as? NSView)?.isDescendant(of: webView) == true,
                      "\(what): the keyboard is with \(String(describing: window.firstResponder))",
                      file: file, line: line)
    }
}
