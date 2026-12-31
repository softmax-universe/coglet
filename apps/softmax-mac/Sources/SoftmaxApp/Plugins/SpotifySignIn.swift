import AppKit
import Network
import SoftmaxAppSurface
import SoftmaxCore
import SwiftUI

enum SpotifyWeb {
    private final class NoRedirects: NSObject, URLSessionTaskDelegate {
        func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
                        newRequest request: URLRequest, completionHandler: @escaping @Sendable (URLRequest?) -> Void) {
            completionHandler(nil)
        }
    }

    /// One request, with nothing cached or kept, and over when its time is up.
    @Sendable static func send(_ request: URLRequest) async throws -> (Data, Int) {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.timeoutIntervalForResource = request.timeoutInterval
        configuration.httpShouldSetCookies = false
        let session = URLSession(configuration: configuration, delegate: NoRedirects(), delegateQueue: nil)
        defer { session.finishTasksAndInvalidate() }
        let (data, response) = try await session.data(for: request)
        return (data, (response as? HTTPURLResponse)?.statusCode ?? 0)
    }
}

/// For UI tests, which must not see the person's sign-in.
final class EmptyKeychain: HubKeychain {
    func read(service: String) throws -> Data? { nil }
    func add(_ data: Data, service: String, accessibility: HubKeyAccessibility) throws { throw HubError.storage }
    func delete(service: String) throws {}
}

/// Opens Spotify's sign-in page in the browser and waits on this Mac's loopback address for its answer.
@MainActor final class SpotifySignInFlow: ObservableObject {
    enum State: Equatable { case idle, waiting, failed(String) }
    static let patience: Duration = .seconds(300)
    // This registered address must not change when another process owns the port.
    static let callbackPort: UInt16 = 43827
    static let callbackAddress = "http://127.0.0.1:\(callbackPort)\(SpotifySignIn.path)"

    @Published private(set) var state: State = .idle
    private let account: SpotifyAccount
    private let openPage: @MainActor (URL) -> Void
    private let findID: @MainActor () async -> String?
    private var listener: NWListener?
    private var attempt: SpotifySignIn?
    private var timer: Task<Void, Never>?
    private var exchange: Task<Void, Never>?

    init(account: SpotifyAccount, findID: @escaping @MainActor () async -> String? = { nil },
         openPage: @escaping @MainActor (URL) -> Void = { NSWorkspace.shared.open($0) }) {
        self.account = account
        self.findID = findID
        self.openPage = openPage
    }

    /// Fills in the ID that the person keeps for all their Macs, unless this one has its own.
    func lookForID() async {
        guard account.clientID.isEmpty, let id = await findID(), SpotifySignIn.validClientID(id),
              account.clientID.isEmpty else { return }
        account.clientID = id
    }

    func start() {
        cancel()
        let client = account.clientID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard SpotifySignIn.validClientID(client) else {
            state = .failed("That is not a client ID. It has 32 characters, 0 to 9 and a to f.")
            return
        }
        let parameters = NWParameters.tcp
        parameters.requiredLocalEndpoint = .hostPort(host: .ipv4(.loopback), port: NWEndpoint.Port(rawValue: Self.callbackPort)!)
        guard let listener = try? NWListener(using: parameters) else { return fail() }
        self.listener = listener
        state = .waiting
        listener.stateUpdateHandler = { [weak self, weak listener] change in
            MainActor.assumeIsolated {
                guard let self, let listener, self.listener === listener else { return }
                switch change {
                case .ready: self.ready(client: client, port: listener.port)
                case .waiting, .failed: self.fail()
                default: break
                }
            }
        }
        listener.newConnectionHandler = { [weak self] connection in
            MainActor.assumeIsolated { self?.accept(connection) }
        }
        listener.start(queue: .main)
        timer = Task { [weak self] in
            try? await Task.sleep(for: Self.patience)
            guard !Task.isCancelled else { return }
            self?.fail("Spotify did not answer in 5 minutes. Try again.")
        }
    }

    func cancel() {
        stopListening()
        exchange?.cancel(); exchange = nil
        attempt = nil
        state = .idle
    }

    private func stopListening() {
        timer?.cancel(); timer = nil
        listener?.cancel(); listener = nil
    }

    private func fail(_ message: String = "The Spotify sign-in did not work. Try again.") {
        cancel()
        state = .failed(message)
    }

    private func ready(client: String, port: NWEndpoint.Port?) {
        guard port?.rawValue == Self.callbackPort,
              let attempt = try? SpotifySignIn(clientID: client, port: Self.callbackPort) else { return fail() }
        self.attempt = attempt
        openPage(attempt.page)
    }

    private func accept(_ connection: NWConnection) {
        connection.start(queue: .main)
        read(connection, Data())
        // A connection that says nothing must not stay.
        DispatchQueue.main.asyncAfter(deadline: .now() + 10) { connection.cancel() }
    }

    private func read(_ connection: NWConnection, _ before: Data) {
        connection.receive(minimumIncompleteLength: 1, maximumLength: 8192) { [weak self] data, _, done, error in
            MainActor.assumeIsolated {
                let all = before + (data ?? Data())
                if let end = all.range(of: Data("\r\n".utf8)) {
                    self?.answer(connection, String(decoding: all[..<end.lowerBound], as: UTF8.self))
                } else if done || error != nil || all.count > 8192 || self == nil {
                    connection.cancel()
                } else { self?.read(connection, all) }
            }
        }
    }

