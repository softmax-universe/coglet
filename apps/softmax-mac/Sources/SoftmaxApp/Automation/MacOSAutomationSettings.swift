import AppKit
import SwiftUI

/// This settings group has no guest-invokable controls. Changes to the
/// automation allowlist and the supervised-drive switch require local UI.
struct MacOSAutomationSettings: View {
    @State private var drive = false
    @State private var finder = false
    private let policy = MacOSAutomationAllowlist.shared

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("macOS automation").font(.headline)
            Toggle("Supervised Drive", isOn: $drive)
                .onChange(of: drive) { _, enabled in policy.stepEnabled = enabled }
            if drive {
                Text("Bring the target app to the front before requesting a step. Each step asks for approval. Press Escape to stop.")
                HStack {
                    Button("Accessibility Settings") { openPrivacy("Privacy_Accessibility") }
                    Button("Input Monitoring Settings") { openPrivacy("Privacy_ListenEvent") }
                }
            }
            Toggle("Allow Finder window counts by name", isOn: $finder)
                .onChange(of: finder) { _, enabled in policy.templateEnabled = enabled }
            Text("Shortcuts are unavailable until their immutable workflow effects can be reviewed. Existing name allowlists do not authorize execution.")
        }
        .onAppear {
            drive = policy.stepEnabled
            finder = policy.templateEnabled
        }
    }

    private func openPrivacy(_ pane: String) {
        if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?\(pane)") {
            NSWorkspace.shared.open(url)
        }
    }
}
