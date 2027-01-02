import Combine
import Foundation

/// App-wide sign-in visibility, independent of whether the Console is open.
/// Reuses its credential reader; no token or account name enters published UI state.
@MainActor
final class CogentConnection: ObservableObject {
    @Published private(set) var state: ConsoleCohort.Cloud = .loading
    @Published private(set) var nativeSignedIn = false
    @Published private(set) var sharesConversation = false
    private let reader: ConsoleCohortReader
    private let session: SoftmaxSignInSession?
    private var sessionCancellable: AnyCancellable?
    private var watching = false

    init(reader: ConsoleCohortReader = ConsoleCohortReader(), session: SoftmaxSignInSession? = nil) {
        self.reader = reader
        self.session = session
        self.nativeSignedIn = session?.signedIn ?? false
        self.sessionCancellable = session?.$signedIn.sink { [weak self] signedIn in
            guard let self else { return }
            self.nativeSignedIn = signedIn
            if self.watching { self.reader.refreshCloudNow() }
        }
    }

    func configure(enabled: Bool, sharesConversation: Bool = false) {
        self.sharesConversation = sharesConversation
        guard enabled != watching else { return }
        watching = enabled
        if !enabled {
            reader.stop()
            state = .loading
            return
        }
        reader.changed = { [weak self] in self?.readChanged() }
        reader.startCloudOnly()
    }

    private func readChanged() {
        state = reader.cohort.cloud
    }

    var offersSignIn: Bool { watching && state == .signedOut }
    var isSignedIn: Bool { watching && (state == .loaded || nativeSignedIn) }
    var canSignOut: Bool { watching && nativeSignedIn }

    var notice: String? {
        guard watching else { return nil }
        switch state {
        case .signedOut:
            return sharesConversation
                ? "Your cogent is signed out. Conversations from Chrome and the web are not being shared."
                : "Your cogent is signed out."
        case .signingIn: return "Finish signing in to Softmax in your browser."
        case .refused: return "Cogora refused access. Signing in again does not grant access."
        case .failed: return "Could not check the connection to your cogent."
        default: return nil
        }
    }

    /// Only native user actions call this; app-control invocations must refuse.
    func signIn() {
        if offersSignIn || (session != nil && isSignedIn && !canSignOut) {
            reader.signIn()
        }
    }

    /// Only native user actions call this; app-control invocations must refuse.
    func signOut() {
        guard canSignOut else { return }
        session?.signOut()
        reader.refreshCloudNow()
    }
}

extension ShellModel {
    func configureCogentConnection() {
        let shares = UserDefaults.standard.bool(forKey: CogentHubSupervisor.shareConversation)
        let enabled = !testing && localHubSupervisor != nil && hubConnection?.isLocalManaged != false
        cogentConnection.configure(enabled: enabled, sharesConversation: shares)
        bearAppearanceReader.configure(enabled: enabled)
    }
}
