import Foundation
import SwiftUI
#if canImport(SoftmaxBrowserKit)
import SoftmaxBrowserKit
#endif
#if canImport(SoftmaxScreen)
import SoftmaxScreen
#endif

/// Settings-backed policy. Default-deny: nothing is enabled and no origin is allowed until the
/// person opts in. Stored values are canonical http(s) origins only.
public final class BrowserPolicyStore: @unchecked Sendable {
    private let defaults: UserDefaults
    public init(defaults: UserDefaults = .standard) { self.defaults = defaults }

    private func list(_ key: String) -> [String] { (defaults.stringArray(forKey: key) ?? []).filter { BrowserOrigin.canonicalOrigin($0) == $0 } }

    public var enabledBrowsers: Set<BrowserKind> {
        get { Set((defaults.stringArray(forKey: "browser.enabled") ?? []).compactMap(BrowserKind.init(rawValue:))) }
        set { defaults.set(newValue.map(\.rawValue).sorted(), forKey: "browser.enabled") }
    }
    public var allowedOrigins: [String] { get { list("browser.allowed") } set { defaults.set(newValue, forKey: "browser.allowed") } }
    public var blockedOrigins: [String] { get { list("browser.blocked") } set { defaults.set(newValue, forKey: "browser.blocked") } }
    public var sensitiveOrigins: [String] { get { list("browser.sensitive") } set { defaults.set(newValue, forKey: "browser.sensitive") } }
    public var uploadRoots: [String] { get { defaults.stringArray(forKey: "browser.uploadRoots") ?? [] } set { defaults.set(newValue, forKey: "browser.uploadRoots") } }

    public func snapshot() -> BrowserPolicySnapshot {
        BrowserPolicySnapshot(allowedOrigins: allowedOrigins, blockedOrigins: blockedOrigins,
                              sensitiveOrigins: sensitiveOrigins, uploadRoots: uploadRoots)
    }

    @discardableResult
    public func addAllowedOrigin(_ text: String) -> Bool {
        guard let origin = BrowserOrigin.canonicalOrigin(text.trimmingCharacters(in: .whitespacesAndNewlines)) else { return false }
        if !allowedOrigins.contains(origin) { allowedOrigins.append(origin) }
        return true
    }
    public func removeAllowedOrigin(_ origin: String) { allowedOrigins.removeAll { $0 == origin } }
}

/// Writes/removes `com.softmax.browser.json` for ONE browser, only on explicit opt-in, listing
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

/// App-level owner of the socket server, adapter and Settings state. The private socket and
/// token exist only while at least one browser is enabled, and are removed on exit.
@MainActor
public final class BrowserBridgeService: ObservableObject {
    @Published public private(set) var enabled: Set<BrowserKind>
    @Published public private(set) var connectedBrowser: BrowserKind?
    @Published public private(set) var message: String?

    public let adapter: BrowserBridgeAdapter
    public let store: BrowserPolicyStore
    public let trust: BrowserTrust
    private let installer: BrowserManifestInstaller
    private let verifier: any CodeSigningVerifier
    private let runDirectory: BrowserRunDirectory
    private var server: BrowserSocketServer?
    private var current: BrowserBridgeConnection?

    public init(
        store: BrowserPolicyStore = BrowserPolicyStore(),
        trust: BrowserTrust = .release,
        verifier: any CodeSigningVerifier = SecurityCodeSigningVerifier(),
        runDirectory: BrowserRunDirectory = .defaultDirectory(),
        hostExecutable: URL = Bundle.main.bundleURL.appendingPathComponent("Contents/Helpers/SoftmaxBrowserHost"),
        consent: any BrowserConsentPresenting = NativeBrowserConsentPresenter(),
        eventHandler: BrowserEventHandler? = nil
    ) {
        self.store = store
        self.trust = trust
        self.verifier = verifier
        self.runDirectory = runDirectory
        self.installer = BrowserManifestInstaller(hostExecutable: hostExecutable)
        self.enabled = store.enabledBrowsers
        let policy = store
        self.adapter = BrowserBridgeAdapter(policy: { policy.snapshot() }, consent: consent, eventHandler: eventHandler)
    }

    public func unavailableReason(_ kind: BrowserKind) -> String? {
        trust.entry(for: kind)?.unavailableReason ?? (trust.entry(for: kind) == nil ? "Unsupported browser." : nil)
    }

    /// Explicit user opt-in from Settings.
    public func enable(_ kind: BrowserKind) {
        guard let entry = trust.entry(for: kind), entry.unavailableReason == nil else {
            message = unavailableReason(kind); return
        }
        do {
            try installer.install(entry)
            enabled.insert(kind); store.enabledBrowsers = enabled
            try startServerIfNeeded()
            message = "\(entry.displayName) enabled. Allow sites below before a coglet can use it."
        } catch {
            installer.remove(entry)
            enabled.remove(kind); store.enabledBrowsers = enabled
            stopServerIfIdle()
            message = "Could not enable \(entry.displayName): \((error as? BrowserBridgeError)?.message ?? "failed")"
        }
    }

