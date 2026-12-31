import AppKit
import SwiftUI
import Combine
import SoftmaxCore

/// A read-only, click-through panel: holding Option never takes focus from another app.
@MainActor final class ListeningThoughtBubble {
    private let model: ShellModel
    /// Made on the first press, not for every overlay that never hears one.
    private var panel: BabybearBubblePanel?
    private var subscription: AnyCancellable?
    private let anchor: () -> CGRect?
    private var size = CGSize(width: 280, height: 100)
    init(model: ShellModel, anchor: @escaping () -> CGRect?) {
        self.model = model; self.anchor = anchor
        // @Published sends before it stores: a view built on the same pass would read the old words.
        subscription = model.$liveTranscript.receive(on: DispatchQueue.main).sink { [weak self] transcript in
            guard let self else { return }
            guard !model.faceHost.elsewhere.value, transcript.isVisible, anchor() != nil else { hide(); return }
            let panel = panel ?? makePanel()
            position(); panel.orderFrontRegardless()
        }
    }
    private func makePanel() -> BabybearBubblePanel {
        let panel = BabybearBubblePanel(contentRect: .zero, styleMask: [.borderless, .nonactivatingPanel],
                                        backing: .buffered, defer: false)
        panel.allowsKeyboardFocus = { false }
        panel.title = "Baby Bear is listening"
        panel.isReleasedWhenClosed = false; panel.hidesOnDeactivate = false
        panel.level = .floating; panel.backgroundColor = .clear; panel.isOpaque = false
        panel.ignoresMouseEvents = true
        panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        let view = BubbleHostingView(rootView: SoftmaxWindowRoot(paintsBackground: false) {
            ListeningThoughtView(model: model) { [weak self] size in
                self?.size = size; self?.position()
            }
        })
        view.sizingOptions = []
        panel.contentView = view
        SoftmaxWindowExclusionRegistry.shared.register(panel)
        self.panel = panel
        return panel
    }
    var isShown: Bool { panel?.isVisible == true }
    func hide() { panel?.orderOut(nil) }
    func position() {
        guard let panel, let anchor = anchor(),
              let screen = NSScreen.screens.first(where: { $0.frame.contains(CGPoint(x: anchor.midX, y: anchor.midY)) }) ?? NSScreen.main else { return }
        panel.setFrame(OrbGeometry.overheadFrame(anchor: anchor, size: size, in: screen.visibleFrame), display: false)
    }
}

struct ListeningThoughtView: View {
    @ObservedObject var model: ShellModel
    @Environment(\.softmaxTextScale) private var scale
    let resize: (CGSize) -> Void
    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Label(model.liveTranscript.isListening ? "Listening" : "Thinking", systemImage: "thought.bubble")
                .font(.system(size: 11 * scale, weight: .medium))
            Text(model.liveTranscript.caption)
                .font(.system(size: 14 * scale))
                .lineLimit(4).truncationMode(.head)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .foregroundStyle(.primary)
        .padding(12)
        .frame(width: 280)
        .background(Color(nsColor: .windowBackgroundColor), in: RoundedRectangle(cornerRadius: 20))
        .overlay(RoundedRectangle(cornerRadius: 20).strokeBorder(Color.primary.opacity(0.5)))
        .padding(.bottom, 14)
        .overlay(alignment: .bottomLeading) {
            HStack(spacing: 3) {
                Circle().frame(width: 8, height: 8)
                Circle().frame(width: 4, height: 4)
            }.foregroundStyle(Color(nsColor: .labelColor)).padding(.leading, 26).padding(.bottom, 2)
        }
        .fixedSize(horizontal: false, vertical: true)
        .onGeometryChange(for: CGSize.self) { $0.size } action: { size in
            DispatchQueue.main.async { resize(size) }
        }
        .accessibilityElement(children: .combine)
        .accessibilityLabel("Baby Bear is hearing: \(model.liveTranscript.caption)")
    }
}
