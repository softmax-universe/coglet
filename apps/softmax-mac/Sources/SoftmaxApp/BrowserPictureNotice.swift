import SwiftUI

/// Keep the complete provider disclosure legible at the native 1x backing scale.
/// Share the production view with the contrast calibration, not a shorter sample.
struct BrowserPictureNotice: View {
    var body: some View {
        Text("After some changes to a page, Softmax sends a small picture of the tab to its AI model provider. This includes password pages, payment pages and sensitive sites.")
            // Medium multiline strokes failed the hosted native contrast audit
            // in both appearances. Keep opaque ink and strengthen the strokes.
            .modifier(SettingsBodyText(weight: .semibold))
            .fixedSize(horizontal: false, vertical: true)
    }
}
