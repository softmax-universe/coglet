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
    private final class Clock: @unchecked Sendable { var now: TimeInterval = 100 }

    /// The target answers only long after the person's pause is over.
    func testTakeOverWhileTheTargetIsSlowToAnswerStopsClicksAndActions() throws {
        let clock = Clock()
        let interlock = MacOSUIInterlock(panic: {}, post: { _ in }, clock: { clock.now })
        var mutations = 0
        let slow = { interlock.receive(.mouseMoved, event: try self.key(0)); clock.now += 5 }
        interlock.startStep()
        XCTAssertThrowsError(try interlock.act(resolve: slow, mutate: { _ in mutations += 1 })) {
            XCTAssertEqual(($0 as? AXRefusal)?.code, "UserTookOver")
        }
        XCTAssertFalse(interlock.mustYield)
        XCTAssertFalse(interlock.send(try key(0)), "the click that was being resolved is stale")
        interlock.startStep()
        XCTAssertTrue(interlock.send(try key(0)))
        XCTAssertThrowsError(try interlock.act(resolve: { interlock.stop() }, mutate: { _ in mutations += 1 })) {
            XCTAssertEqual(($0 as? AXRefusal)?.code, "Stopped")
        }
        XCTAssertEqual(mutations, 0)
    }
    func testASnapshotLeavesOutProtectedContentAndWhatIsUnderIt() throws {
        // 0 holds 1, 2 and 4; 2 is protected and holds 3; whether 4 is protected does not answer.
        let all = (0..<5).map { AXUIElementCreateApplication(pid_t($0 + 1)) }
        let children = [0: [1, 2, 4], 2: [3]]
        var titles: [Int] = []
        let lookup: MacOSAXReader.Lookup = { element, name in
            let index = all.firstIndex { CFEqual($0, element) } ?? 0
            switch name {
            case kAXRoleAttribute: return (.success, "AXGroup" as NSString)
            case kAXTitleAttribute: titles.append(index); return (.success, "t\(index)" as NSString)
            case kAXChildrenAttribute: return (.success, (children[index] ?? []).map { all[$0] } as NSArray)
            case kAXParentAttribute where index == 3: return (.success, all[2])
            case "AXProtectedContent" where index == 2: return (.success, NSNumber(value: true))
            case "AXProtectedContent" where index == 4: return (.cannotComplete, nil)
            default: return (.attributeUnsupported, nil)
            }
        }
        let walked = try MacOSAXReader.walk([all[0]], generation: 1, bundleID: "com.example.editor",
                                            privacy: PrivateWindowPolicy(), lookup: lookup)
        XCTAssertEqual(walked.nodes.map(\.title), ["t0", "t1"])
        XCTAssertEqual(titles, [0, 1])
        XCTAssertThrowsError(try MacOSAXReader.admit(all[3], bundleID: "com.example.editor",
                                                     privacy: PrivateWindowPolicy(), lookup: lookup)) {
            XCTAssertEqual(($0 as? AXRefusal)?.code, "SecureField", "a child of protected content")
        }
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
}
