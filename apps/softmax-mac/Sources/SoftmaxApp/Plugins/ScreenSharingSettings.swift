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
    var store = RemoteComputerStore()
    var importFailure: String? = nil
    var frameChanged: ((String, CGRect) -> Void)? = nil

    init(model: ShellModel, store: RemoteComputerStore = RemoteComputerStore(),
         failure: String? = nil, importFailure: String? = nil,
         frameChanged: ((String, CGRect) -> Void)? = nil) {
        self.model = model
        self.store = store
        self.importFailure = importFailure
        self.frameChanged = frameChanged
        _failure = State(initialValue: failure)
    }

    var body: some View {
        Section("Screen Sharing computers") {
            SettingsSectionFooter("Say “connect to <name>” to open macOS Screen Sharing. Use a Tailscale name, a .local name or an IP address. Passwords stay in Screen Sharing and your Keychain.")
                .pluginSettingsFrame("help", report: frameChanged)
            if computers.isEmpty { SettingsSectionFooter("No computers saved.").pluginSettingsFrame("empty", report: frameChanged) }
            ForEach($computers) { $computer in editor($computer) }
            addRow
            if let failure {
                Text(failure).softmaxFont(SettingsTypography.subtitleSize, weight: SettingsTypography.secondaryWeight)
                    .modifier(SoftmaxErrorText()).fixedSize(horizontal: false, vertical: true)
                    .pluginSettingsFrame("error", report: frameChanged)
            }
        }
        .onAppear {
            computers = store.load()
            // Tests and design captures must not search the local network.
            if !model.testing { discoverer.startBrowsing() }
        }
        .onDisappear { discoverer.stopBrowsing() }
        Section("Discovered") {
            let suggestions = screenSharingSuggestions(discoverer.discovered, saved: computers)
            if suggestions.isEmpty { SettingsSectionFooter("Nothing new found on this network.").pluginSettingsFrame("discovered.empty", report: frameChanged) }
            ForEach(suggestions) { found in
                SettingsRow(title: found.name, subtitle: found.host) {
                    Button("Add") { add(name: found.name, aliases: [], host: found.host) }
                        .localOnlySetting(id: discoveredComputerControlID(found.id), registry: model.appControls,
                            route: "plugins", label: "Add discovered computer", failure: model.appControlFailure)
                }
            }
            if let failure = importFailure ?? discoverer.tailscaleImportFailure {
                Text(failure).softmaxFont(SettingsTypography.subtitleSize, weight: SettingsTypography.secondaryWeight)
                    .modifier(SoftmaxErrorText()).fixedSize(horizontal: false, vertical: true)
                    .pluginSettingsFrame("discovered.error", report: frameChanged)
            }
            if discoverer.tailscaleAvailable {
                Button("Import Tailscale peers") { Task { await discoverer.importTailscalePeers() } }
                    .disabled(discoverer.importingTailscale)
                    .localOnlySetting(id: "settings.plugins.screen-sharing.tailscale_import", registry: model.appControls,
                        route: "plugins", label: "Import Tailscale peers", failure: model.appControlFailure)
                    .pluginSettingsFrame("settings.plugins.screen-sharing.tailscale_import", report: frameChanged)
            }
        }
    }

    private func editor(_ computer: Binding<RemoteComputer>) -> some View {
        let id = computer.wrappedValue.id, name = computer.wrappedValue.name
        return VStack(alignment: .leading, spacing: 6) {
            SettingsRow(title: name, subtitle: computer.wrappedValue.host) { EmptyView() }
            VStack(alignment: .leading, spacing: 8) {
                field("Name", label: "Name of \(name)", text: computer.name)
                    .localOnlySetting(id: "settings.plugins.screen-sharing.\(id).name", registry: model.appControls,
                        route: "plugins", role: "text_field", label: "Computer name", failure: model.appControlFailure)
                    .pluginSettingsFrame("settings.plugins.screen-sharing.\(id).name", report: frameChanged)
                AliasesField(label: "Aliases of \(name)", aliases: computer.aliases)
                    .localOnlySetting(id: "settings.plugins.screen-sharing.\(id).aliases", registry: model.appControls,
                        route: "plugins", role: "text_field", label: "Computer aliases", failure: model.appControlFailure)
                    .pluginSettingsFrame("settings.plugins.screen-sharing.\(id).aliases", report: frameChanged)
                field("Host", label: "Host of \(name)", text: computer.host)
                    .localOnlySetting(id: "settings.plugins.screen-sharing.\(id).host", registry: model.appControls,
                        route: "plugins", role: "text_field", label: "Computer host", failure: model.appControlFailure)
                    .pluginSettingsFrame("settings.plugins.screen-sharing.\(id).host", report: frameChanged)
                HStack(spacing: 8) {
                    Button("Save") { persist() }
                        .localOnlySetting(id: "settings.plugins.screen-sharing.\(id).save", registry: model.appControls,
                            route: "plugins", label: "Save computer", failure: model.appControlFailure)
                        .pluginSettingsFrame("settings.plugins.screen-sharing.\(id).save", report: frameChanged)
                    Button("Remove", role: .destructive) {
                        computers.removeAll { $0.id == id }; persist()
                    }
                        .localOnlySetting(id: "settings.plugins.screen-sharing.\(id).remove", registry: model.appControls,
                            route: "plugins", label: "Remove computer", failure: model.appControlFailure)
                        .pluginSettingsFrame("settings.plugins.screen-sharing.\(id).remove", report: frameChanged)
                }
            }
        }
    }

    private var addRow: some View {
        VStack(alignment: .leading, spacing: 6) {
            SettingsRow(title: "Add a computer", subtitle: "Host: name, name.local, or an IP address. Put commas between aliases.") { EmptyView() }
            VStack(alignment: .leading, spacing: 8) {
                field("Name", label: "New computer name", text: $newName)
                    .localOnlySetting(id: "settings.plugins.screen-sharing.new.name", registry: model.appControls,
                        route: "plugins", role: "text_field", label: "New computer name", failure: model.appControlFailure)
                    .pluginSettingsFrame("settings.plugins.screen-sharing.new.name", report: frameChanged)
                field("Aliases", label: "New computer aliases", text: $newAliases)
                    .localOnlySetting(id: "settings.plugins.screen-sharing.new.aliases", registry: model.appControls,
                        route: "plugins", role: "text_field", label: "New computer aliases", failure: model.appControlFailure)
                    .pluginSettingsFrame("settings.plugins.screen-sharing.new.aliases", report: frameChanged)
                field("Host", label: "New computer host", text: $newHost)
                    .localOnlySetting(id: "settings.plugins.screen-sharing.new.host", registry: model.appControls,
                        route: "plugins", role: "text_field", label: "New computer host", failure: model.appControlFailure)
                    .pluginSettingsFrame("settings.plugins.screen-sharing.new.host", report: frameChanged)
                Button("Add") {
                    if add(name: newName, aliases: splitAliases(newAliases), host: newHost) {
                        newName = ""; newAliases = ""; newHost = ""
                    }
                }
                .localOnlySetting(id: "settings.plugins.screen-sharing.new.add", registry: model.appControls,
                    route: "plugins", label: "Add computer", failure: model.appControlFailure)
                    .pluginSettingsFrame("settings.plugins.screen-sharing.new.add", report: frameChanged)
            }
        }
    }

    @discardableResult
    private func add(name: String, aliases: [String], host: String) -> Bool {
        let name = name.trimmingCharacters(in: .whitespacesAndNewlines)
        let computer = RemoteComputer(name: name, aliases: aliases, host: host)
        if let problem = RemoteComputerStore.problem(computer) { failure = problem; return false }
        computers.append(computer)
        persist()
        return true
    }

    private func persist() {
        let (shown, problems) = store.saveEdits(computers)
        computers = shown
        failure = problems.isEmpty ? nil : problems.joined(separator: "\n")
    }
}

