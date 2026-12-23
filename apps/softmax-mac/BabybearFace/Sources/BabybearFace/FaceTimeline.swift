import SwiftUI

/// Redraws `content` at FacePolicy's pace while it is on screen.
///
/// On the Mac the face lives in a hosting view that refuses constraint invalidation (the app's `BabybearCanvas`),
/// and a `TimelineView` all but stops ticking there: the face freezes, mid-blend after a state change. State changes
/// do get through, so the Mac clock is a display link that sets state. It stops when the window leaves the screen.
struct FaceTimeline<Content: View>: View {
    let policy: FacePolicy
    /// Whether the picture at this time differs visibly from the last one drawn. A redraw costs a whole SwiftUI
    /// pass, so the Mac clock skips it when the answer is no.
    var moved: ((Double) -> Bool)? = nil
    @ViewBuilder let content: (Double) -> Content

    #if os(macOS)
    @State private var now = Date().timeIntervalSinceReferenceDate
    /// The latest tick, drawn or skipped. A state change redraws the face between ticks, and its blend must start
    /// from here: the last drawn time can be a second old, which would skip the whole blend.
    @State private var latest = LatestTick()
    var body: some View {
        let _ = now
        content(latest.time).background(FaceTicker(policy: policy) {
            latest.time = $0
            if moved?($0) ?? true { now = $0 }
        })
    }
    #else
    var body: some View {
        TimelineView(FaceSchedule(policy: policy)) { content($0.date.timeIntervalSinceReferenceDate) }
    }
    #endif
}

#if os(macOS)
import AppKit

private final class LatestTick { var time = Date().timeIntervalSinceReferenceDate }

private struct FaceTicker: NSViewRepresentable {
    let policy: FacePolicy
    let tick: (Double) -> Void
    func makeNSView(context: Context) -> FaceTickerView { FaceTickerView() }
    func updateNSView(_ view: FaceTickerView, context: Context) { view.policy = policy; view.tick = tick; view.pace() }
    static func dismantleNSView(_ view: FaceTickerView, coordinator: ()) { view.stop() }
}

private final class FaceTickerView: NSView {
    var policy: FacePolicy?
    var tick: ((Double) -> Void)?
    private var link: CADisplayLink?
    private var due = 0.0
    private var rate: Float = 0

    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        stop()
        guard let window else { return }
        NotificationCenter.default.addObserver(self, selector: #selector(occlusionChanged),
                                               name: NSWindow.didChangeOcclusionStateNotification, object: window)
        let link = displayLink(target: self, selector: #selector(step))
        link.isPaused = !window.occlusionState.contains(.visible)
        link.add(to: .main, forMode: .common)
        self.link = link
        rate = 0
        pace()
    }

    /// Asks for no more refreshes than the policy will use; an uncapped link wakes the app at up to 120 Hz.
    func pace() {
        guard let link, let policy else { return }
        let wanted = Float(1 / policy.interval(at: Date().timeIntervalSinceReferenceDate))
        guard wanted != rate else { return }
        rate = wanted
        link.preferredFrameRateRange = CAFrameRateRange(minimum: wanted / 2, maximum: wanted, preferred: wanted)
    }

    func stop() {
        NotificationCenter.default.removeObserver(self)
        link?.invalidate()
        link = nil
    }

    @objc private func occlusionChanged() {
        link?.isPaused = window?.occlusionState.contains(.visible) != true
    }

    @objc private func step(_ link: CADisplayLink) {
        pace()
        // The link's own timestamps: a tick handled late must not push the next one past its refresh.
        // Half a refresh of slack, so a tick due just after this refresh does not wait for the next one.
        let now = Date().timeIntervalSinceReferenceDate
        guard let policy, link.timestamp >= due - link.duration / 2 else { return }
        due = link.timestamp + policy.interval(at: now)
        tick?(now)
    }
}
#endif
