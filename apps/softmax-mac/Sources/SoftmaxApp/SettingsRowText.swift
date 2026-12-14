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
                .font(.system(size: 18 * scale, weight: .semibold))
                .foregroundColor(isError
                    ? (scheme == .dark ? SoftmaxDesignTokens.Dark.danger : SoftmaxDesignTokens.Light.danger)
                    : (scheme == .dark ? .white : .black))
                // Keep copy on the native grouped row surface. A leaf fill
                // creates conspicuous rectangles without improving the audit.
        } else {
            content
        }
    }
}

/// Standard-size policy copy uses the same medium body strokes as Audio and
/// Browser settings. Native grouped Forms ignore listRowBackground on macOS;
/// back the full-width content instead of drawing a strip behind each line.
struct SettingsBodyText: ViewModifier {
    @Environment(\.colorScheme) private var scheme
    @Environment(\.softmaxTextScale) private var scale
    @Environment(\.groupedSettingsText) private var grouped
    func body(content: Content) -> some View {
        if grouped {
            content
                .font(.system(size: SoftmaxDesignTokens.fontBody * scale, weight: .medium))
                .foregroundColor(scheme == .dark ? .white : .black)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(8)
                .background(scheme == .dark ? Color.black : Color.white)
                .clipShape(RoundedRectangle(cornerRadius: 6))
        } else {
            content
        }
    }
}