/// Stacked fields use the detail width at every text size. Fixed widths made the whole page wider than its window.
/// The border is needed because a form draws a plain field with no edge.
@MainActor private func field(_ title: String, label: String, text: Binding<String>) -> some View {
    ComputerTextField(title: title, label: label, text: text)
}

private struct ComputerTextField: View {
    let title: String
    let label: String
    @Binding var text: String
    @Environment(\.softmaxTextScale) private var scale

    var body: some View {
        if scale == 1 {
            // Preserve the Form's inherited font and intrinsic field geometry.
            // Even .font(nil) clears the inherited font; a 25 pt minimum also
            // moves subsequent rows when the Form's native control is shorter.
            nativeField.frame(minWidth: 60, maxWidth: .infinity)
        } else {
            nativeField
                .font(.system(size: SoftmaxDesignTokens.fontBody * scale))
                .frame(minWidth: 60, maxWidth: .infinity, minHeight: ceil(25 * scale))
        }
    }

    private var nativeField: some View {
        TextField(title, text: $text, prompt: Text(title)).labelsHidden()
            .textFieldStyle(.roundedBorder)
            .accessibilityLabel(label)
    }
}

/// Keeps what the person types. Text made again from the split aliases would lose each comma
/// as soon as it was typed.
private struct AliasesField: View {
    let label: String
    @Binding var aliases: [String]
    @State private var text: String

    init(label: String, aliases: Binding<[String]>) {
        self.label = label
        _aliases = aliases
        _text = State(initialValue: aliases.wrappedValue.joined(separator: ", "))
    }

    var body: some View {
        field("Aliases", label: label, text: $text)
            .onChange(of: text) { _, typed in aliases = splitAliases(typed) }
            // Saving can drop some, and reloading brings back the saved ones.
            .onChange(of: aliases) {
                if splitAliases(text) != aliases { text = aliases.joined(separator: ", ") }
            }
    }
}

private func splitAliases(_ text: String) -> [String] {
    text.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
}
