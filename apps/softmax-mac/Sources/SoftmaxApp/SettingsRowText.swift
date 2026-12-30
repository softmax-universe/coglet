import SwiftUI
import SoftmaxAppSurface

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
<<<<<<< 771f8fcff00e99b947604c8948115d989cb0e573
    static let voicePrivacyNotice = "Push-to-talk is the default. Hands-Free is an explicit opt-in for this session and uses hardware echo cancellation. Selecting a cloud voice permits sending captured speech to that provider. Press the talk shortcut to mute Hands-Free immediately. Provider keys stay on the router. Hands-Free stops on route failure. A failed PTT cloud route falls back to on-device speech or text, never another cloud provider."
=======
    static let voicePrivacyNotice = "Push-to-talk is the default. Hands-Free is an explicit, session-only opt-in with voice processing and echo cancellation. While enabled, the microphone stays live during replies. Selecting a cloud voice permits sending captured audio to that provider. Provider keys stay on the hub. A failed cloud route falls back to on-device speech or text, never another cloud provider."
>>>>>>> a895900830bdd5c3aa8825af7cead62a68307e33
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

/// A line under a plugin's description that must be seen without opening anything.
struct PluginNote: Hashable {
    let text: String
    var isError = false
}

/// One plugin: icon, name, a short description and its control. Text wraps at large sizes.
struct PluginRow<Control: View>: View {
    let symbol: String
    let title: String
    let summary: String
    var notes: [PluginNote] = []
    /// A person's account shows a letter in a circle where a plugin shows its symbol.
    var initial: String? = nil
    @ViewBuilder var control: () -> Control
    @Environment(\.colorScheme) private var scheme
    @Environment(\.softmaxTextScale) private var scale

    var body: some View {
        HStack(spacing: 12) {
            tile
                .foregroundStyle(ink)
                .frame(width: 30, height: 30)
                .background(scheme == .dark ? SoftmaxDesignTokens.Dark.background : SoftmaxDesignTokens.Light.background,
                            in: RoundedRectangle(cornerRadius: initial == nil ? 8 : 15))
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 3) {
                line(title, size: SettingsTypography.labelSize, weight: .semibold, color: ink)
                if !summary.isEmpty {
                line(summary, size: SettingsTypography.subtitleSize, weight: SettingsTypography.secondaryWeight,
                     color: SettingsTypography.secondaryInk(scheme))
                }
                ForEach(notes, id: \.self) { note in
                    line(note.text, size: SettingsTypography.subtitleSize, weight: SettingsTypography.secondaryWeight,
                         color: note.isError ? (scheme == .dark ? SoftmaxDesignTokens.Dark.danger : SoftmaxDesignTokens.Light.danger)
                            : SettingsTypography.secondaryInk(scheme))
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .layoutPriority(1)
            control()
                .fixedSize(horizontal: true, vertical: false)
        }
        .frame(minHeight: 46)
        .padding(.vertical, 4)
    }

    private var ink: Color { scheme == .dark ? SoftmaxDesignTokens.Dark.ink : SoftmaxDesignTokens.Light.ink }

    @ViewBuilder private var tile: some View {
        if let initial {
            Text(initial).font(.system(size: 14, weight: .semibold))
        } else {
            Image(systemName: symbol).font(.system(size: 15, weight: .semibold))
        }
    }

    private func line(_ text: String, size: CGFloat, weight: Font.Weight, color: Color) -> some View {
        Text(text)
            .font(.system(size: size * scale, weight: weight))
            .foregroundStyle(color)
            .modifier(SettingsTextPixelAlignment())
            .fixedSize(horizontal: false, vertical: true)
    }
}

struct StatusPill: View {
    /// Tone is a leading dot only; label ink stays the audited secondary ink.
    enum Tone { case neutral, good, attention }
    let title: String
    var tone: Tone = .neutral
    @Environment(\.colorScheme) private var scheme
    @Environment(\.softmaxTextScale) private var scale
    var body: some View {
        HStack(spacing: 5) {
            if tone != .neutral {
                Circle().fill(dot).frame(width: 7, height: 7).accessibilityHidden(true)
            }
            Text(title)
                .font(.system(size: SettingsTypography.subtitleSize * scale, weight: .medium))
                .foregroundStyle(SettingsTypography.secondaryInk(scheme))
                .modifier(SettingsTextPixelAlignment())
        }
            .padding(.horizontal, 8).padding(.vertical, 3)
            .background(scheme == .dark ? SoftmaxDesignTokens.Dark.background : SoftmaxDesignTokens.Light.background,
                        in: Capsule())
    }

    private var dot: Color {
        switch tone {
        case .good: Color(.sRGB, red: 0.13, green: 0.62, blue: 0.30, opacity: 1)
        case .attention: Color(.sRGB, red: 0.90, green: 0.60, blue: 0.05, opacity: 1)
        case .neutral: .clear
        }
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
/// Collapsed-by-default developer disclosure with a trailing status pill.
struct AdvancedDisclosure<Content: View>: View {
    let title: String
    let pill: String
    var tone: StatusPill.Tone = .neutral
    let id: String
    let registry: ControlRegistry
    let failure: (ControlRegistryFailure) -> Void
    @State private var expanded = false
    @ViewBuilder var content: () -> Content
    var body: some View {
        // Same button pattern as RuntimeSettings: a native Button carries the
        // click action for the AX audit, and its identifier is unique.
        VStack(alignment: .leading, spacing: 12) {
            Button {
                expanded.toggle()
            } label: {
                HStack {
                    Label(title, systemImage: expanded ? "chevron.down" : "chevron.right")
                    Spacer()
                    StatusPill(title: pill, tone: tone)
                }
            }
            .buttonStyle(.borderless)
            .accessibilityValue(expanded ? "Expanded" : "Collapsed")
            .coglet(id: id, registry: registry, window: "settings", route: "connectedapps",
                role: "disclosure", label: title, verbs: ["toggle"], value: {
                    .map([.init("kind", .text("boolean")), .init("value", .boolean(expanded))])
                }, failure: failure, invoke: { args in
                    guard case .map(let fields) = args,
                          let field = fields.first(where: { $0.key == "value" }),
                          case .boolean(let value) = field.value else { throw ControlRegistryFailure.unsupported }
                    expanded = value
                })
            if expanded { content() }
        }
    }
}
