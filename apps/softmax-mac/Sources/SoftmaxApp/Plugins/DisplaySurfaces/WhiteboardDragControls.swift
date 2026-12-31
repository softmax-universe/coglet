import SwiftUI
import AppKit

/// Keep drag targets outside the horizontally scrolling editing toolbar so both
/// remain reachable at the minimum window width, including Large Text.
struct WhiteboardDragControls: View {
    let provider: (Bool) -> NSItemProvider
    var frames: ([String: CGRect]) -> Void = { _ in }
    @Environment(\.colorScheme) private var scheme
    var body: some View {
        HStack(spacing: 12) {
            target("Drag SVG", png: false)
            target("Drag PNG", png: true)
            Spacer(minLength: 0)
        }
        .coordinateSpace(name: "whiteboard-drag")
        .onPreferenceChange(WhiteboardDragFrames.self, perform: frames)
    }
    private func target(_ title: String, png: Bool) -> some View {
        Text(title)
            .softmaxFont(SoftmaxDesignTokens.fontBody)
            .foregroundStyle(scheme == .dark ? SoftmaxDesignTokens.Dark.ink : SoftmaxDesignTokens.Light.ink)
            .padding(.horizontal, 10).padding(.vertical, 6)
            .background(scheme == .dark ? SoftmaxDesignTokens.Dark.surface : SoftmaxDesignTokens.Light.surface,
                        in: RoundedRectangle(cornerRadius: 6))
            .fixedSize()
            .contentShape(Rectangle())
            .accessibilityLabel(title)
            .accessibilityHint("Drag to another app to export this whiteboard")
            .onDrag { provider(png) }
            .background(GeometryReader { geometry in
                Color.clear.preference(key: WhiteboardDragFrames.self,
                    value: [title: geometry.frame(in: .named("whiteboard-drag"))])
            })
    }
}
private struct WhiteboardDragFrames: PreferenceKey {
    static var defaultValue: [String: CGRect] { [:] }
    static func reduce(value: inout [String: CGRect], nextValue: () -> [String: CGRect]) {
        value.merge(nextValue(), uniquingKeysWith: { _, new in new })
    }
}
