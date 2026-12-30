import AppKit
import SwiftUI
import XCTest
import FaceMac
import SoftmaxCore
@testable import Softmax

@MainActor final class HandsFreeModeTests: XCTestCase {
    func testDefaultAndOpenStateAreIndependentOfPTTPlayback() {
        let model = ShellModel(testing: true)
        XCTAssertFalse(model.handsFree); XCTAssertFalse(model.handsFreeMicLive)
        let voice = AppRealtimeVoice(shell: model)
        defer { voice.close() }
        XCTAssertFalse(voice.isOpen)
        model.ptt.setState(.listening); XCTAssertTrue(voice.isOpen)
        model.ptt.setState(.speaking); XCTAssertFalse(voice.isOpen)
    }
    func testStopIsSynchronousAndNativeToggleDoesNotPersistConsent() {
        let model = ShellModel(testing: true)
        model.handsFree = true
        model.stopHandsFree()
        XCTAssertFalse(model.handsFree); XCTAssertFalse(model.handsFreeMicLive)
        XCTAssertFalse(ShellModel(testing: true).handsFree)
    }
    func testLiveMicBadgeFitsOrbAtEveryTextSizeAndAppearance() {
        _ = NSApplication.shared
        let model = ShellModel(testing: true)
        model.handsFreeMicLive = true; model.faceHost.updateFromShell()
        for scale in [1.0, 1.3, 1.6] {
            for scheme in [ColorScheme.light, .dark] {
                let view = NSHostingView(rootView: BabybearPresence(host: model.faceHost, visible: true)
                    .environment(\.softmaxTextScale, scale).environment(\.colorScheme, scheme)
                    .frame(width: 68, height: 68))
                view.frame = NSRect(x: 0, y: 0, width: 68, height: 68)
                view.layoutSubtreeIfNeeded()
                XCTAssertEqual(view.fittingSize.width, 68, accuracy: 1)
                XCTAssertEqual(view.fittingSize.height, 68, accuracy: 1)
                XCTAssertTrue(model.faceHost.handsFreeMicLive)
            }
        }
    }
}
