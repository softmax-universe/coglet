import CryptoKit
import SoftmaxCore
import SwiftUI

/// Hashed, so a host name never becomes a control ID that an app surface reader can list.
func discoveredComputerControlID(_ id: String) -> String {
    "settings.plugins.screen-sharing.add." + SHA256.hash(data: Data(id.utf8)).map { String(format: "%02x", $0) }.joined()
}

/// What was found, without saved computers and with each host once. Two names can give the same
/// host ("Mac mini" and "Mac-mini"), and two controls can't share an ID.
func screenSharingSuggestions(_ found: [DiscoveredComputer], saved: [RemoteComputer]) -> [DiscoveredComputer] {
    var seen = Set(saved.map { $0.host.lowercased() })
    return found.filter { seen.insert($0.id).inserted }
}

/// Settings -> Plugins -> Screen Sharing: saved computers (voice-addressable) and discovered
/// suggestions. Every control is `.localOnlySetting`, so none is guest-invokable.
struct ScreenSharingSettings: View {
    @ObservedObject var model: ShellModel
    @StateObject private var discoverer = RemoteComputerDiscoverer()
    @State private var computers: [RemoteComputer] = []
    @State private var newName = ""
    @State private var newAliases = ""
    @State private var newHost = ""
    @State private var failure: String?
    private let store = RemoteComputerStore()

    var body: some View {
        Section("Screen Sharing computers") {
            Text("Say “connect to <name>” to open macOS Screen Sharing. Use a Tailscale name, a .local name or an IP address. Passwords stay in Screen Sharing and your Keychain.")
                .font(.callout).foregroundStyle(.secondary)
            if computers.isEmpty { Text("No computers saved.").foregroundStyle(.secondary) }
            ForEach($computers) { $computer in editor($computer) }
            addRow
            if let failure { Text(failure).font(.callout).foregroundStyle(.red) }
        }
        .onAppear {
            computers = store.load()
            // Tests and design captures must not search the local network.
            if !model.testing { discoverer.startBrowsing() }
        }
        .onDisappear { discoverer.stopBrowsing() }
        Section("Discovered") {
            let suggestions = screenSharingSuggestions(discoverer.discovered, saved: computers)
            if suggestions.isEmpty { Text("Nothing new found on this network.").foregroundStyle(.secondary) }
            ForEach(suggestions) { found in
                SettingsRow(title: found.name, subtitle: found.host) {
                    Button("Add") { add(name: found.name, aliases: [], host: found.host) }
                        .localOnlySetting(id: discoveredComputerControlID(found.id), registry: model.appControls,
                            route: "plugins", label: "Add discovered computer", failure: model.appControlFailure)
                }
            }
            if discoverer.tailscaleAvailable {
                Button("Import Tailscale peers") { Task { await discoverer.importTailscalePeers() } }
                    .localOnlySetting(id: "settings.plugins.screen-sharing.tailscale_import", registry: model.appControls,
                        route: "plugins", label: "Import Tailscale peers", failure: model.appControlFailure)
            }
        }
    }

    private func editor(_ computer: Binding<RemoteComputer>) -> some View {
        let id = computer.wrappedValue.id
        return VStack(alignment: .leading, spacing: 6) {
            SettingsRow(title: computer.wrappedValue.name, subtitle: computer.wrappedValue.host) { EmptyView() }
            HStack(spacing: 8) {
                field("Name", text: computer.name)
                    .localOnlySetting(id: "settings.plugins.screen-sharing.\(id).name", registry: model.appControls,
                        route: "plugins", role: "text_field", label: "Computer name", failure: model.appControlFailure)
                field("Aliases, with commas", text: Binding(
                    get: { computer.wrappedValue.aliases.joined(separator: ", ") },
                    set: { computer.wrappedValue.aliases = Self.splitAliases($0) }))
                    .localOnlySetting(id: "settings.plugins.screen-sharing.\(id).aliases", registry: model.appControls,
                        route: "plugins", role: "text_field", label: "Computer aliases", failure: model.appControlFailure)
                field("Host", text: computer.host)
                    .localOnlySetting(id: "settings.plugins.screen-sharing.\(id).host", registry: model.appControls,
                        route: "plugins", role: "text_field", label: "Computer host", failure: model.appControlFailure)
                Button("Save") { persist() }
                    .localOnlySetting(id: "settings.plugins.screen-sharing.\(id).save", registry: model.appControls,
                        route: "plugins", label: "Save computer", failure: model.appControlFailure)
                Button("Remove", role: .destructive) {
                    computers.removeAll { $0.id == id }; persist()
                }
                .localOnlySetting(id: "settings.plugins.screen-sharing.\(id).remove", registry: model.appControls,
                    route: "plugins", label: "Remove computer", failure: model.appControlFailure)
            }
        }
    }

    private var addRow: some View {
        VStack(alignment: .leading, spacing: 6) {
            SettingsRow(title: "Add a computer", subtitle: "Host: name, name.local, or an IP address") { EmptyView() }
            HStack(spacing: 8) {
                field("Name", text: $newName)
                    .localOnlySetting(id: "settings.plugins.screen-sharing.new.name", registry: model.appControls,
                        route: "plugins", role: "text_field", label: "New computer name", failure: model.appControlFailure)
                field("Aliases, with commas", text: $newAliases)
                    .localOnlySetting(id: "settings.plugins.screen-sharing.new.aliases", registry: model.appControls,
                        route: "plugins", role: "text_field", label: "New computer aliases", failure: model.appControlFailure)
                field("Host", text: $newHost)
                    .localOnlySetting(id: "settings.plugins.screen-sharing.new.host", registry: model.appControls,
                        route: "plugins", role: "text_field", label: "New computer host", failure: model.appControlFailure)
                Button("Add") {
                    if add(name: newName, aliases: Self.splitAliases(newAliases), host: newHost) {
                        newName = ""; newAliases = ""; newHost = ""
                    }
                }
                .localOnlySetting(id: "settings.plugins.screen-sharing.new.add", registry: model.appControls,
                    route: "plugins", label: "Add computer", failure: model.appControlFailure)
            }
        }
    }

    /// Fields share the row's width. Fixed widths made the whole page wider than its window.
    private func field(_ title: String, text: Binding<String>) -> some View {
        TextField(title, text: text, prompt: Text(title)).labelsHidden()
            .frame(minWidth: 60, maxWidth: .infinity)
    }

    private static func splitAliases(_ text: String) -> [String] {
        text.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
    }

    @discardableResult
    private func add(name: String, aliases: [String], host: String) -> Bool {
        let name = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !name.isEmpty else { failure = "Enter a name."; return false }
        guard RemoteComputerHost.validated(host) != nil else {
            failure = "Host must be a name or IP address only: no vnc://, user:password@, port or path."; return false
        }
        computers.append(RemoteComputer(name: name, aliases: aliases, host: host))
        persist()
        return true
    }

    private func persist() {
        let invalid = computers.contains { RemoteComputerHost.validated($0.host) == nil || $0.name.trimmingCharacters(in: .whitespaces).isEmpty }
        store.save(computers)
        computers = store.load()
        failure = invalid ? "Computers with an empty name or invalid host were not saved." : nil
    }
}