    private func answer(_ connection: NWConnection, _ line: String) {
        guard let attempt, let callback = attempt.callback(requestLine: line) else {
            return reply(connection, "404 Not Found", "Nothing here.")
        }
        // One answer for each attempt.
        self.attempt = nil
        stopListening()
        switch callback {
        case .declined:
            reply(connection, "200 OK", "Spotify was not connected. You can close this tab.")
            state = .failed("Spotify was not connected.")
        case .code(let code):
            reply(connection, "200 OK", "Go back to Softmax to finish. You can close this tab.")
            exchange = Task { [weak self, account] in
                do {
                    try await account.finish(attempt, code: code)
                    if !Task.isCancelled { self?.state = .idle }
                } catch { if !Task.isCancelled { self?.fail() } }
            }
        }
    }

    private func reply(_ connection: NWConnection, _ status: String, _ text: String) {
        let head = "HTTP/1.1 \(status)\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: \(text.utf8.count)\r\n"
            + "Cache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n"
        connection.send(content: Data((head + text).utf8), completion: .contentProcessed { _ in connection.cancel() })
    }
}

/// Settings, Plugins, Music: sign in to Spotify so that music can be found by name.
struct SpotifyAccountRow: View {
    @ObservedObject var account: SpotifyAccount
    @ObservedObject var flow: SpotifySignInFlow
    let registry: ControlRegistry
    let failure: (ControlRegistryFailure) -> Void
    @State private var signOutFailed = false
    // Native layout tests observe the rendered control, not SwiftUI's private
    // AppKit/AX representation. Unset in the app; does not affect layout.
    var signOutFrameChanged: ((CGRect) -> Void)? = nil

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            PluginRow(symbol: "music.note", title: "Spotify", summary: "Find music by name.", notes: notes) {
                if account.signedIn {
                    Button("Sign out") {
                        do { try account.signOut(); signOutFailed = false } catch { signOutFailed = true }
                    }
                    .localOnlySetting(id: Self.id + "sign-out", registry: registry, route: "plugins", label: "Sign out of Spotify", failure: failure)
                    .onGeometryChange(for: CGRect.self) { proxy in
                        proxy.frame(in: .global)
                    } action: { frame in
                        signOutFrameChanged?(frame)
                    }
                } else if flow.state == .waiting {
                    Button("Cancel") { flow.cancel() }
                        .localOnlySetting(id: Self.id + "cancel", registry: registry, route: "plugins", label: "Cancel the Spotify sign-in", failure: failure)
                } else if hasID {
                    Button("Connect Spotify") { flow.start() }
                        .localOnlySetting(id: Self.id + "sign-in", registry: registry, route: "plugins", label: "Connect Spotify", failure: failure)
                }
            }
            if !account.signedIn, flow.state != .waiting, hasID {
                Button("Change ID") { flow.cancel(); account.clientID = "" }
                    .localOnlySetting(id: Self.id + "change-id", registry: registry, route: "plugins", label: "Change the Spotify client ID", failure: failure)
                    .padding(.leading, 42)
            }
            if !account.signedIn, flow.state != .waiting, !hasID {
                // A form draws a plain field with no edge, so an empty one can't be seen.
                TextField("Client ID", text: $account.clientID, prompt: Text("Client ID")).labelsHidden()
                    .textFieldStyle(.roundedBorder)
                    .accessibilityLabel("Spotify client ID")
                    .localOnlySetting(id: Self.id + "client-id", registry: registry, route: "plugins", role: "text_field",
                        label: "Spotify client ID", failure: failure)
            }
        }
        .task { if !account.signedIn { await flow.lookForID() } }
    }

    /// Setup, progress and errors show in the row. What signing in gives is under Privacy and access.
    private var notes: [PluginNote] {
        let text = Self.subtitle(signedIn: account.signedIn, flow: flow.state, signOutFailed: signOutFailed, clientID: account.clientID)
        if signOutFailed { return [PluginNote(text: text, isError: true)] }
        if account.signedIn { return [] }
        switch flow.state {
        case .waiting: return [PluginNote(text: text)]
        case .failed: return [PluginNote(text: text, isError: true)]
        case .idle: return hasID ? [] : [PluginNote(text: text, isError: !account.clientID.isEmpty)]
        }
    }

    /// The ID is needed once. After that, connecting is one button.
    private var hasID: Bool { Self.isID(account.clientID) }
    private static func isID(_ text: String) -> Bool {
        SpotifySignIn.validClientID(text.trimmingCharacters(in: .whitespacesAndNewlines))
    }

    private static let id = "settings.plugins.music-control.spotify."
    static func subtitle(signedIn: Bool, flow: SpotifySignInFlow.State, signOutFailed: Bool, clientID: String) -> String {
        if signOutFailed { return "Signing out did not work. Try again." }
        if signedIn { return "Signed in. Softmax can find music by name and see your playlists." }
        switch flow {
        case .waiting: return "Finish signing in to Spotify in your browser."
        case .failed(let message): return message
        case .idle where isID(clientID): return "Lets you ask for a song, album, artist or playlist by name. Connect opens Spotify in your browser, where you approve it."
        case .idle where !clientID.isEmpty: return "That is not a client ID. It has 32 characters, 0 to 9 and a to f."
        case .idle: return "Lets you ask for a song, album, artist or playlist by name. Use the client ID of your app at developer.spotify.com, with the redirect URI http://127.0.0.1:43827/spotify/callback."
        }
    }
}
