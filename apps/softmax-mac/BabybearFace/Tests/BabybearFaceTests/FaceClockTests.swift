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

/// A face whose clock skips every redraw; `ages` records how old each drawn time was.
private struct SkippingFace: View {
    final class Ages { var all: [Double] = [] }
    @ObservedObject var state: FaceState
    let policy: FacePolicy
    let ages: Ages
    var body: some View {
        let _ = state.expression
        FaceTimeline(policy: policy, moved: { _ in false }) { time in
            let _ = ages.all.append(Date().timeIntervalSinceReferenceDate - time)
            Color.clear
        }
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
        let window = reduced ? 4.0 : 2.0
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

    /// A blend starts at the drawn time, so a stale one after skipped redraws would drop the 0.22 s cross-fade.
    func testStateChangeAfterSkippedRedrawsDrawsTheCurrentTime() throws {
        NSApplication.shared.setActivationPolicy(.accessory)
        let panel = NSPanel(contentRect: NSRect(x: 40, y: 40, width: 68, height: 68),
                            styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        panel.isReleasedWhenClosed = false
        panel.level = .floating
        let state = FaceState(), ages = SkippingFace.Ages()
        let canvas = FencedCanvas(rootView: SkippingFace(state: state, policy: FacePolicy(), ages: ages))
        canvas.sizingOptions = []
        panel.contentView = canvas
        panel.orderFrontRegardless()
        defer { panel.orderOut(nil) }
        spin(1.5)
        let before = ages.all.count
        state.expression = "idle"
        spin(0.3)
        XCTAssertGreaterThan(ages.all.count, before)
        XCTAssertLessThan(try XCTUnwrap(ages.all.dropFirst(before).first), 0.5)
    }

    /// Follows the live clock: draw only when the pose has visibly moved since the last one drawn.
    private func drawsPerSecond(_ expression: String, seconds: Int = 60) -> Double {
        let player = BearFacePlayer()
        var drawn = player.frame(expression, now: 100, level: nil), draws = 0
        for tick in 1...(seconds * 20) {
            let pose = player.frame(expression, now: 100 + Double(tick) / 20, level: nil)
            if BearShot.visiblyDiffer(pose, drawn) { drawn = pose; draws += 1 }
        }
        return Double(draws) / Double(seconds)
    }

    func testIdleFaceSkipsRedrawsNobodyCouldSee() {
        let rate = drawsPerSecond("idle")
        print("FaceClockTests: idle redraws per second \(rate)")
        XCTAssertLessThan(rate, 14)
        XCTAssertGreaterThan(rate, 5, "breathing must stay smooth")
    }

    func testVisibleChangesAlwaysRedraw() {
        let base = BearFaceRig.pose(BearLibrary.shared.resolve("idle"), 0, nil)
        XCTAssertFalse(BearShot.visiblyDiffer(base, base))
        let changes: [(inout BearPose) -> Void] = [
            { $0.eyeL = "happy" }, { $0.mouth = "wavy" }, { $0.ringHex = "#010203" }, { $0.ringOp += 0.2 },
            { $0.fx = ["tear"] }, { $0.hx += 1 }, { $0.hy = .nan }, { $0.openL = 0 },
        ]
        for (index, change) in changes.enumerated() {
            var pose = base
            change(&pose)
            XCTAssertTrue(BearShot.visiblyDiffer(pose, base), "change \(index)")
        }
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
