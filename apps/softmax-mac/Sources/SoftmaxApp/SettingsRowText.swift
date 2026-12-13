import SwiftUI

/// Explicit leaf typography for native grouped-form explanatory copy. Form's
/// row label hierarchy can override an inherited foreground and font. Apply at
/// the Text, rather than to the Section, so rasterized copy uses opaque ink.
struct SettingsRowText: ViewModifier {
    @Environment(\.colorScheme) private var scheme
    @Environment(\.softmaxTextScale) private var scale
    func body(content: Content) -> some View {
        content
            .font(.system(size: 15 * scale, weight: .medium))
            .foregroundColor(scheme == .dark ? .white : .black)
    }
}
