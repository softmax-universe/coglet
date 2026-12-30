import Darwin
import Foundation
import SoftmaxAppSurface
import SoftmaxCore
import SwiftUI

/// Asks the hub about an account, over its private socket.
enum HubAccounts {
    /// Signing in or out takes the hub a few requests to Composio.
    private static let limit: TimeInterval = 60

    static func ask(_ service: AccountService, _ action: AccountAction, account: String?, root: URL) async -> AccountAnswer {
        await inBackground {
            exchange(service.rawValue, action.rawValue, account: account, root: root).map { AccountAnswer($0, for: service) } ?? .failed
        }
    }

    /// The client ID that the person keeps for Softmax on all their Macs, if there is one.
    static func spotifyClientID(root: URL) async -> String? {
        await inBackground { exchange("spotify", "client_id", root: root)?["client_id"] as? String }
    }

    private static func inBackground<Answer: Sendable>(_ work: @escaping @Sendable () -> Answer) async -> Answer {
        await withCheckedContinuation { continuation in
            DispatchQueue.global(qos: .userInitiated).async { continuation.resume(returning: work()) }
        }
    }

    private static func exchange(_ service: String, _ action: String, account: String? = nil, root: URL) -> [String: Any]? {
        let fd = Darwin.socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else { return nil }
        defer { close(fd) }
        do {
            try ComputerDomainBridge.connect(fd, root: root)
            var question = ["kind": "account", "service": service, "do": action]
            question["account"] = account
            try ComputerDomainBridge.write(question, fd: fd)
            return try ComputerDomainBridge.read(fd: fd, deadline: Date().addingTimeInterval(limit))
        } catch { return nil }
    }
}

/// An account on one line with its one button. The button also switches the plugin on; the switch
/// that turns it off on this Mac only is under Privacy and access.
struct AccountRow: View {
    @ObservedObject var accounts: ConnectedAccounts
    @ObservedObject var plugins: PluginRegistry
    let service: AccountService
    let registry: ControlRegistry
    let failure: (ControlRegistryFailure) -> Void

    var body: some View {
        let enabled = plugins.isEnabled(service.pluginID)
        let state = Self.shown(accounts.state(service), enabled: enabled)
        let text = PluginPresentation(service.descriptor)
        let linked = enabled ? accounts.accounts(service) : []
        PluginRow(symbol: text.symbol, title: text.title, summary: text.line, notes: Self.notes(service, state)) {
            // With accounts listed, each has its own buttons below.
            if Self.hasButton(state, listed: !linked.isEmpty) {
                Button(Self.button(state)) {
                    if state == .signingIn, !linked.isEmpty { accounts.openAgain(service) } else { press(state, enabled: enabled) }
                }
                    .disabled(state == .asking)
                    .accessibilityLabel("\(Self.button(state)) \(service.name)")
                    .localOnlySetting(id: "settings.plugins.\(service.pluginID).account", registry: registry,
                        route: "plugins", label: "\(service.name) account", failure: failure)
            }
        }
        // Nothing is asked about a plugin that is off.
        .onAppear { if enabled { accounts.look(service) } }
        .onChange(of: enabled) { _, on in if on { accounts.look(service) } }
        if !linked.isEmpty {
            LinkedAccountRows(accounts: accounts, service: service, linked: linked, state: state,
                              registry: registry, failure: failure)
        }
    }

    private func press(_ state: ConnectedAccounts.State, enabled: Bool) {
        guard enabled else {
            plugins.setEnabled(true, id: service.pluginID)
            accounts.connect(service)
            return
        }
        switch state {
        case .connected: accounts.disconnect(service)
        case .failed, .noKey, .unknown: accounts.look(service)
        case .notConnected, .forgotten, .signingIn, .asking: accounts.connect(service)
        }
    }

    /// A plugin that is off offers to connect. `forgotten` stays on show.
    static func shown(_ state: ConnectedAccounts.State, enabled: Bool) -> ConnectedAccounts.State {
        enabled || state == .forgotten ? state : .notConnected
    }

    static func hasButton(_ state: ConnectedAccounts.State, listed: Bool) -> Bool {
        !listed || [.signingIn, .failed, .noKey, .unknown].contains(state)
    }

    static func button(_ state: ConnectedAccounts.State) -> String {
        switch state {
        case .connected: return "Disconnect"
        case .failed, .noKey, .unknown: return "Try again"
        case .signingIn: return "Open sign-in again"
        case .notConnected, .forgotten, .asking: return "Connect\u{2026}"
        }
    }
    static let googlePermission = "Google will ask to let Composio read, send and delete your mail. Softmax only searches and reads."
    static let disconnectReach = "Disconnect also signs out your other Macs that have the same login name."

    /// What the row says without being opened. Google's permission is on show whenever the
    /// button can open its sign-in page.
    static func notes(_ service: AccountService, _ state: ConnectedAccounts.State) -> [PluginNote] {
        let permission = service == .gmail ? [PluginNote(text: googlePermission)] : []
        switch state {
        // Said beside the button, before it is pressed: it reaches beyond this Mac.
        case .connected: return [PluginNote(text: disconnectReach)]
        case .notConnected: return permission
        case .signingIn: return [PluginNote(text: "Finish signing in to \(service.name) in your browser.")] + permission
        case .unknown, .asking: return [PluginNote(text: "Asking \(service.name)\u{2026}")] + permission
        case .noKey:
            return [PluginNote(text: "Softmax can't reach Composio. The Composio key is missing or was refused on this Mac.", isError: true)]
        case .failed:
            return [PluginNote(text: "Couldn't check \(service.name). Check that Softmax's runtime is running and that you are online.", isError: true)]
        case .forgotten:
            let name = service == .gmail ? "Google" : service.name
            return [PluginNote(text: "\(name) did not confirm the disconnect. To be sure, look for Composio among the apps you have allowed there, and remove it.", isError: true)] + permission
        }
    }
}
