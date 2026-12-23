import SwiftUI

/// Redraws `content` at FacePolicy's pace while it is on screen.
///
/// On the Mac the face lives in a hosting view that refuses constraint invalidation (the app's `BabybearCanvas`),
/// and a `TimelineView` all but stops ticking there: the face freezes, mid-blend after a state change. State changes
/// do get through, so the Mac clock is a display link that sets state. It stops when the window leaves the screen.
struct FaceTimeline<Content: View>: View {
    let policy: FacePolicy
    @ViewBuilder let content: (Double) -> Content

    #if os(macOS)
    @State private var now = Date().timeIntervalSinceReferenceDate
    var body: some View {
        content(now).background(FaceTicker(policy: policy) { now = $0 })
    }
    #else
    var body: some View {
        TimelineView(FaceSchedule(policy: policy)) { content($0.date.timeIntervalSinceReferenceDate) }
    }
    #endif
}

#if os(macOS)
import AppKit

private struct FaceTicker: NSViewRepresentable {
    let policy: FacePolicy
    let tick: (Double) -> Void
    func makeNSView(context: Context) -> FaceTickerView { FaceTickerView() }
    func updateNSView(_ view: FaceTickerView, context: Context) { view.policy = policy; view.tick = tick }
    static func dismantleNSView(_ view: FaceTickerView, coordinator: ()) { view.stop() }
}

private final class FaceTickerView: NSView {
    var policy: FacePolicy?
    var tick: ((Double) -> Void)?
    private var link: CADisplayLink?
    private var due = 0.0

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
        let now = Date().timeIntervalSinceReferenceDate
        // Half a refresh of slack, so a tick due just after this refresh does not wait for the next one.
        guard let policy, now >= due - link.duration / 2 || due - now > 1 else { return }
        due = now + policy.interval(at: now)
        tick?(now)
    }
}
#endif
