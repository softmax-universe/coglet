import Combine
import Foundation

/// App-wide sign-in visibility, independent of whether the Console is open.
/// Reuses its credential reader; no token or account name enters published UI state.
@MainActor
final class CogentConnection: ObservableObject {
    @Published private(set) var state: ConsoleCohort.Cloud = .loading
    private let reader: ConsoleCohortReader
    private var watching = false
    private var needsRecovery = false
    var recovered: (() -> Void)?

    init(reader: ConsoleCohortReader = ConsoleCohortReader()) { self.reader = reader }

    func configure(enabled: Bool) {
        guard enabled != watching else { return }
        watching = enabled
        if !enabled {
            reader.stop()
            state = .loading
            needsRecovery = false
            return
        }
        reader.changed = { [weak self] in self?.readChanged() }
        reader.start(hubRoot: { nil }, isWatched: { [weak self] in self?.watching == true })
    }

    private func readChanged() {
        state = reader.cohort.cloud
        if state == .signedOut { needsRecovery = true }
        if state == .loaded, needsRecovery {
            needsRecovery = false
            recovered?()
        }
    }

    var offersSignIn: Bool { watching && state == .signedOut }
    var notice: String? {
        guard watching else { return nil }
        switch state {
        case .signedOut: return "Your cogent is signed out. Conversations from Chrome and the web are not being shared."
        case .signingIn: return "Finish signing in to your cogent in your browser."
        case .refused: return "Cogora refused access. Signing in again does not grant access."
        case .failed: return "Could not check the connection to your cogent."
        default: return nil
        }
    }

    /// Only native user actions call this; app-control invocations must refuse.
    func signIn() { if offersSignIn { reader.signIn() } }
}

extension ShellModel {
    func configureCogentConnection() {
        cogentConnection.recovered = { [weak self] in self?.localHubSupervisor?.restart() }
        cogentConnection.configure(enabled: !testing && localHubSupervisor != nil
            && hubConnection?.isLocalManaged != false
            && UserDefaults.standard.bool(forKey: CogentHubSupervisor.shareConversation))
    }
}
