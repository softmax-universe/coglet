import AppKit
import SoftmaxCore
import SwiftUI
import XCTest
@testable import Softmax

@MainActor
final class TalkHUDCopyTests: XCTestCase {
    func testWordingFollowsTalkMode() {
        XCTAssertEqual(HUDPresentation.idle.title(for: .hold), "Hold to talk")
        XCTAssertEqual(HUDPresentation.listening.title(for: .hold), "Listening · release to send")
        XCTAssertEqual(HUDPresentation.listening.hint(for: .hold), "Release to send")
        XCTAssertEqual(HUDPresentation.idle.title(for: .toggle), "Press to talk")
        XCTAssertEqual(HUDPresentation.listening.title(for: .toggle), "Listening · press again to send")
        XCTAssertEqual(HUDPresentation.listening.hint(for: .toggle), "Press the talk key again to send")
        for state in HUDPresentation.allCases {
            let copy = state.title(for: .toggle) + " " + state.hint(for: .toggle)
            XCTAssertFalse(copy.localizedCaseInsensitiveContains("release"), state.rawValue)
            XCTAssertFalse(copy.localizedCaseInsensitiveContains("hold"), state.rawValue)
        }
    }

    func testCopyFitsThePanelInBothModesAtEveryTextSize() {
        _ = NSApplication.shared
        for mode in [TalkMode.hold, .toggle] {
            for scale in [1.0, 1.3, 1.6] {
                for state in HUDPresentation.allCases {
                    let view = TalkHUDView(state: state, level: 0.4, elapsed: 120, hotkey: "⌃⇧Space", mode: mode)
                    let size = NSHostingController(rootView: view.content.modifier(SoftmaxTheme())
                        .environment(\.softmaxTextScale, scale))
                        .sizeThatFits(in: CGSize(width: 320, height: 10_000))
                    let context = "\(state.rawValue), \(mode.rawValue), scale \(scale)"
                    XCTAssertGreaterThan(size.height, 0, context)
                    XCTAssertLessThanOrEqual(size.width, 320.5, context)
                    XCTAssertLessThanOrEqual(size.height, ceil(88 * scale) + 0.5, context)
                }
            }
        }
    }
}
