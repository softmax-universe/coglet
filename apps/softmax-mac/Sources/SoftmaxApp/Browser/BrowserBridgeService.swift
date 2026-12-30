import AppKit
import Combine
import Foundation
import SwiftUI
#if canImport(SoftmaxBrowserKit)
import SoftmaxBrowserKit
#endif
#if canImport(SoftmaxScreen)
import SoftmaxScreen
#endif

/// Settings-backed policy. Every site the person allowed in Chrome, except blocked ones, or
/// only the sites they chose here (ADR-0060). Chrome allows none until the person does. Stored values are canonical http(s) origins only.
public final class BrowserPolicyStore: BrowserPolicyAuthority, @unchecked Sendable {
    private let defaults: UserDefaults
    // Settings mutation, coherent snapshots, and the final nonce send share one lock.
    // Recursive only for the property's read/modify/write helpers below; no async work
    // or consent UI runs while holding it.
    private let lock = NSRecursiveLock()
    private var revision: UInt64 = 0
    public init(defaults: UserDefaults = .standard) { self.defaults = defaults }

    private func list(_ key: String) -> [String] {
        lock.withLock { (defaults.stringArray(forKey: key) ?? []).filter { BrowserOrigin.canonicalOrigin($0) == $0 } }
    }
    private func set(_ value: [String], forKey key: String) {
        lock.withLock {
            guard (defaults.stringArray(forKey: key) ?? []) != value else { return }
            revision &+= 1
            defaults.set(value, forKey: key)
        }
    }

    public var enabledBrowsers: Set<BrowserKind> {
        get { lock.withLock { Set((defaults.stringArray(forKey: "browser.enabled") ?? []).compactMap(BrowserKind.init(rawValue:))) } }
        set { set(newValue.map(\.rawValue).sorted(), forKey: "browser.enabled") }
    }
    /// False until a browser is paired or switched for the first time. Off is stored too, so
    /// automatic pairing never turns back on something the person turned off.
    public var hasBrowserChoice: Bool { lock.withLock { defaults.object(forKey: "browser.enabled") != nil } }
    /// Off by default: Softmax may use every site the person allowed in Chrome, except the
    /// blocked ones (ADR-0060). On, it may use only `allowedOrigins`.
    public var onlyChosenSites: Bool {
        get { lock.withLock { defaults.bool(forKey: "browser.onlyChosenSites") } }
        set {
            lock.withLock {
                guard onlyChosenSites != newValue else { return }
                revision &+= 1
                defaults.set(newValue, forKey: "browser.onlyChosenSites")
            }
        }
    }
    /// On by default: the router's coglets do whole tasks and may send, buy or delete after a
    /// card for each time (ADR-0069). Off, its planner uses Chrome and can't do that.
    public var wholeTasks: Bool {
        get { lock.withLock { defaults.object(forKey: "browser.wholeTasks") as? Bool ?? true } }
        set { lock.withLock { defaults.set(newValue, forKey: "browser.wholeTasks") } }
    }
    /// On by default: a request may say where the person is looking (ADR-0063).
    public var sharesAttention: Bool {
        get { lock.withLock { defaults.object(forKey: "context.enabled") as? Bool ?? true } }
        set { lock.withLock { defaults.set(newValue, forKey: "context.enabled") } }
    }
    public var allowedOrigins: [String] { get { list("browser.allowed") } set { set(newValue, forKey: "browser.allowed") } }
    public var blockedOrigins: [String] { get { list("browser.blocked") } set { set(newValue, forKey: "browser.blocked") } }
    public var sensitiveOrigins: [String] { get { list("browser.sensitive") } set { set(newValue, forKey: "browser.sensitive") } }
    public var uploadRoots: [String] { get { lock.withLock { defaults.stringArray(forKey: "browser.uploadRoots") ?? [] } } set { set(newValue, forKey: "browser.uploadRoots") } }

