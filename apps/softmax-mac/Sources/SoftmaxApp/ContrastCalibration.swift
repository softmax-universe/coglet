import SwiftUI

/// Isolated native regression for body raster legibility, not a category exemption.
/// The 13 pt regular token failed on macOS CI even with pure black on white;
/// 14 pt regular and 13 pt medium passed the same calibration (see native-verification).
struct ContrastCalibrationView: View {
    var scheme: ColorScheme = .light
    private var ink: Color { scheme == .dark ? SoftmaxDesignTokens.Dark.ink : SoftmaxDesignTokens.Light.ink }
    private var danger: Color { scheme == .dark ? SoftmaxDesignTokens.Dark.danger : SoftmaxDesignTokens.Light.danger }
    var body: some View {
        VStack(alignment: .leading, spacing: 20) {
            Text("Appearance").font(.system(size: SoftmaxDesignTokens.fontBody))
                .foregroundStyle(ink).accessibilityIdentifier("production-body-ink")
            Text("Microphone authorization is unavailable. Check System Settings → Privacy & Security → Microphone and restart Softmax.")
                .font(.system(size: SoftmaxDesignTokens.fontBody))
                .foregroundStyle(danger).accessibilityIdentifier("production-body-danger")
            Text("Appearance").font(.body).foregroundStyle(.primary).accessibilityIdentifier("native-body-primary")
            Form {
                Section("Grouped row text") {
                    SettingsRow(title: "Launch at login", subtitle: "Start Softmax when you sign in.") {
                        Toggle("Launch at login", isOn: .constant(false))
                            .labelsHidden().toggleStyle(.switch)
                    }
                    Text("Version 0.1.0").modifier(SettingsRowText())
                    Text("Allow on-demand screen capture until the runtime session ends.")
                        .modifier(SettingsBodyText())
                    Text("Microphone authorization is unavailable. Check System Settings → Privacy & Security → Microphone and restart Softmax.")
                        .modifier(SettingsRowText(isError: true)).modifier(SoftmaxErrorText())
                }
                Section {
                    SettingsRow(title: "Toggle mode", subtitle: "Press to start, press again to stop.") {
                        // This is text rather than the production native switch:
                        // use the audited leaf typography and pixel alignment too.
                        Text("On").modifier(SettingsRowText())
                    }
                } footer: {
                    SettingsSectionFooter(SettingsTypography.voicePrivacyNotice)
                        .accessibilityIdentifier("calibration-voice-privacy")
                }
            }
            .formStyle(.grouped)
            .environment(\.groupedSettingsText, true)
            .frame(height: 440)
        }
        .padding(24).frame(width: 760, height: 620, alignment: .topLeading)
        .background(scheme == .dark ? SoftmaxDesignTokens.Dark.background : SoftmaxDesignTokens.Light.background)
        .environment(\.colorScheme, scheme)
        .preferredColorScheme(scheme)
    }
}
