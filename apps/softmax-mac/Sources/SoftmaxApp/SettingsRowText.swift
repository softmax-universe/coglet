import SwiftUI

private struct GroupedSettingsTextKey: EnvironmentKey {
    static let defaultValue = false
}
extension EnvironmentValues {
    var groupedSettingsText: Bool {
        get { self[GroupedSettingsTextKey.self] }
        set { self[GroupedSettingsTextKey.self] = newValue }
    }
}

/// Explicit leaf typography for native grouped-form explanatory copy. Form's
/// row label hierarchy can override an inherited foreground and font. Apply at
/// the Text, rather than to the Section, so rasterized copy uses opaque ink.
struct SettingsRowText: ViewModifier {
    var isError = false
    @Environment(\.colorScheme) private var scheme
    @Environment(\.softmaxTextScale) private var scale
    @Environment(\.groupedSettingsText) private var grouped
    func body(content: Content) -> some View {
        if grouped {
            content
                .font(.system(size: 15 * scale, weight: .medium))
                .foregroundColor(isError
                    ? (scheme == .dark ? SoftmaxDesignTokens.Dark.danger : SoftmaxDesignTokens.Light.danger)
                    : (scheme == .dark ? .white : .black))
                // Resolve text against opaque pixels at the leaf. Native Form
                // rows use a material even when listRowBackground is supplied;
                // inherited row ink alone does not remove that compositing.
                .background(scheme == .dark
                    ? SoftmaxDesignTokens.Dark.surface : SoftmaxDesignTokens.Light.surface)
        } else {
            content
        }
    }
}