    public func snapshot() -> BrowserPolicySnapshot {
        lock.withLock {
            BrowserPolicySnapshot(allSites: !onlyChosenSites, allowedOrigins: allowedOrigins, blockedOrigins: blockedOrigins,
                                  sensitiveOrigins: sensitiveOrigins, uploadRoots: uploadRoots, revision: revision)
        }
    }

    public func dispatch(ifCurrent snapshot: BrowserPolicySnapshot, _ send: () throws -> Void) throws {
        try lock.withLock {
            guard self.snapshot() == snapshot else {
                throw BrowserBridgeError.permissionDenied("browser policy changed during confirmation")
            }
            // Linearization point: a Settings revocation either wins before this send,
            // or follows an already-dispatched effect (which cannot be rolled back).
            try send()
        }
    }

    @discardableResult
    public func addAllowedOrigin(_ text: String) -> Bool {
        guard let origin = BrowserOrigin.typed(text) else { return false }
        return add(origin, to: \.allowedOrigins)
    }
    /// Refuses a site past the wire limit, because the extension would never hear about it.
    private func add(_ origin: String, to list: ReferenceWritableKeyPath<BrowserPolicyStore, [String]>) -> Bool {
        lock.withLock {
            if self[keyPath: list].contains(origin) { return true }
            guard self[keyPath: list].count < BrowserLimits.maxOriginsPerList else { return false }
            self[keyPath: list].append(origin)
            return true
        }
    }
    public func removeAllowedOrigin(_ origin: String) { lock.withLock { allowedOrigins.removeAll { $0 == origin } } }

    @discardableResult
    public func addBlockedOrigin(_ text: String) -> Bool {
        guard let origin = BrowserOrigin.typed(text) else { return false }
        return add(origin, to: \.blockedOrigins)
    }
    public func removeBlockedOrigin(_ origin: String) { lock.withLock { blockedOrigins.removeAll { $0 == origin } } }
}

/// Writes/removes `com.softmax.browser.json` for ONE browser, while it is paired, listing
/// ONLY that browser's exact pinned extension origin. Refuses (fail closed) when the pin or
/// signing identity is not configured.
public struct BrowserManifestInstaller: Sendable {
    public let applicationSupport: URL
    public let hostExecutable: URL

    public init(applicationSupport: URL = FileManager.default.homeDirectoryForCurrentUser
                    .appendingPathComponent("Library/Application Support", isDirectory: true),
                hostExecutable: URL) {
        self.applicationSupport = applicationSupport
        self.hostExecutable = hostExecutable
    }

    public func manifestURL(for entry: BrowserTrustEntry) -> URL {
        applicationSupport.appendingPathComponent(entry.supportDirectory, isDirectory: true)
            .appendingPathComponent("NativeMessagingHosts", isDirectory: true)
            .appendingPathComponent("\(BrowserTrust.nativeHostName).json")
    }

    public func manifestJSON(for entry: BrowserTrustEntry) throws -> Data {
        if let reason = entry.unavailableReason { throw BrowserBridgeError.unavailable(reason) }
        guard let origin = entry.extensionOrigin, hostExecutable.path.hasPrefix("/") else {
            throw BrowserBridgeError.unavailable("manifest inputs invalid")
        }
        return try BrowserJSON.object([
            "name": .string(BrowserTrust.nativeHostName),
            "description": .string("Softmax browser bridge"),
            "path": .string(hostExecutable.path),
            "type": .string("stdio"),
            "allowed_origins": .array([.string(origin)])
        ]).serialized()
    }

    public func install(_ entry: BrowserTrustEntry) throws {
        let data = try manifestJSON(for: entry)
        let url = manifestURL(for: entry)
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try data.write(to: url, options: .atomic)
        try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: url.path)
    }

    public func remove(_ entry: BrowserTrustEntry) {
        try? FileManager.default.removeItem(at: manifestURL(for: entry))
    }
}

