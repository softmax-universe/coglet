import AppKit
import SwiftUI
import XCTest
import SoftmaxCore
@testable import Softmax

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
    func testPanelFollowsTheTurnWithoutTakingFocus() async throws {
        let model = ShellModel(testing: true)
        let bubble = ListeningThoughtBubble(model: model) { CGRect(x: 200, y: 200, width: 68, height: 68) }
        func settle(_ shown: Bool) async throws {
            for _ in 0..<100 where bubble.isShown != shown { try await Task.sleep(for: .milliseconds(10)) }
            XCTAssertEqual(bubble.isShown, shown)
        }
        let key = NSApp?.keyWindow
        model.liveTranscript.begin(1); try await settle(true)
        XCTAssertTrue(NSApp?.keyWindow === key)
        model.liveTranscript.update("hello", operation: 1); model.liveTranscript.release(); try await settle(true)
        model.liveTranscript.update("hello bear", operation: 1); try await settle(true)
        model.liveTranscript.complete("hello bear", operation: 1); try await settle(true)
        model.liveTranscript.clear(); try await settle(false)
        model.liveTranscript.begin(2); try await settle(true)
        model.liveTranscript.release(); try await settle(true)
        model.liveTranscript.complete("", operation: 2); try await settle(false)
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
