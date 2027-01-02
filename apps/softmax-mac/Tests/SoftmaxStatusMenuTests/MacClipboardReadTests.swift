import AppKit
import XCTest
@testable import Softmax

@MainActor final class MacClipboardReadTests: XCTestCase {
    func testReadsBoundedTextAndLeavesSecretsAlone() {
        let pasteboard = NSPasteboard.withUniqueName()
        defer { pasteboard.releaseGlobally() }
        XCTAssertEqual(SystemMacHooks.readClipboard(pasteboard)["error"] as? String, "NoText")
        pasteboard.clearContents()
        pasteboard.setString(String(repeating: "é", count: 5000), forType: .string)
        let read = SystemMacHooks.readClipboard(pasteboard)
        XCTAssertEqual((read["text"] as? String)?.utf8.count, 8192)
        XCTAssertEqual(read["truncated"] as? Bool, true)
        let concealed = NSPasteboard.PasteboardType("org.nspasteboard.ConcealedType")
        pasteboard.addTypes([concealed], owner: nil)
        pasteboard.setString("", forType: concealed)
        XCTAssertEqual(SystemMacHooks.readClipboard(pasteboard)["error"] as? String, "Private")
        XCTAssertNil(SystemMacHooks.readClipboard(pasteboard)["text"])
    }
}