/// Where one browser is in the install-to-control flow. Display only, never authority.
public enum BrowserSetupState: Equatable, Sendable {
    case off, waitingForExtension, connected
}

/// `softmax://connect/<browser>` from the extension's setup page. Any page can open a
/// custom URL, so this may only reveal Settings. It must never turn a browser on.
public enum BrowserSetupLink {
    public static let scheme = "softmax"
    public static func kind(_ url: URL) -> BrowserKind? {
        guard url.scheme?.lowercased() == scheme, url.host?.lowercased() == "connect",
              url.user == nil, url.port == nil, url.query == nil, url.fragment == nil,
              url.pathComponents.count == 2 else { return nil }
        return BrowserKind(rawValue: url.pathComponents[1])
    }
}

/// App-level owner of the socket server, adapter and Settings state. The private socket and
/// token exist only while at least one browser is enabled, and are removed on exit.
@MainActor
public final class BrowserBridgeService: ObservableObject {
    @Published public private(set) var enabled: Set<BrowserKind>
    @Published public private(set) var connectedBrowser: BrowserKind? {
        didSet { monitorExtensionUsability() }
    }
    /// Display-only readiness. Never used to grant browser operations.
    @Published public private(set) var usableBundleID: String?
    private var usabilityMonitor: Task<Void, Never>?

    private func monitorExtensionUsability() {
        usabilityMonitor?.cancel()
        usableBundleID = nil
        guard let browser = connectedBrowser else { return }
        let bundleID = trust.entry(for: browser)?.bundleID
        usabilityMonitor = Task { @MainActor [weak self] in
            while !Task.isCancelled {
                guard let adapter = self?.adapter else { return }
                let on = (try? await adapter.extensionStatus()) == true
                guard !Task.isCancelled, let self, self.connectedBrowser == browser else { return }
                self.usableBundleID = on ? bundleID : nil
                // Status is a bounded read (500 ms), including with an old extension.
                // Poll even while off: its native port deliberately stays open.
                do { try await Task.sleep(for: .milliseconds(500)) } catch { return }
            }
        }
    }
    @Published public private(set) var message: String?
    /// The bridge server could not start or stopped listening, so no extension can connect. Cleared
    /// once it starts or the last browser is switched off. Why is in `message`, which the Console never shows.
    @Published public private(set) var serverFailed = false
    /// Bundle ID of each browser as its extension connects, nil as it disconnects.
    var connectedBundleIDChanges: AnyPublisher<String?, Never> {
        $connectedBrowser.dropFirst().map { [trust] in $0.flatMap { trust.entry(for: $0)?.bundleID } }.eraseToAnyPublisher()
    }

    /// The router learns of a changed `wholeTasks` only from a new catalog.
    var wholeTasksChanged: (() -> Void)?
    var wholeTasks: Bool {
        get { store.wholeTasks }
        set {
            guard newValue != store.wholeTasks else { return }
            objectWillChange.send()
            store.wholeTasks = newValue
            wholeTasksChanged?()
        }
    }

    public let adapter: BrowserBridgeAdapter
    public let store: BrowserPolicyStore
    public let trust: BrowserTrust
    private let installer: BrowserManifestInstaller
    private let verifier: any CodeSigningVerifier
    private let runDirectory: BrowserRunDirectory
    private var server: BrowserSocketServer?
    private let acceptClient: BrowserSocketServer.Accept
    private let restartDelay: Duration
    private var restart: Task<Void, Never>?
    private var current: BrowserBridgeConnection?
    private var runtimeLease: BrowserAuthenticatedRuntimeLease?
    private var pendingRuntimeLease: BrowserAuthenticatedRuntimeLease?
    // Retain candidates before adapter cleanup suspends; Stop must burn them too.
    func reserveRuntimeLease(_ lease: BrowserAuthenticatedRuntimeLease) {
        pendingRuntimeLease?.revoke(); pendingRuntimeLease = lease
        // The adapter fences the incumbent only if replacement is admitted.
        // Merely offering a candidate must not cancel its running task.
    }
    private func revokeRuntimeLeases() {
        runtimeLease?.revoke(); runtimeLease = nil
        pendingRuntimeLease?.revoke(); pendingRuntimeLease = nil
    }
    private let permitsConnections: Bool
    private let isInstalled: @MainActor (BrowserTrustEntry) -> Bool

