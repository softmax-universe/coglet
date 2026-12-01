#if DEBUG
import Foundation
import SoftmaxCore

/// No identity bytes, enrollment, persistence or deletion. Even an accidental
/// confirmation cannot mutate storage; all mutation entry points fail closed.
@MainActor
private final class CatalogSignOutErrorStore: HubStore {
    private(set) var identityLoads = 0
    private(set) var mutations = 0
    func loadKey() throws -> Data? { identityLoads += 1; throw HubError.storage }
    func loadHub() throws -> HubPairing? { nil }
    func saveKey(_ value: Data) throws { mutations += 1; throw HubError.storage }
    func deleteKey() throws { mutations += 1; throw HubError.storage }
    func saveHub(_ value: HubPairing?) throws { mutations += 1; throw HubError.storage }
}

/// Inert transport boundary: never launches a helper, opens a socket, retains
/// an event callback or emits a device identity. start/connect are forbidden.
@MainActor
private final class CatalogSignOutInertLink: HubLink {
    private(set) var starts = 0, connects = 0, stops = 0
    func start(key: Data, event: @escaping (HubLinkEvent) -> Void) throws {
        starts += 1; throw HubError.unavailable
    }
    func connect(_ pairing: HubPairing) throws { connects += 1; throw HubError.unavailable }
    func stop() { stops += 1 }
}

/// Safe catalog checkpoint prerequisite, not a synthetic sheet or authority.
/// The sole caller runs after the existing private catalog-directory validation.
/// BOTH DEBUG and isolated --ui-testing plus this closed selector are required.
@MainActor
final class CatalogSignOutFixture {
    static let flag = "--catalog-sign-out-startup-error"
    struct Witness: Encodable {
        let identityLoads: Int
        let storageMutations: Int
        let linkStarts: Int
        let linkConnects: Int
        let linkStops: Int
        let startupError: Bool
        let canSignOut: Bool
        let identityAbsent: Bool
        let pairingAbsent: Bool
        let offline: Bool
    }
    private let store: CatalogSignOutErrorStore
    private let link: CatalogSignOutInertLink
    private let connection: HubConnection

    private init(store: CatalogSignOutErrorStore, link: CatalogSignOutInertLink, connection: HubConnection) {
        self.store = store; self.link = link; self.connection = connection
    }

    static func install(into model: ShellModel) throws -> CatalogSignOutFixture {
        let arguments = ProcessInfo.processInfo.arguments
        guard model.testing, arguments.contains(flag),
              arguments.contains("--catalog-probe-directory"),
              !arguments.contains("--sdk-wire-proof-directory"),
              model.runtime.state == .stopped, model.hubConnection == nil else { throw HubError.unavailable }
        let store = CatalogSignOutErrorStore(), link = CatalogSignOutInertLink()
        let account = HubAccount(store: store, generate: { throw HubError.identity })
        let connection = HubConnection(account: account, link: link)
        // Exercise the real public startup failure. stop() synchronously cancels
        // its retry before the MainActor can yield; it preserves errorMessage.
        connection.start()
        connection.stop()
        guard store.identityLoads == 1, store.mutations == 0,
              link.starts == 0, link.connects == 0, link.stops == 2,
              connection.errorMessage != nil, connection.canSignOut,
              connection.deviceID == nil, connection.pairing == nil,
              connection.state == .offline else { throw HubError.unavailable }
        // Reuse the sole existing guarded non-production connection writer.
        // Never replace an existing connection, fabricate canSignOut or enroll.
        try model.installWireProofHubFixture(connection)
        return CatalogSignOutFixture(store: store, link: link, connection: connection)
    }

    /// Closed counters/Booleans only, through the existing nonce-bound probe.
    var witness: Witness {
        Witness(identityLoads: store.identityLoads, storageMutations: store.mutations,
            linkStarts: link.starts, linkConnects: link.connects, linkStops: link.stops,
            startupError: connection.errorMessage != nil, canSignOut: connection.canSignOut,
            identityAbsent: connection.deviceID == nil, pairingAbsent: connection.pairing == nil,
            offline: connection.state == .offline)
    }
}
/// Native status regression fixture. Selected only inside the validated DEBUG
/// catalog probe. No Keychain, process, socket, invitation or persistent writes.
@MainActor
final class CatalogHubStatusFixture {
    static let flag = "--catalog-hub-status-fixture"
    private final class Store: HubStore {
        // Start unenrolled: RC7 acceptance used enrollOnce, not saved-pairing startup.
        var pairing: HubPairing?
        func loadKey() throws -> Data? { Data(repeating: 8, count: 32) }
        func loadHub() throws -> HubPairing? { pairing }
        func saveKey(_ value: Data) throws { throw HubError.storage }
        func deleteKey() throws { throw HubError.storage }
        func saveHub(_ value: HubPairing?) throws { pairing = value }
    }
    private final class Link: HubLink {
        var event: ((HubLinkEvent) -> Void)?
        var online = true
        func start(key: Data, event: @escaping (HubLinkEvent) -> Void) throws {
            self.event = event
            event(.ready(device: String(repeating: "a", count: 64)))
        }
        func connect(_ pairing: HubPairing) throws { event?(online ? .connected : .offline) }
        func stop() { event = nil }
    }
    private let link: Link
    private let connection: HubConnection
    private init(link: Link, connection: HubConnection) {
        self.link = link; self.connection = connection
    }
    static func install(into model: ShellModel) throws -> CatalogHubStatusFixture {
        let arguments = ProcessInfo.processInfo.arguments
        guard model.testing, arguments.contains(flag),
              arguments.contains("--catalog-probe-directory"),
              !arguments.contains("--sdk-wire-proof-directory"),
              model.runtime.state == .stopped, model.hubConnection == nil else { throw HubError.unavailable }
        let link = Link()
        let connection = HubConnection(account: HubAccount(store: Store()), link: link)
        let target = try HubPairing.parse(#"{"name":"Status regression router","hub":"\#(String(repeating: "b", count: 64))","addresses":["127.0.0.1:1"]}"#)
        try model.installWireProofHubFixture(connection)
        connection.start()
        Task { @MainActor [weak model] in
            do { try await connection.enrollOnce(target) }
            catch { model?.appControlFailure(.unavailable) }
        }
        return CatalogHubStatusFixture(link: link, connection: connection)
    }
    func apply(_ command: String) throws {
        let event: HubLinkEvent
        switch command {
        case "connected": event = .connected
        case "offline": event = .offline
        case "failed": event = .failed
        default: throw HubError.unavailable
        }
        // Acknowledge the probe BEFORE delivering the link event. The old fixture
        // mutated the connection inside the catalog snapshot/synchronization pass,
        // which could refresh unrelated UI and hide the stale-binding regression.
        // No app-surface synchronization or snapshot runs in this task.
        Task { @MainActor [weak self] in
            try? await Task.sleep(for: .seconds(1))
            guard let self else { return }
            self.link.online = command == "connected"
            self.link.event?(event)
        }
    }
}
#endif
