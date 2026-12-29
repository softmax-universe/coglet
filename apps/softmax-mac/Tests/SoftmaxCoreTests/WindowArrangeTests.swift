import XCTest
@testable import SoftmaxCore

@MainActor final class FakeArrangeableWindow: ArrangeableWindow {
    var appName = "Editor"
    var belongsToSoftmax = false
    var isFullScreen = false
    var isMovable = true
    var isResizable = true
    var frame = CGRect(x: 100, y: 100, width: 600, height: 400)
    /// What the window has after a move; nil follows the request.
    var result: ((CGRect) -> CGRect?)?
    private(set) var moves: [(target: CGRect, resize: Bool)] = []
    func move(to target: CGRect, resize: Bool) -> CGRect? {
        moves.append((target, resize))
        return result.map { $0(target) } ?? target
    }
}

@MainActor final class FakeWindows: WindowArranging {
    let window = FakeArrangeableWindow()
    var lookup: FrontWindowLookup?
    /// A main screen with a menu bar and Dock, and a second one to its left that sits higher.
    var areas = [
        ScreenArea(frame: CGRect(x: 0, y: 0, width: 1440, height: 900),
                   visible: CGRect(x: 0, y: 25, width: 1440, height: 805)),
        ScreenArea(frame: CGRect(x: -1921, y: -180, width: 1921, height: 1080),
                   visible: CGRect(x: -1921, y: -155, width: 1921, height: 1055))
    ]
    func frontWindow() -> FrontWindowLookup { lookup ?? .window(window) }
    func screens() -> [ScreenArea] { areas }
}

@MainActor final class WindowArrangeTests: XCTestCase {
    private func arrange(_ placement: String, _ windows: FakeWindows) throws -> [String: Any] {
        try WindowArrangeCore(controller: windows).arrange(["placement": placement])
    }

    func testEachPlacementOnTheMainScreen() throws {
        let expected: [String: CGRect] = [
            "left": CGRect(x: 0, y: 25, width: 720, height: 805),
            "right": CGRect(x: 720, y: 25, width: 720, height: 805),
            "top": CGRect(x: 0, y: 25, width: 1440, height: 402),
            "bottom": CGRect(x: 0, y: 427, width: 1440, height: 403),
            "fill": CGRect(x: 0, y: 25, width: 1440, height: 805),
            "centre": CGRect(x: 420, y: 228, width: 600, height: 400)
        ]
        XCTAssertEqual(Set(expected.keys), Set(WindowPlacement.allCases.map(\.rawValue)))
        for (placement, frame) in expected {
            let windows = FakeWindows()
            let result = try arrange(placement, windows)
            XCTAssertEqual(result["arranged"] as? String, placement)
            XCTAssertEqual(result["app"] as? String, "Editor")
            XCTAssertEqual(windows.window.moves.map(\.target), [frame], placement)
            XCTAssertEqual(windows.window.moves.map(\.resize), [placement != "centre"], placement)
        }
    }

    func testEachPlacementStaysOnTheSecondScreen() throws {
        let expected: [String: CGRect] = [
            "left": CGRect(x: -1921, y: -155, width: 960, height: 1055),
            "right": CGRect(x: -961, y: -155, width: 961, height: 1055),
            "top": CGRect(x: -1921, y: -155, width: 1921, height: 527),
            "bottom": CGRect(x: -1921, y: 372, width: 1921, height: 528),
            "fill": CGRect(x: -1921, y: -155, width: 1921, height: 1055),
            "centre": CGRect(x: -1261, y: 173, width: 600, height: 400)
        ]
        for (placement, frame) in expected {
            let windows = FakeWindows()
            // Mostly on the second screen, with a corner on the main one.
            windows.window.frame = CGRect(x: -500, y: 100, width: 600, height: 400)
            _ = try arrange(placement, windows)
            XCTAssertEqual(windows.window.moves.map(\.target), [frame], placement)
        }
    }

