import SwiftUI
import Speech
import SoftmaxCore

/// Status reads only: permission is still requested at the first local transcription.
/// Re-read when returning from System Settings, including while this page remains open.
struct SpeechRecognitionSettings: View {
    let readStatus: () -> SFSpeechRecognizerAuthorizationStatus
    let openSettings: () -> Void
    var textFrameChanged: ((CGRect) -> Void)? = nil
    var buttonFrameChanged: ((CGRect) -> Void)? = nil
    @State private var denied = false

    var body: some View {
        Group {
            if denied {
                VStack(alignment: .leading, spacing: 8) {
                    SettingsErrorLine(text: VoiceNotices.speechPermission, frameChanged: textFrameChanged)
                    Button("Open Speech Recognition Settings", action: openSettings)
                        .buttonStyle(.bordered)
                        .softmaxFont(SettingsTypography.labelSize)
                        .fixedSize(horizontal: false, vertical: true)
                        .accessibilityIdentifier("settings.audio.speech_recognition")
                        .onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: { buttonFrameChanged?($0) }
                }
            }
        }
        .onAppear { refresh() }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in refresh() }
    }

    private func refresh() { denied = readStatus() == .denied }
}
