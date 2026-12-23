import AppKit
import SwiftUI
import XCTest
@testable import BabybearFace

/// The Mac app's artwork host: it refuses constraint invalidation so SwiftUI cannot start a window-layout cycle.
private final class FencedCanvas<Content: View>: NSHostingView<Content> {
    override var needsUpdateConstraints: Bool {
        get { false }
        set {}
    }
}

private final class FaceState: ObservableObject {
    @Published var expression = "disconnected"
}

private struct Face: View {
    @ObservedObject var state: FaceState
    var body: some View {
        BearFaceView(expression: state.expression, renderer: .plush).environment(\.faceSceneVisible, true)
    }
}

@MainActor
final class FaceClockTests: XCTestCase {
    /// Pumps app events, not just the run loop: window visibility arrives as an event.
    private func spin(_ seconds: Double) {
        let end = Date().addingTimeInterval(seconds)
        while Date() < end {
            if let event = NSApp.nextEvent(matching: .any, until: end, inMode: .default, dequeue: true) { NSApp.sendEvent(event) }
        }
    }

    /// Babybear stayed on the first blend frame (X eyes, no bandage) after connecting: the face clock all but stopped
    /// inside the fenced host.
    func testFaceKeepsAnimatingInFencedHostAndStopsWhenHidden() {
        NSApplication.shared.setActivationPolicy(.accessory)
        let panel = NSPanel(contentRect: NSRect(x: 40, y: 40, width: 68, height: 68),
                            styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        panel.isReleasedWhenClosed = false
        panel.level = .floating
        let state = FaceState()
        let canvas = FencedCanvas(rootView: Face(state: state))
        canvas.sizingOptions = []
        panel.contentView = canvas
        panel.orderFrontRegardless()
        defer { panel.orderOut(nil) }
        spin(0.5)
        state.expression = "idle"
        spin(0.5)

        // Reduce Motion paces the face at 4 fps instead of 20, so watch it for longer.
        let reduced = NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
        let window = reduced ? 3.0 : 1.0
        print("FaceClockTests: Reduce Motion \(reduced)")
        let settled = FaceStats.shared.cpuDraws
        spin(window)
        XCTAssertGreaterThan(FaceStats.shared.cpuDraws - settled, 5,
                             "the face froze after its expression changed (Reduce Motion: \(reduced))")

        panel.orderOut(nil)
        spin(0.3)
        let hidden = FaceStats.shared.cpuDraws
        spin(window)
        XCTAssertLessThanOrEqual(FaceStats.shared.cpuDraws - hidden, 1, "a hidden face must not tick")
    }

    func testPausedFaceShowsTheSettledExpression() {
        let player = BearFacePlayer()
        _ = player.frame("disconnected", now: 0, level: nil)
        let still = player.frame("idle", now: 5, level: nil, settled: true)
        let idle = BearFaceRig.pose(BearLibrary.shared.resolve("idle"), 0, nil)
        let injured = BearFaceRig.pose(BearLibrary.shared.resolve("disconnected"), 0, nil)
        XCTAssertNotEqual(idle.eyeL, injured.eyeL)
        XCTAssertEqual(still.eyeL, idle.eyeL)
        XCTAssertEqual(still.mouth, idle.mouth)
    }
}
