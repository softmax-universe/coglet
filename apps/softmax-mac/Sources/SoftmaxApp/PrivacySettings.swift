import AppKit
import CoreGraphics
import SoftmaxCore

/// Called only after ShellModel's test-mode guard; reads current OS authorization
/// rather than the UI snapshot, which may predate a System Settings change.
@MainActor enum NativePrivacySettings {
    static func open(_ pane: String, requestAccess: () -> Void) {
        guard let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?\(pane)") else { return }
        if pane == "Privacy_ListenEvent" {
            InputMonitoringSettings.open(status: .inputMonitoring(granted: CGPreflightListenEventAccess()),
                requestAccess: requestAccess,
                openSettings: { NSWorkspace.shared.open(url) })
        } else {
            NSWorkspace.shared.open(url)
        }
    }
}
