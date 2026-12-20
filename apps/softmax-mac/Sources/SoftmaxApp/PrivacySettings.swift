import AppKit
import CoreGraphics
@preconcurrency import ApplicationServices
import SoftmaxCore

/// Called only after ShellModel's test-mode guard; reads current OS authorization
/// rather than the UI snapshot, which may predate a System Settings change.
@MainActor enum NativePrivacySettings {
    static func open(_ pane: String, testing: Bool = false,
                     inputMonitoringGranted: () -> Bool = { CGPreflightListenEventAccess() },
                     openSettings: (URL) -> Void = { NSWorkspace.shared.open($0) },
                     requestAccess: () -> Void) {
        guard !testing else { return }
        guard let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?\(pane)") else { return }
        if pane == "Privacy_ListenEvent" {
            InputMonitoringSettings.open(status: .inputMonitoring(granted: inputMonitoringGranted()),
                requestAccess: requestAccess,
                openSettings: { openSettings(url) })
        } else {
            if pane == "Privacy_Accessibility", !AXIsProcessTrusted() {
                _ = AXIsProcessTrustedWithOptions([kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String: true] as CFDictionary)
            }
            if pane == "Privacy_ScreenCapture", !CGPreflightScreenCaptureAccess() {
                _ = CGRequestScreenCaptureAccess()
            }
            openSettings(url)
        }
    }
}
