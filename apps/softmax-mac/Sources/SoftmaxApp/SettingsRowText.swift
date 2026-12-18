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
    static let labelSize: CGFloat = 14
    static let subtitleSize: CGFloat = 13
    // Fractional (13.5 pt) and 12 pt text failed the native contrast audit in CI
    // run 50184809661 even with 7:1+ ink. Whole 13/14 pt sizes passed the
    // isolated raster matrix (see native-verification); never exempt the audit.
    static let secondaryWeight: Font.Weight = .semibold
    // Shared with the native calibration: a short substitute does not exercise
    // the multiline footer that the full Settings audit actually samples.
    static let voicePrivacyNotice = "Default system input uses voice processing and echo cancellation. Selecting a cloud voice permits sending push-to-talk audio to that provider. Provider keys stay on the hub. A failed cloud route falls back to on-device speech or text, never another cloud provider."
    static func secondaryInk(_ scheme: ColorScheme) -> Color {
        scheme == .dark
            ? Color(.sRGB, red: 232/255, green: 235/255, blue: 245/255, opacity: 1)
            : Color(.sRGB, red: 82/255, green: 88/255, blue: 107/255, opacity: 1)
    }
}

/// Keep native text on whole backing pixels without a visualEffect layer.
/// Native grouped Forms can center a compact label at a half-point x origin.
private struct SettingsTextPixelAlignment: ViewModifier {
    @Environment(\.displayScale) private var displayScale
    @State private var correction = CGSize.zero

    func body(content: Content) -> some View {
        content
            .offset(correction)
            .onGeometryChange(for: CGPoint.self) { geometry in
                geometry.frame(in: .global).origin
            } action: { origin in
                // offset changes presentation, not the layout frame observed
                // here. Subtracting the previous correction makes a half-pixel
                // origin alternate between zero and half a pixel on relayout.
                let x = origin.x
                let y = origin.y
                correction = CGSize(width: (x * displayScale).rounded() / displayScale - x,
                                    height: (y * displayScale).rounded() / displayScale - y)
            }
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
                    .modifier(SettingsTextPixelAlignment())

                if let subtitle {
                    Text(subtitle)
                        .font(.system(size: SettingsTypography.subtitleSize * scale, weight: SettingsTypography.secondaryWeight))
                        .foregroundStyle(SettingsTypography.secondaryInk(scheme))
                        .modifier(SettingsTextPixelAlignment())
                        .fixedSize(horizontal: false, vertical: true)

                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .layoutPriority(1)
            Spacer(minLength: 12)
            control()
                .fixedSize(horizontal: true, vertical: false)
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
            .font(.system(size: SettingsTypography.subtitleSize * scale, weight: SettingsTypography.secondaryWeight))
            .foregroundStyle(SettingsTypography.secondaryInk(scheme))
            .modifier(SettingsTextPixelAlignment())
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
            .modifier(SettingsTextPixelAlignment())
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
                .font(.system(size: SettingsTypography.subtitleSize * scale, weight: SettingsTypography.secondaryWeight))
                .foregroundColor(isError
                    ? (scheme == .dark ? SoftmaxDesignTokens.Dark.danger : SoftmaxDesignTokens.Light.danger)
                    : SettingsTypography.secondaryInk(scheme))
                .modifier(SettingsTextPixelAlignment())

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
                .modifier(SettingsTextPixelAlignment())
        } else {
            content
        }
    }
}