import AppKit
import SwiftUI

/// This settings group has no guest-invokable controls. Changes to the
/// automation allowlist and the supervised-drive switch require local UI.
struct MacOSAutomationSettings: View {
    @State private var drive = false
    @State private var finder = false
    @State private var allowed: [String] = []
    @State private var shortcut = ""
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
            Text("Allow only trusted Shortcuts. They run with your macOS permissions and may receive coglet-supplied text as a JSON array.")
            HStack {
                TextField("Exact Shortcut name", text: $shortcut)
                Button("Allow Shortcut") {
                    policy.allow(shortcut)
                    allowed = policy.shortcuts
                    shortcut = ""
                }.disabled(!MacOSAutomationAllowlist.validShortcutName(shortcut) || policy.permits(shortcut) || allowed.count >= 64)
            }
            ForEach(allowed.indices, id: \.self) { index in
                HStack {
                    Text(allowed[index])
                    Spacer()
                    Button("Remove") {
                        policy.remove(allowed[index])
                        allowed = policy.shortcuts
                    }
                    .accessibilityLabel("Remove \(allowed[index])")
                }
            }
        }
        .onAppear {
            drive = policy.stepEnabled
            finder = policy.templateEnabled
            allowed = policy.shortcuts
        }
    }

    private func openPrivacy(_ pane: String) {
        if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?\(pane)") {
            NSWorkspace.shared.open(url)
        }
    }
}
