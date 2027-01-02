import XCTest
@testable import SoftmaxCore

@MainActor final class UIControlTests: XCTestCase {
    private let nodes = [
        AXElementNode(id: "e1.1", role: "AXWindow", title: "Draft"),
        AXElementNode(id: "e1.2", role: "AXButton", title: "Send message"),
        AXElementNode(id: "e1.3", role: "AXButton", label: "Send"),
        AXElementNode(id: "e1.4", role: "AXTextField", identifier: "recipient", frame: CGRect(x: 1, y: 2, width: 3, height: 4))
    ]

    func testQueryRanksExactThenPrefixAndFiltersByRole() {
        XCTAssertEqual(AXTree.query(nodes, text: "send", role: nil).map(\.id), ["e1.3", "e1.2"])
        XCTAssertEqual(AXTree.query(nodes, text: "MESSAGE send", role: "button").map(\.id), ["e1.2"])
        XCTAssertEqual(AXTree.query(nodes, text: "rcpnt", role: nil).map(\.id), ["e1.4"])
        XCTAssertEqual(AXTree.query(nodes, text: nil, role: "AXTextField").map(\.id), ["e1.4"])
        XCTAssertEqual(AXTree.query(nodes, text: "send", role: nil, limit: 1).map(\.id), ["e1.3"])
        XCTAssertTrue(AXTree.query(nodes, text: "delete", role: nil).isEmpty)
    }

    func testTheTreeIsBoundedAndCompact() throws {
        let all = AXTree.bounded(nodes)
        XCTAssertFalse(all.truncated)
        XCTAssertEqual(all.nodes.last?["bounds"] as? [Int], [1, 2, 3, 4])
        XCTAssertNil(all.nodes.first?["bounds"])
        let many = AXTree.bounded(Array(repeating: nodes[1], count: 5000))
        XCTAssertTrue(many.truncated)
        XCTAssertLessThan(try JSONSerialization.data(withJSONObject: many.nodes).count, 60_000)
    }

    func testSecurePromptsSecureInputAndSoftmaxAreAlwaysRefused() {
        func refusal(_ id: String?, own: Bool = false, secure: Bool = false) -> String? {
            UIControlPolicy.refusal(bundleID: id, isSoftmaxProcess: own, secureInput: secure)
        }
        for id in ["com.apple.SecurityAgent", "com.apple.AuthorizationHost", "com.apple.keychainaccess",
                   "com.apple.Passwords", "com.apple.loginwindow", "com.apple.LocalAuthentication.UIAgent",
                   "com.apple.coreautha"] {
            XCTAssertEqual(refusal(id), "SecurePrompt", id)
        }
        XCTAssertEqual(refusal("com.example.editor", secure: true), "SecureInput")
        XCTAssertEqual(refusal("com.example.settings", own: true), "OwnWindow")
        XCTAssertEqual(refusal("com.softmax.app.beta"), "OwnWindow")
        // Unsigned development apps, the menu bar and the Dock are ordinary targets.
        for id in [nil, "com.apple.dock", "com.apple.systemuiserver", "dev.local.build"] { XCTAssertNil(refusal(id)) }
    }

    func testAFailedReadNeverPassesForAnEmptyOne() {
        func title(_ window: AXWindowFacts, decides: Bool = true) -> String? {
            UIControlPolicy.windowTitle(window, titleDecides: decides)
        }
        XCTAssertEqual(title(.title(.value(""))), "")
        XCTAssertEqual(title(.menuBar), "")
        XCTAssertNil(title(.title(.failed)))
        XCTAssertNil(title(.title(.absent)))
        XCTAssertNil(title(.unknown))
        XCTAssertEqual(title(.unknown, decides: false), "")

        func refusal(_ role: AXRead<String>, _ subrole: AXRead<String> = .absent,
                     _ protected: AXRead<Bool> = .absent) -> String? {
            UIControlPolicy.contentRefusal(role: role, subrole: subrole, protected: protected)
        }
        XCTAssertNil(refusal(.value("AXTextField")))
        XCTAssertEqual(refusal(.failed), "UnknownTarget")
        XCTAssertEqual(refusal(.absent), "UnknownTarget")
        XCTAssertEqual(refusal(.value("AXTextField"), .failed), "UnknownTarget")
        XCTAssertEqual(refusal(.value("AXTextField"), .absent, .failed), "UnknownTarget")
        XCTAssertEqual(refusal(.value("AXTextField"), .value("AXSecureTextField")), "SecureField")
        XCTAssertEqual(refusal(.value("AXTextField"), .absent, .value(true)), "SecureField")
    }

    func testOwnEventsAreIgnoredAndOnlyTwoEscapesStop() {
        var state = InputInterlockState()
        let tag = InputInterlockState.syntheticTag
        XCTAssertEqual(state.receive(tag: tag, escapeDown: true, at: 1), .synthetic)
        XCTAssertEqual(state.receive(tag: tag, escapeDown: true, at: 1.1), .synthetic)
        XCTAssertFalse(state.mustYield(at: 1.1))
        XCTAssertEqual(state.receive(tag: 0, escapeDown: true, at: 2), .yield)
        XCTAssertTrue(state.mustYield(at: 3.9))
        XCTAssertFalse(state.mustYield(at: 4))
        XCTAssertEqual(state.receive(tag: 0, escapeDown: true, at: 5), .yield, "too slow to be a double press")
        XCTAssertEqual(state.receive(tag: 0, escapeDown: false, at: 5.1), .yield)
        XCTAssertEqual(state.receive(tag: 0, escapeDown: true, at: 5.4), .panic)
    }

    func testStepArgumentsAreClosed() throws {
        let click = try UIStep(arguments: ["action": "click", "element": "e1.2"])
        XCTAssertEqual(click.target, .element("e1.2"))
        let drag = try UIStep(arguments: ["action": "drag", "x": 0, "y": 1, "to_x": 10_000, "to_y": 2])
        XCTAssertEqual(drag.destination, .display(id: nil, x: 10_000, y: 2))
        let chord = try UIStep(arguments: ["action": "key_chord", "key": "cmd+shift+t"])
        XCTAssertEqual(chord.modifiers, ["command", "shift"])
        XCTAssertEqual(chord.key, 17)
        XCTAssertEqual(try UIStep(arguments: ["action": "type", "text": "Grüße 👋\n"]).summary, "type")
        _ = try UIStep(arguments: ["action": "scroll", "delta_y": -120])
        _ = try UIStep(arguments: ["action": "wait_settle"])
        let refused: [[String: Any]] = [
            ["action": "click"], ["action": "click", "x": 1], ["action": "click", "element": "e1", "x": 1, "y": 1],
            ["action": "click", "x": 10_001, "y": 0], ["action": "click", "x": true, "y": 0],
            ["action": "drag", "x": 1, "y": 1], ["action": "type"], ["action": "type", "text": "a\u{202E}b"],
            ["action": "key_press", "key": "cmd+a"], ["action": "key_chord", "key": "a"],
            ["action": "key_chord", "key": "cmd+cmd+a"], ["action": "scroll"], ["action": "shell"],
            ["action": "move", "element": "e1", "path": "/tmp"]
        ]
        for arguments in refused { XCTAssertThrowsError(try UIStep(arguments: arguments), "\(arguments)") }
    }

    func testAnnotationNeedsABoolean() throws {
        XCTAssertTrue(try ScreenShotRequest(arguments: ["annotate_elements": true]).annotateElements)
        XCTAssertFalse(try ScreenShotRequest(arguments: [:]).annotateElements)
        XCTAssertThrowsError(try ScreenShotRequest(arguments: ["annotate_elements": 1]))
    }
}
