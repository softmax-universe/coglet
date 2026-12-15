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

/// Opaque secondary ink, shared by row subtitles and section footers. Both
/// colors exceed WCAG AA on the corresponding Settings surface at 1x.
enum SettingsTypography {
    static let labelSize: CGFloat = 13.5
    static let subtitleSize: CGFloat = 12
    static func secondaryInk(_ scheme: ColorScheme) -> Color {
        scheme == .dark
            ? Color(.sRGB, red: 166/255, green: 173/255, blue: 200/255, opacity: 1)
            : Color(.sRGB, red: 82/255, green: 88/255, blue: 107/255, opacity: 1)
    }
}

/// One native Form row, with explanatory copy kept beside its own control.
struct SettingsRow<Control: View>: View {
    let title: String
    var subtitle: String? = nil
    @ViewBuilder var control: () -> Control
    @Environment(\.colorScheme) private var scheme
    @Environment(\.softmaxTextScale) private var scale

    var body: some View {
        HStack(spacing: 16) {
            VStack(alignment: .leading, spacing: 3) {
                Text(title)
                    .font(.system(size: SettingsTypography.labelSize * scale, weight: .medium))
                    .foregroundStyle(scheme == .dark ? SoftmaxDesignTokens.Dark.ink : SoftmaxDesignTokens.Light.ink)

                if let subtitle {
                    Text(subtitle)
                        .font(.system(size: SettingsTypography.subtitleSize * scale, weight: .regular))
                        .foregroundStyle(SettingsTypography.secondaryInk(scheme))
                        .fixedSize(horizontal: false, vertical: true)

                }
            }
            Spacer(minLength: 12)
            control()
        }
        .padding(.vertical, 3)
    }
}

struct SettingsSectionFooter: View {
    let text: String
    init(_ text: String) { self.text = text }
    @Environment(\.colorScheme) private var scheme
    @Environment(\.softmaxTextScale) private var scale
    var body: some View {
        Text(text)
            .font(.system(size: SettingsTypography.subtitleSize * scale, weight: .regular))
            .foregroundStyle(SettingsTypography.secondaryInk(scheme))
            .fixedSize(horizontal: false, vertical: true)

    }
}

struct StatusPill: View {
    let title: String
    @Environment(\.colorScheme) private var scheme
    @Environment(\.softmaxTextScale) private var scale
    var body: some View {
        Text(title)
            .font(.system(size: SettingsTypography.subtitleSize * scale, weight: .medium))
            .foregroundStyle(SettingsTypography.secondaryInk(scheme))
            .padding(.horizontal, 8).padding(.vertical, 3)
            .background(scheme == .dark ? SoftmaxDesignTokens.Dark.background : SoftmaxDesignTokens.Light.background,
                        in: Capsule())
    }
}

/// Leaf styling avoids Form's inherited secondary label hierarchy without
/// enlarging helper copy or replacing the native row surface.
struct SettingsRowText: ViewModifier {
    var isError = false
    @Environment(\.colorScheme) private var scheme
    @Environment(\.softmaxTextScale) private var scale
    @Environment(\.groupedSettingsText) private var grouped
    func body(content: Content) -> some View {
        if grouped {
            content
                .font(.system(size: SettingsTypography.subtitleSize * scale, weight: .regular))
                .foregroundColor(isError
                    ? (scheme == .dark ? SoftmaxDesignTokens.Dark.danger : SoftmaxDesignTokens.Light.danger)
                    : SettingsTypography.secondaryInk(scheme))

        } else {
            content
        }
    }
}

/// Policy statements remain separate native Form rows.
struct SettingsBodyText: ViewModifier {
    @Environment(\.colorScheme) private var scheme
    @Environment(\.softmaxTextScale) private var scale
    @Environment(\.groupedSettingsText) private var grouped
    func body(content: Content) -> some View {
        if grouped {
            content
                .font(.system(size: SoftmaxDesignTokens.fontBody * scale, weight: .medium))
                .foregroundColor(scheme == .dark ? SoftmaxDesignTokens.Dark.ink : SoftmaxDesignTokens.Light.ink)
        } else {
            content
        }
    }
}
