import SwiftUI
import SoftmaxAppSurface

/// The person's own choice to share what is said here with their cogent on Cogora (ADR-0072).
/// Off until they choose it, and `.localOnlySetting`, so the app surface refuses to turn it for a cogent.
struct CogentSharingRow: View {
    @AppStorage(CogentHubSupervisor.shareConversation) private var shares = false
    @ObservedObject var connection: CogentConnection
    let availability: Availability
    let registry: ControlRegistry
    let failure: (ControlRegistryFailure) -> Void
    let changed: () -> Void

    enum Availability: CaseIterable { case ready, anotherRouter }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            if connection.canSignOut {
                SettingsRow(title: "Softmax account", subtitle: "Signed in to your cogent on Cogora.") {
                    HStack(spacing: 10) {
                        StatusPill(title: "Signed in", tone: .good)
                        Button("Sign out", action: connection.signOut)
                            .localOnlySetting(id: "settings.connections.cogent_sign_out", registry: registry,
                                route: "connectedapps", label: "Sign out of Softmax", failure: failure)
                    }
                }
            } else if connection.isSignedIn {
                SettingsRow(title: "Softmax account", subtitle: "Signed in via cloudflared.") {
                    HStack(spacing: 10) {
                        StatusPill(title: "Signed in", tone: .good)
                        Button("Sign in with Softmax", action: connection.signIn)
                            .localOnlySetting(id: "settings.connections.cogent_sign_in", registry: registry,
                                route: "connectedapps", label: "Sign in with Softmax", failure: failure)
                    }
                }
            }
            SettingsRow(title: "Share conversations with my cogent", subtitle: Self.subtitle(availability)) {
                LocalSettingsSwitch("Share conversations with my cogent", isOn: Binding(
                    get: { shares }, set: { shares = $0; changed() }))
                    .labelsHidden().toggleStyle(.switch)
                    // Turning it off always works.
                    .disabled(availability != .ready && !shares)
                    .localOnlySetting(id: "settings.connections.share_conversation", registry: registry,
                        route: "connectedapps", role: "toggle", label: "Share conversations with my cogent",
                        verbs: ["toggle"], failure: failure)
            }
            if let notice = connection.notice {
                Text(notice).fixedSize(horizontal: false, vertical: true)
                if connection.offersSignIn {
                    Button("Sign in with Softmax", action: connection.signIn)
                        .buttonStyle(.borderedProminent)
                        .localOnlySetting(id: "settings.connections.cogent_sign_in", registry: registry,
                            route: "connectedapps", label: "Sign in with Softmax", failure: failure)
                }
            }
        }
    }

    static func subtitle(_ availability: Availability) -> String {
        let needs = switch availability {
        case .ready: "Sign in with Softmax if your cogent is signed out."
        case .anotherRouter: "Works only with this Mac\u{2019}s own router, and this Mac is paired with another one."
        }
        return "What you say to Softmax and its answers go to your cogent on Cogora, so it remembers them in Chrome and on the web too. Cogora keeps them and can\u{2019}t delete them yet. " + needs
    }
}