    /// Available only after the actual authenticated connection has attached to
    /// the adapter. A captured lease never follows a replacement connection.
    public func authenticatedRuntimeLease() throws -> BrowserAuthenticatedRuntimeLease {
        guard permitsConnections, current != nil, let connectedBrowser,
              enabled.contains(connectedBrowser), let runtimeLease, runtimeLease.isCurrent else {
            throw BrowserBridgeError.unavailable("Authenticated browser unavailable")
        }
        return runtimeLease
    }

    public init(
        store: BrowserPolicyStore = BrowserPolicyStore(),
        trust: BrowserTrust = .release,
        verifier: any CodeSigningVerifier = SecurityCodeSigningVerifier(),
        runDirectory: BrowserRunDirectory = .defaultDirectory(),
        hostExecutable: URL = Bundle.main.bundleURL.appendingPathComponent("Contents/Helpers/SoftmaxBrowserHost"),
        consent: any BrowserConsentPresenting = NativeBrowserConsentPresenter(),
        eventHandler: BrowserEventHandler? = nil,
        toolbarHandler: (@Sendable (BrowserToolbarClick) -> Void)? = nil,
        permitsConnections: Bool = true,
        manifestInstaller: BrowserManifestInstaller? = nil,
        isInstalled: @escaping @MainActor (BrowserTrustEntry) -> Bool = {
            NSWorkspace.shared.urlForApplication(withBundleIdentifier: $0.bundleID) != nil
        },
        acceptClient: @escaping BrowserSocketServer.Accept = BrowserSocketServer.systemAccept,
        restartDelay: Duration = .seconds(1)
    ) {
        self.acceptClient = acceptClient
        self.restartDelay = restartDelay
        self.isInstalled = isInstalled
        self.store = store
        self.permitsConnections = permitsConnections
        self.trust = trust
        self.verifier = verifier
        self.runDirectory = runDirectory
        self.installer = manifestInstaller ?? BrowserManifestInstaller(hostExecutable: hostExecutable)
        self.enabled = store.enabledBrowsers
        let policy = store
        self.adapter = BrowserBridgeAdapter(policy: { policy.snapshot() }, consent: consent, eventHandler: eventHandler, policyAuthority: policy,
                                            toolbarHandler: toolbarHandler)
    }

    public func unavailableReason(_ kind: BrowserKind) -> String? {
        trust.entry(for: kind)?.unavailableReason ?? (trust.entry(for: kind) == nil ? "Unsupported browser." : nil)
    }

    public func setupState(_ kind: BrowserKind) -> BrowserSetupState {
        guard enabled.contains(kind) else { return .off }
        return connectedBrowser == kind ? .connected : .waitingForExtension
    }

    /// The browser to start when no extension is connected: switched on, configured and
    /// installed. None while a switched-on one is running, or while none could connect.
    public func launchCandidate(isRunning: (BrowserTrustEntry) -> Bool) -> BrowserTrustEntry? {
        guard permitsConnections, !serverFailed else { return nil }
        let switchedOn = trust.entries.filter { enabled.contains($0.kind) }
        guard !switchedOn.contains(where: isRunning) else { return nil }
        return switchedOn.first { $0.unavailableReason == nil && isInstalled($0) }
    }

