import AppKit
import SoftmaxCore
import SwiftUI

/// While Softmax drives the Mac: a ring on the target and a small Stop pill. Neither takes focus.
@MainActor final class MacOSUIHUD {
    private let overlay = ScreenAnnotationOverlay()
    private var panel: NSPanel?
    var stop: () -> Void = {}

    func show(_ action: String, watching: Bool) {
        let pill = MacOSStopPill(text: Self.text(action, watching: watching),
                                 stop: { [weak self] in self?.stop() })
        // An earlier ring must not be what the next hit test finds.
        overlay.clear()
        let host = FirstMouseHostingView(rootView: pill.modifier(SoftmaxTheme(paintsBackground: false)))
        host.frame.size = host.fittingSize
        let card = panel ?? ScreenAnnotationOverlay.makePanel(frame: .zero)
        card.ignoresMouseEvents = false
        card.contentView = host
        // At the bottom centre, clear of the menu bar and of most dialogs.
        if let visible = NSScreen.main?.visibleFrame {
            card.setFrame(NSRect(x: visible.midX - host.frame.width / 2, y: visible.minY + 16,
                                 width: host.frame.width, height: host.frame.height), display: true)
        }
        if panel == nil { SoftmaxWindowExclusionRegistry.shared.register(card) }
        panel = card
        card.orderFrontRegardless()
    }

    static func text(_ action: String, watching: Bool) -> String {
        "Cogent: \(action) · " + (watching ? "Esc×2 to stop" : "press Stop to stop")
    }

    /// `frame` is in global points, top-left origin, as Accessibility and Quartz give it.
    func highlight(_ frame: CGRect) {
        _ = overlay.show(ScreenAnnotations(marks: [.init(kind: .circle, frame: .init(
            x: frame.minX, y: frame.minY, width: max(1, frame.width), height: max(1, frame.height)))], ttl: 1))
    }

    func hide() {
        overlay.clear()
        if let panel {
            panel.orderOut(nil)
            SoftmaxWindowExclusionRegistry.shared.unregister(panel)
            panel.contentView = nil
            panel.close()
        }
        panel = nil
    }
}

/// The pill never becomes key, so its button must take the first click.
private final class FirstMouseHostingView<Content: View>: NSHostingView<Content> {
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
}

struct MacOSStopPill: View {
    let text: String
    let stop: () -> Void

    var body: some View {
        HStack(spacing: 10) {
            Text(text).lineLimit(1).fixedSize()
            Button("Stop", action: stop).fixedSize()
        }
        .padding(.horizontal, 14).padding(.vertical, 8)
        .background(Color(nsColor: .windowBackgroundColor), in: Capsule())
        .overlay(Capsule().strokeBorder(Color.primary.opacity(0.35)))
        .padding(2)
    }
}
