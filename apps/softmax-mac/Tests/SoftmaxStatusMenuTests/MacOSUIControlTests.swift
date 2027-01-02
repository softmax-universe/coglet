import AppKit
import ApplicationServices
import SoftmaxCore
import SwiftUI
import XCTest
@testable import Softmax

@MainActor final class MacOSUIControlTests: XCTestCase {
    private final class Log: @unchecked Sendable {
        private let lock = NSLock()
        private var items: [String] = []
        var values: [String] { lock.withLock { items } }
        func append(_ item: String) { lock.withLock { items.append(item) } }
    }

    private func key(_ code: CGKeyCode, down: Bool = true) throws -> CGEvent {
        try XCTUnwrap(CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: down))
    }

    func testPostedEventsAreTaggedAndIgnoredAndTwoEscapesStopAndRelease() throws {
        let log = Log()
        let interlock = MacOSUIInterlock(panic: { log.append("panic") }, post: { event in
            log.append("\(event.type.rawValue):\(event.getIntegerValueField(.eventSourceUserData))")
        }, clock: { 100 })
        let down = try key(0), up = try key(0, down: false)
        XCTAssertTrue(interlock.send(down, hold: (0, up)))
        let tag = InputInterlockState.syntheticTag
        XCTAssertEqual(log.values, ["\(CGEventType.keyDown.rawValue):\(tag)"])
        let own = try key(53)
        own.setIntegerValueField(.eventSourceUserData, value: tag)
        interlock.receive(.keyDown, event: own)
        interlock.receive(.keyDown, event: own)
        XCTAssertFalse(interlock.mustYield)
        XCTAssertTrue(FacePanelController.isSynthetic(try XCTUnwrap(NSEvent(cgEvent: own))))
        interlock.receive(.keyDown, event: try key(53))
        XCTAssertTrue(interlock.mustYield)
        XCTAssertEqual(log.values.last, "\(CGEventType.keyUp.rawValue):\(tag)", "the held key is let go")
        XCTAssertFalse(interlock.send(down))
        interlock.receive(.keyDown, event: try key(53))
        XCTAssertTrue(interlock.isStopped)
        XCTAssertEqual(log.values.filter { $0 == "panic" }.count, 1)
    }

    func testTakeOverWhileTheTargetIsSlowToAnswerStopsTheAction() throws {
        let interlock = MacOSUIInterlock(panic: {}, post: { _ in }, clock: { 100 })
        var mutations = 0
        try interlock.act(since: interlock.mark, resolve: {}, mutate: { _ in mutations += 1 })
        XCTAssertEqual(mutations, 1)
        let moved = try XCTUnwrap(CGEvent(mouseEventSource: nil, mouseType: .mouseMoved,
                                          mouseCursorPosition: .zero, mouseButton: .left))
        XCTAssertThrowsError(try interlock.act(since: interlock.mark, resolve: {
            interlock.receive(.mouseMoved, event: moved)
        }, mutate: { _ in mutations += 1 })) { XCTAssertEqual(($0 as? AXRefusal)?.code, "UserTookOver") }
        XCTAssertThrowsError(try interlock.act(since: interlock.mark, resolve: { interlock.stop() },
                                               mutate: { _ in mutations += 1 })) {
            XCTAssertEqual(($0 as? AXRefusal)?.code, "Stopped")
        }
        XCTAssertEqual(mutations, 1)
    }

    func testKeysAreRefusedWhenTheFocusCannotBeRead() {
        let lookups: [(AXError, CFTypeRef?)] = [(.noValue, nil), (.cannotComplete, nil), (.success, nil),
                                               (.success, NSString(string: "not an element"))]
        for (status, value) in lookups {
            XCTAssertThrowsError(try MacOSAXReader.focusTarget(status, value)) {
                XCTAssertEqual(($0 as? AXRefusal)?.code, "UnknownTarget")
            }
        }
        XCTAssertNoThrow(try MacOSAXReader.focusTarget(.success, AXUIElementCreateSystemWide()))
    }

    /// The focused element was found; then its window or the window's title does not answer.
    func testAFailedWindowOrTitleLookupAfterTheFocusIsRefused() {
        let element = AXUIElementCreateSystemWide()
        func code(window: AXError, title: AXError, _ text: String = "Inbox") -> String? {
            do {
                try MacOSAXReader.admit(element, bundleID: "com.apple.Safari", privacy: PrivateWindowPolicy()) { _, name in
                    switch name {
                    case kAXWindowAttribute: return (window, element)
                    case kAXTitleAttribute: return (title, text as NSString)
                    case kAXRoleAttribute: return (.success, "AXTextField" as NSString)
                    default: return (.attributeUnsupported, nil)
                    }
                }
                return nil
            } catch { return (error as? AXRefusal)?.code }
        }
        XCTAssertNil(code(window: .success, title: .success))
        XCTAssertNil(code(window: .success, title: .success, ""))
        XCTAssertEqual(code(window: .cannotComplete, title: .success), "UnknownTarget")
        XCTAssertEqual(code(window: .success, title: .cannotComplete), "UnknownTarget")
        XCTAssertEqual(code(window: .success, title: .noValue), "UnknownTarget")
        XCTAssertEqual(code(window: .success, title: .success, "Private Browsing"), "PrivateWindow")
    }

    func testWithoutInputMonitoringStepsStillPostAndThePillSaysHowToStop() async throws {
        let log = Log()
        let interlock = MacOSUIInterlock(panic: {}, post: { _ in log.append("posted") })
        let listening = await interlock.listen(permitted: false)
        XCTAssertFalse(listening)
        XCTAssertFalse(interlock.isStopped)
        XCTAssertTrue(interlock.send(try key(0)))
        XCTAssertEqual(log.values, ["posted"])
        XCTAssertEqual(MacOSUIHUD.text("click", watching: false), "Cogent: click · press Stop to stop")
        XCTAssertEqual(MacOSUIHUD.text("click", watching: true), "Cogent: click · Esc×2 to stop")
    }

    func testThePillFitsItsTextInBothAppearances() {
        for scheme in [ColorScheme.light, .dark] {
            let text = MacOSUIHUD.text("double click", watching: false)
            let host = NSHostingView(rootView: MacOSStopPill(text: text, stop: {}).environment(\.colorScheme, scheme))
            let size = host.fittingSize
            let needed = (text as NSString).size(withAttributes: [.font: NSFont.systemFont(ofSize: 13)]).width
            XCTAssertGreaterThan(size.width, needed + 40, "\(scheme)")
            XCTAssertLessThan(size.width, 600, "\(scheme)")
            XCTAssertGreaterThanOrEqual(size.height, 28, "\(scheme)")
        }
    }

    func testTagsMapScreenPointsToPicturePixels() {
        let nodes = [
            AXElementNode(id: "e2.4", role: "AXButton", frame: CGRect(x: 110, y: 120, width: 40, height: 20), actions: ["AXPress"]),
            AXElementNode(id: "e2.5", role: "AXGroup", frame: CGRect(x: 110, y: 120, width: 40, height: 20)),
            AXElementNode(id: "e2.6", role: "AXTextField", frame: CGRect(x: 900, y: 900, width: 40, height: 20))
        ]
        let tags = MacOSElementTags.tags(nodes, area: CGRect(x: 100, y: 100, width: 400, height: 300),
                                         picture: CGSize(width: 800, height: 600))
        XCTAssertEqual(tags.map(\.node.id), ["e2.4"])
        XCTAssertEqual(tags.first?.frame, CGRect(x: 20, y: 40, width: 80, height: 40))
        XCTAssertEqual(MacOSElementTags.number("e2.4"), "4")
    }
}