    public func disable(_ kind: BrowserKind) {
        if let entry = trust.entry(for: kind) { installer.remove(entry) }
        enabled.remove(kind); store.enabledBrowsers = enabled
        if connectedBrowser == kind { current?.close() }
        stopServerIfIdle()
        message = nil
    }

    /// Settings "Stop browser control" and runtime Kill.
    public func kill(reason: String = "runtime_kill") {
        let adapter = self.adapter
        Task { await adapter.kill(reason: reason) }
    }

    public func shutdown() {
        let adapter = self.adapter
        Task { await adapter.shutdown() }
        server?.stop(); server = nil
        current?.close(); current = nil
    }

    /// Launch path: the token/socket exist only if the person already opted in.
    public func resumeIfEnabled() {
        guard !enabled.isEmpty else { return }
        do { try startServerIfNeeded() } catch { message = "Browser bridge is off: \((error as? BrowserBridgeError)?.message ?? "failed")" }
    }

    private func startServerIfNeeded() throws {
        guard server == nil else { return }
        let token = try BrowserRunDirectory.newToken()
        let store = self.store
        let adapter = self.adapter
        let server = BrowserSocketServer(
            configuration: BrowserServerConfiguration(
                runDirectory: runDirectory, token: token, trust: trust, verifier: verifier,
                enabledBrowsers: { store.enabledBrowsers }),
            onHost: { [weak self] host in
                let (stream, continuation) = AsyncStream<Data>.makeStream()
                let connection = host.connection
                Thread {
                    while let data = try? connection.receive(maxBytes: BrowserLimits.maxFromBrowserMessageBytes) {
                        continuation.yield(data)
                    }
                    continuation.finish()
                }.start()
                Task { @MainActor in
                    self?.current = connection
                    self?.connectedBrowser = host.browser
                }
                Task {
                    // Single ordered consumer: a screenshot frame must be processed before its result.
                    let generation = await adapter.attach(connection)
                    for await data in stream { await adapter.receive(data, generation: generation) }
                    await adapter.transportClosed(generation: generation)
                    await MainActor.run { [weak self] in
                        if self?.current === connection { self?.current = nil; self?.connectedBrowser = nil }
                    }
                }
            })
        try server.start()
        self.server = server
    }

    private func stopServerIfIdle() {
        guard enabled.isEmpty else { return }
        server?.stop(); server = nil
        current?.close(); current = nil
        connectedBrowser = nil
    }
}

/// Settings > Privacy → Connected apps. Opt-in per browser; honest when a browser cannot be enabled yet.
struct BrowserSettingsView: View {
    @ObservedObject var service: BrowserBridgeService
    @State private var origin = ""
    @State private var allowed: [String] = []

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Connected apps").fontWeight(.semibold)
            Text("Softmax can drive tabs in your signed-in Chromium browser through its extension. Native Messaging host manifests are installed only when you enable a browser here. Every submit, purchase, upload or similar action asks you first, every time.")
            ForEach(BrowserKind.allCases, id: \.self) { kind in
                let entry = service.trust.entry(for: kind)
                let reason = service.unavailableReason(kind)
                HStack {
                    Toggle(entry?.displayName ?? kind.rawValue, isOn: Binding(
                        get: { service.enabled.contains(kind) },
                        set: { $0 ? service.enable(kind) : service.disable(kind) }))
                        .disabled(reason != nil && !service.enabled.contains(kind))
                        .accessibilityIdentifier("settings.privacy.browser.\(kind.rawValue)")
                    if let reason, !service.enabled.contains(kind) { Text(reason).foregroundStyle(.secondary) }
                    if service.connectedBrowser == kind { Text("Connected").foregroundStyle(.secondary) }
                }
            }
            Text("Allowed sites (default: none)").fontWeight(.semibold)
            ForEach(allowed, id: \.self) { item in
                HStack { Text(item); Button("Remove") { service.store.removeAllowedOrigin(item); allowed = service.store.allowedOrigins } }
            }
            HStack {
                TextField("https://example.com", text: $origin).textFieldStyle(.roundedBorder)
                Button("Allow site") {
                    if service.store.addAllowedOrigin(origin) { origin = ""; allowed = service.store.allowedOrigins }
                }
            }
            Button("Stop browser control now") { service.kill(reason: "user_toolbar_stop") }
            if let message = service.message { Text(message).foregroundStyle(.secondary).textSelection(.enabled) }
        }
        .onAppear { allowed = service.store.allowedOrigins }
    }
}
