import XCTest
@testable import SoftmaxCore

final class LocalPageActionTests: XCTestCase {
    private func node(_ ref: String, _ role: String, _ name: String, checked: String? = nil,
                      value: String? = nil, disabled: Bool = false) -> [String: Any] {
        var node: [String: Any] = ["ref": ref, "role": role, "name": name, "interactive": true, "disabled": disabled]
        node["checked"] = checked
        node["value"] = value
        return node
    }
    private func page(_ nodes: [[String: Any]], truncated: Bool = false) -> [String: Any] {
        ["nodes": nodes, "truncated": truncated]
    }
    private func refs(_ request: String, _ page: [String: Any]) -> [String]? {
        LocalPageAction.parse(request)?.steps(on: page)?.compactMap { $0["ref"] as? String }
    }

    func testWholeNamedRequests() {
        for (text, kind, name) in [("click Details", LocalPageAction.Kind.click, "Details"),
                                   (" Please click on the Next page button. ", .click, "Next page"),
                                   ("click \"Show more\"", .click, "Show more"),
                                   ("tick Newsletter", .check(true), "Newsletter"),
                                   ("check the Dark theme checkbox", .check(true), "Dark theme"),
                                   ("Uncheck Newsletter", .check(false), "Newsletter"),
                                   ("untick Café", .check(false), "Café"),
                                   ("type \"red lamp\" into Search", .type("red lamp"), "Search"),
                                   ("type “buy milk” in the Note field", .type("buy milk"), "Note")] {
            XCTAssertEqual(LocalPageAction.parse(text), .init(kind: kind, name: name), text)
        }
    }

    func testUnsafeCompoundAndOtherRequestsGoToTheModel() {
        for text in ["click Send", "click Place order", "click the Delete account button", "click Sign in",
                     "tick Delete my data", "type \"hunter2\" into Password", "click Next and then Done",
                     "click Next unless it is grey", "click", "clicking Next", "open Minecraft", "type hello into Search",
                     "type \"a\" into Search\nclick Next", "can you click Next", "scroll down", "dark mode",
                     "click " + String(repeating: "a", count: 129)] {
            XCTAssertNil(LocalPageAction.parse(text), text)
        }
    }

    func testExactlyOneUsableControlOfTheRightKind() {
        let small = page([node("e1", "button", "Details"), node("e2", "checkbox", "Newsletter", checked: "false"),
                          node("e3", "textbox", "Search", value: "")])
        XCTAssertEqual(refs("click details", small), ["e1"])
        XCTAssertEqual(refs("tick Newsletter", small), ["e2"])
        XCTAssertEqual(refs("untick Newsletter", small), [])
        XCTAssertEqual(refs("type \"lamp\" into Search", small), ["e3"])
        XCTAssertNil(refs("click Newsletter", small))
        XCTAssertNil(refs("click Detail", small))
        let large = (0..<512).map { node("e\($0)", "link", "Item \($0)") }
        XCTAssertEqual(refs("click Item 500", page(large)), ["e500"])
        XCTAssertNil(refs("click Item 500", page(large, truncated: true)))
        XCTAssertNil(refs("click Details", page([node("e1", "button", "Details"), node("e2", "link", "DETAILS")])))
        XCTAssertNil(refs("click Details", page([node("e1", "button", "Details", disabled: true)])))
        XCTAssertNil(refs("click Details", page([node("e1", "hidden button", "Details")])))
        XCTAssertNil(refs("tick Some", page([node("e1", "checkbox", "Some", checked: "mixed")])))
    }

    func testConfirmsTheAskedState() throws {
        let tick = try XCTUnwrap(LocalPageAction.parse("tick Newsletter"))
        XCTAssertEqual(tick.confirms(page([node("e2", "checkbox", "Newsletter", checked: "true")]), ref: "e2"), true)
        XCTAssertEqual(tick.confirms(page([node("e2", "checkbox", "Newsletter", checked: "false")]), ref: "e2"), false)
        XCTAssertNil(tick.confirms(page([]), ref: "e2"))
        let type = try XCTUnwrap(LocalPageAction.parse("type \"lamp\" into Search"))
        XCTAssertEqual(type.confirms(page([node("e3", "textbox", "Search", value: "lamp")]), ref: "e3"), true)
        XCTAssertEqual(type.confirms(page([node("e3", "textbox", "Search", value: "lam")]), ref: "e3"), false)
    }
}
