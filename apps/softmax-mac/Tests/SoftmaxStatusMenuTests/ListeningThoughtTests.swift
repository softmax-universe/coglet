import AppKit
import SwiftUI
import XCTest
import SoftmaxCore
@testable import SoftmaxApp

@MainActor final class ListeningThoughtTests: XCTestCase {
    func testCompactLayoutAtEveryTextSizeAndAppearance() {
        let model = ShellModel(testing: true)
        model.liveTranscript.begin(1)
        model.liveTranscript.update(String(repeating: "A long listening hypothesis with words ", count: 30), operation: 1)
        for scale in [1.0, 1.3, 1.6] {
            for scheme in [ColorScheme.light, .dark] {
                let host = NSHostingView(rootView: ListeningThoughtView(model: model, resize: { _ in })
                    .environment(\.softmaxTextScale, scale).preferredColorScheme(scheme))
                host.frame.size = host.fittingSize
                host.layoutSubtreeIfNeeded()
                XCTAssertEqual(host.fittingSize.width, 280, accuracy: 1)
                XCTAssertGreaterThan(host.fittingSize.height, 60)
                XCTAssertLessThan(host.fittingSize.height, 240)
            }
        }
    }
    func testThoughtPanelCannotAcquireFocus() {
        let panel = BabybearBubblePanel(contentRect: .zero, styleMask: [.borderless, .nonactivatingPanel],
                                       backing: .buffered, defer: false)
        panel.allowsKeyboardFocus = { false }
        XCTAssertFalse(panel.canBecomeKey)
        XCTAssertFalse(panel.canBecomeMain)
        panel.close()
    }
}