    func testScreensAreTurnedIntoAccessibilityCoordinates() {
        let above = ScreenArea.fromAppKit(frame: CGRect(x: 0, y: 900, width: 1920, height: 1080),
                                          visible: CGRect(x: 0, y: 900, width: 1920, height: 1055), mainHeight: 900)
        XCTAssertEqual(above.frame, CGRect(x: 0, y: -1080, width: 1920, height: 1080))
        XCTAssertEqual(above.visible, CGRect(x: 0, y: -1055, width: 1920, height: 1055))
        let screens = FakeWindows().areas
        XCTAssertEqual(ScreenArea.holding(CGRect(x: 5000, y: 5000, width: 10, height: 10), among: screens), screens[0])
        XCTAssertNil(ScreenArea.holding(.zero, among: []))
    }

    func testCentreShrinksOnlyAResizableOversizedWindow() throws {
        let windows = FakeWindows()
        windows.window.frame = CGRect(x: 0, y: 25, width: 2000, height: 1000)
        _ = try arrange("centre", windows)
        XCTAssertEqual(windows.window.moves.last?.target, CGRect(x: 0, y: 25, width: 1440, height: 805))
        windows.window.isResizable = false
        _ = try arrange("centre", windows)
        XCTAssertEqual(windows.window.moves.last?.target, CGRect(x: 0, y: 25, width: 2000, height: 1000))
        XCTAssertEqual(windows.window.moves.last?.resize, false)
    }

    func testRefusalsMoveNothing() throws {
        let cases: [(String, (FakeWindows) -> Void)] = [
            ("Denied", { $0.window.belongsToSoftmax = true }),
            ("FullScreen", { $0.window.isFullScreen = true }),
            ("NotMovable", { $0.window.isMovable = false }),
            ("NotResizable", { $0.window.isResizable = false }),
            ("NoAccessibility", { $0.lookup = .noAccessibility }),
            ("NoWindow", { $0.lookup = .noWindow }),
            ("NoAnswer", { $0.lookup = .noAnswer })
        ]
        for (error, set) in cases {
            let windows = FakeWindows(); set(windows)
            let result = try arrange("left", windows)
            XCTAssertEqual(result["error"] as? String, error)
            XCTAssertTrue((result["note"] as? String)?.hasSuffix("Nothing was moved.") == true, error)
            XCTAssertTrue(windows.window.moves.isEmpty, error)
        }
    }

    func testAnAppThatKeepsItsLimitsIsNotReportedAsArranged() throws {
        let windows = FakeWindows()
        let before = windows.window.frame
        windows.window.result = { _ in before }
        XCTAssertEqual(try arrange("left", windows)["error"] as? String, "NotMoved")
        windows.window.result = { CGRect(origin: $0.origin, size: CGSize(width: 900, height: $0.height)) }
        XCTAssertEqual(try arrange("left", windows)["error"] as? String, "NotExact")
        windows.window.result = { _ in nil }
        XCTAssertEqual(try arrange("left", windows)["error"] as? String, "NoAnswer")
    }

    func testSoftmaxIsPassedOverForTheAppBehindIt() {
        let isSoftmax: (Int32) -> Bool = { $0 == 1 }
        XCTAssertEqual(WindowArrangeCore.target(front: 2, behind: [3], isSoftmax: isSoftmax), 2)
        XCTAssertEqual(WindowArrangeCore.target(front: 1, behind: [1, 3, 2], isSoftmax: isSoftmax), 3)
        XCTAssertNil(WindowArrangeCore.target(front: 1, behind: [1], isSoftmax: isSoftmax))
        XCTAssertNil(WindowArrangeCore.target(front: nil, behind: [], isSoftmax: isSoftmax))
    }

    func testOnlyOneNamedPlacementIsAccepted() throws {
        XCTAssertFalse(WindowArrangeCore.descriptor.enabledByDefault)
        for args: [String: Any] in [[:], ["placement": "middle"], ["placement": 1],
                                    ["placement": "left", "app": "Editor"], ["x": 0, "y": 0]] {
            XCTAssertThrowsError(try WindowArrangeCore.request(args))
        }
    }
}
