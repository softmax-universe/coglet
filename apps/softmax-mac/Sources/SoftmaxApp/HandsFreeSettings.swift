import SwiftUI
import SoftmaxCore

/// Intentionally local-only: an adapter/provider cannot opt the person into capture.
struct HandsFreeSettings: View {
    @Binding var enabled: Bool
    var available: Bool
    var shortcut: String
    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Toggle("Hands-Free — live microphone", isOn: $enabled).disabled(!available)
            Text("Hands-Free keeps the microphone live, including during replies, and sends speech to your selected provider. Press \(shortcut) or Escape to stop. Requires hardware echo cancellation; unavailable audio routes stay muted.")
                .softmaxFont(SoftmaxDesignTokens.fontBody)
                .fixedSize(horizontal: false, vertical: true)
        }
        .foregroundStyle(.primary)
        .help("Opt in for this session. Your talk shortcut mutes immediately.")
    }
}