    /// The switch in Settings. Pairing normally happens by itself in `pairOrResume()`.
    public func enable(_ kind: BrowserKind) {
        guard permitsConnections else { message = "Connections are disabled in this isolated preview."; return }
        guard let entry = trust.entry(for: kind), entry.unavailableReason == nil else {
            message = unavailableReason(kind); return
        }
        do {
            try startServerIfNeeded()
            try installer.install(entry)
            enabled.insert(kind); store.enabledBrowsers = enabled
            message = nil // the browser's own row says what is left to do
        } catch {
            installer.remove(entry)
            // Store nothing if it was not on: a failure must not read as the person's "off".
            if enabled.remove(kind) != nil { store.enabledBrowsers = enabled }
            stopServerIfIdle()
            message = "Could not enable \(entry.displayName): \((error as? BrowserBridgeError)?.message ?? "failed")"
        }
    }

    public func disable(_ kind: BrowserKind) {
        guard permitsConnections else { message = "Connections are disabled in this isolated preview."; return }
        if let entry = trust.entry(for: kind) { installer.remove(entry) }
        enabled.remove(kind); store.enabledBrowsers = enabled
        if connectedBrowser == kind { usabilityMonitor?.cancel(); usableBundleID = nil; revokeRuntimeLeases(); current?.close() }
        stopServerIfIdle()
        message = nil
    }

    /// The browser that is connected, as macOS names it.
    public var connectedBundleID: String? { connectedBrowser.flatMap { trust.entry(for: $0)?.bundleID } }

    /// What the person is looking at in the connected browser, or nothing (ADR-0063).
    public func attention() async -> [String: Any]? {
        guard store.sharesAttention, connectedBrowser != nil,
              let value = try? await adapter.attention(true), store.sharesAttention,
              let data = try? value.serialized() else { return nil }
        return try? JSONSerialization.jsonObject(with: data) as? [String: Any]
    }
    /// The switch in Settings. Off makes the extension forget and stop at once.
    public func setSharesAttention(_ on: Bool) {
        store.sharesAttention = on
        guard connectedBrowser != nil else { return }
        let adapter = self.adapter
        Task { _ = try? await adapter.attention(on) }
    }

    /// Settings "Stop browser control" and runtime Kill.
    public func kill(reason: String = "runtime_kill") {
        revokeRuntimeLeases()
        let adapter = self.adapter
        Task { await adapter.kill(reason: reason) }
    }

    public func shutdown() {
        revokeRuntimeLeases()
        let adapter = self.adapter
        Task { await adapter.shutdown() }
        restart?.cancel(); restart = nil
        server?.stop(); server = nil
        current?.close(); current = nil
    }

    /// Runs at launch and whenever the app becomes active, so installing the extension is all
    /// that is left to do (ADR-0056). Pairing lets the pinned extension connect. It allows no
    /// site and approves no sensitive step.
    public func pairOrResume() {
        guard permitsConnections else { return }
        guard enabled.isEmpty else {
            do { try startServerIfNeeded() } catch {
                message = "Browser bridge is off: \((error as? BrowserBridgeError)?.message ?? "failed")"
                return
            }
            message = nil
            // The app may have moved since the manifest was written.
            for entry in trust.entries where enabled.contains(entry.kind) {
                do { try installer.install(entry) } catch { message = "Could not update the \(entry.displayName) connection file." }
            }
            return
        }
        // An unsigned build can never authenticate a browser, so it must not touch its files.
        guard !store.hasBrowserChoice, verifier.selfTeamID() != nil else { return }
        let found = trust.entries.filter { $0.unavailableReason == nil && isInstalled($0) }
        guard !found.isEmpty else { return }
        do {
            try startServerIfNeeded()
            for entry in found { try installer.install(entry) }
            enabled = Set(found.map(\.kind)); store.enabledBrowsers = enabled
        } catch {
            // Nobody asked for this, so stay quiet and try again next time.
            for entry in found { installer.remove(entry) }
            stopServerIfIdle()
        }
    }

