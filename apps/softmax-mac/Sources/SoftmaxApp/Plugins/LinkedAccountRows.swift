import SoftmaxAppSurface
import SoftmaxCore
import SwiftUI

/// One row for each account at a service, and one to add another. The control catalog knows
/// them by number only, so no address is in it.
struct LinkedAccountRows: View {
    @ObservedObject var accounts: ConnectedAccounts
    let service: AccountService
    let linked: [LinkedAccount]
    let state: ConnectedAccounts.State
    let registry: ControlRegistry
    let failure: (ControlRegistryFailure) -> Void

    static let addSummary = "Babybear reads the default account."

    var body: some View {
        ForEach(Array(linked.enumerated()), id: \.element.id) { index, account in
            let number = index + 1
            let name = Self.name(account, number: number)
            PluginRow(symbol: "", title: name, summary: "", notes: Self.notes(account),
                      initial: String(name.prefix(1)).uppercased()) {
                HStack(spacing: 8) {
                    if account.expired {
                        button("Sign in again", of: name, number: number, id: "again") {
                            accounts.signInAgain(service, account: account.id)
                        }
                        .buttonStyle(.borderedProminent)
                    } else if account.isDefault {
                        SettingsSectionFooter("Default")
                    } else {
                        button("Make default", of: name, number: number, id: "default") {
                            accounts.makeDefault(service, account: account.id)
                        }
                    }
                    button("Disconnect", of: name, number: number, id: "disconnect") {
                        accounts.disconnect(service, account: account.id)
                    }
                }
                .disabled(state == .asking)
            }
        }
        PluginRow(symbol: "plus", title: "Add a \(service.name) account", summary: Self.addSummary,
                  notes: Self.addNotes(service, state: state, linked: linked)) {
            button("Add\u{2026}", of: "a \(service.name) account", number: nil, id: "add") { accounts.add(service) }
                .disabled(state == .asking)
        }
    }

    /// With working accounts but no default (what this Mac kept can't be read), one must be chosen.
    static func addNotes(_ service: AccountService, state: ConnectedAccounts.State,
                         linked: [LinkedAccount]) -> [PluginNote] {
        let choose = linked.contains { !$0.expired } && !linked.contains(where: \.isDefault)
        return (choose ? [PluginNote(text: "Choose a default account to read it.", isError: true)] : [])
            + (state == .connected ? service.permission.map { [PluginNote(text: $0)] } ?? [] : [])
    }

    static func name(_ account: LinkedAccount, number: Int) -> String {
        account.address.isEmpty ? "Account \(number)" : account.address
    }

    static func notes(_ account: LinkedAccount) -> [PluginNote] {
        account.expired ? [PluginNote(text: "Sign-in expired", isError: true)] : []
    }

    private func button(_ title: String, of name: String, number: Int?, id: String,
                        action: @escaping () -> Void) -> some View {
        let part = number.map { ".\($0)" } ?? ""
        let spoken = number.map { "\(service.name) account \($0)" } ?? "\(service.name) account"
        return Button(title, action: action)
            .accessibilityLabel("\(title) \(name)")
            .localOnlySetting(id: "settings.plugins.\(service.pluginID).account\(part).\(id)", registry: registry,
                route: "plugins", label: "\(title) \(spoken)", failure: failure)
    }
}