    private func startServerIfNeeded() throws {
        guard permitsConnections else { throw BrowserBridgeError.unavailable("Connections disabled in preview") }
        guard server == nil else { return }
        defer { setServerFailed(self.server == nil) }
        let token = try BrowserRunDirectory.newToken()
        let store = self.store
        let adapter = self.adapter
        let server = BrowserSocketServer(
            configuration: BrowserServerConfiguration(
                runDirectory: runDirectory, token: token, trust: trust, verifier: verifier,
                enabledBrowsers: { store.enabledBrowsers }),
            acceptClient: acceptClient,
            onFailure: { [weak self] ended in
                Task { @MainActor [weak self] in self?.serverEnded(ended) }
            },
            onHost: { [weak self] host in
                let (stream, continuation) = AsyncStream<Data>.makeStream()
                let connection = host.connection
                let lease = BrowserAuthenticatedRuntimeLease()
                Thread {
                    while let data = try? connection.receive(maxBytes: BrowserLimits.maxFromBrowserMessageBytes) {
                        continuation.yield(data)
                    }
                    // This is the actual EOF boundary, not a later main-actor
                    // notification. Fence before transportClosed native cleanup.
                    lease.revoke()
                    continuation.finish()
                }.start()
                Task { @MainActor [weak self] in
                    guard let self, self.enabled.contains(host.browser), lease.isCurrent else {
                        lease.revoke(); connection.close(); return
                    }
                    self.reserveRuntimeLease(lease)
                    // Single ordered consumer: a screenshot frame must be processed before its result.
                    let generation = await adapter.attach(connection, originalOwnerFence: { lease.revoke() })
                    guard generation != 0, self.pendingRuntimeLease === lease,
                          self.enabled.contains(host.browser), lease.isCurrent else {
                        lease.revoke(); connection.close()
                        await adapter.transportClosed(generation: generation)
                        if self.pendingRuntimeLease === lease { self.pendingRuntimeLease = nil }
                        return
                    }
                    self.current = connection; self.connectedBrowser = host.browser
                    self.pendingRuntimeLease = nil; self.runtimeLease = lease
                    // The extension cannot tell an open native port from a missing host
                    // until something arrives. This fixed read starts no task and lets its
                    // setup page show "Connected". The reply arrives in the loop below.
                    // It also tells the extension whether to note where the person is looking.
                    let attends = self.store.sharesAttention
                    Task { _ = try? await adapter.attention(attends) }
                    for await data in stream { await adapter.receive(data, generation: generation) }
                    lease.revoke()
                    await adapter.transportClosed(generation: generation)
                    if self.current === connection {
                        self.runtimeLease = nil; self.current = nil; self.connectedBrowser = nil
                    }
                }
            })
        try server.start()
        self.server = server
    }

    /// The server stopped listening by itself. A browser that is already connected keeps its
    /// connection; a new server takes over for the next one.
    private func serverEnded(_ ended: BrowserSocketServer) {
        guard server === ended else { return } // already stopped or replaced
        ended.stop(); server = nil
        message = "Browser bridge is off: it stopped accepting connections."
        setServerFailed(true)
        restart?.cancel()
        let firstDelay = restartDelay
        restart = Task { [weak self] in
            var delay = firstDelay
            while true {
                try? await Task.sleep(for: delay)
                guard !Task.isCancelled, let self, !self.enabled.isEmpty, self.server == nil else { return }
                self.pairOrResume()
                delay = min(delay * 2, .seconds(60))
            }
        }
    }

    private func setServerFailed(_ failed: Bool) {
        if serverFailed != failed { serverFailed = failed }
    }

    private func stopServerIfIdle() {
        guard enabled.isEmpty else { return }
        setServerFailed(false)
        revokeRuntimeLeases()
        restart?.cancel(); restart = nil
        server?.stop(); server = nil
        current?.close(); current = nil
        connectedBrowser = nil
    }
}
