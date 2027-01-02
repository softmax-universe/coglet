import AppKit
import Combine
import SoftmaxCore

/// Optional authenticated appearance sync; reads before conditional partial saves.
/// Never logs in, follows a redirect, keeps a token on disk, or tries a browser route.
@MainActor final class BearAppearanceReader {
    private var task: Task<Void, Never>?
    private let tokenConfiguration: BearAppearanceTokenCommand.Configuration
    private let signInSession: SoftmaxSignInSession?
    private let cache: BearAppearanceCache
    private weak var looks: BearLooks?
    private var activation: AnyCancellable?
    private var debounce: Task<Void, Never>?
    private var nap: Task<Void, Never>?
    /// Set by a wake; a sync already running is followed by another one at once.
    private var woken = false
    /// Whether the hub reports appearance changes, so that a settled reader need not poll.
    var hubStreamConnected = false {
        // Connecting catches up on what was missed; disconnecting goes back to polling.
        didSet { if hubStreamConnected != oldValue { wake() } }
    }

    init(looks: BearLooks, cache: BearAppearanceCache = BearAppearanceCache(),
         signInSession: SoftmaxSignInSession? = nil,
         tokenConfiguration: BearAppearanceTokenCommand.Configuration = .init()) {
        self.tokenConfiguration = tokenConfiguration
        self.signInSession = signInSession
        self.looks = looks
        self.cache = cache
        looks.onLocalChoice = { [weak self] in self?.wakeSoon() }
        // Returning to the app picks up a look changed elsewhere.
        activation = NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)
            .sink { [weak self] _ in self?.wake() }
    }

    func wakeNow() { wake() }

    private func wakeSoon() {
        debounce?.cancel()
        debounce = Task { [weak self] in
            guard (try? await Task.sleep(for: .milliseconds(150))) != nil else { return }
            self?.wake()
        }
    }

    func appearanceChanged() { wake() }

    private func wake() {
        woken = true
        nap?.cancel()
    }

    /// Sleep that a wake or the loop's cancellation ends early; without a duration, only they do.
    private func pause(for duration: Duration?) async {
        guard !woken else { return }
        let nap = Task { _ = try? await Task.sleep(for: duration ?? .seconds(Int32.max)) }
        self.nap = nap
        await withTaskCancellationHandler { await nap.value } onCancel: { nap.cancel() }
    }

    /// A choice that did not reach the server is retried after 2, 4, 8, then every 15 seconds.
    /// Otherwise the next read is after 30 seconds, or, once a read succeeded and the hub
    /// reports changes, only after a wake (nil).
    nonisolated static func delay(pushable: Bool, failures: Int,
                                  synced: Bool = false, hubStreamConnected: Bool = false) -> Duration? {
        if pushable { return .seconds(min(2 << min(failures, 3), 15)) }
        return synced && hubStreamConnected ? nil : .seconds(30)
    }

    func configure(enabled: Bool) {
        // Retain the cancelled task until its native cleanup has finished. A new
        // generation joins it before spawning, even across rapid off/on toggles.
        if !enabled { task?.cancel(); return }
        guard task == nil || task!.isCancelled else { return }
        let previous = task
        task = Task { [weak self] in
            await previous?.value
            var failures = 0
            while !Task.isCancelled {
                guard let self else { return }
                if self.woken { failures = 0 }
                self.woken = false
                var delay = Self.delay(pushable: false, failures: 0)
                if let credential = await self.existingCredential(),
                   !Task.isCancelled {
                    let synced = await self.synchronize(credential: credential)
                    let pushable = BearAppearanceSync().hasPushableChoice
                    delay = Self.delay(pushable: pushable, failures: failures,
                                       synced: synced, hubStreamConnected: self.hubStreamConnected)
                    failures = pushable ? failures + 1 : 0
                }
                await self.pause(for: delay)
            }
        }
    }

    private func ownerKey(for credential: CogoraCredential) async -> String? {
        if let fromToken = BearAppearanceSync.account(token: credential.rawToken) { return fromToken }
        if case .bearer = credential { return await signInSession?.ownerKey() }
        return nil
    }

    /// True when the read, and the write it led to, reached the server.
    private func synchronize(credential: CogoraCredential) async -> Bool {
        guard let owner = await ownerKey(for: credential) else { return false }
        let sync = BearAppearanceSync()
        guard let looks else { return false }
        looks.bindAppearance(owner: owner)
        let generation = sync.generation
        guard let appearance = try? await Self.read(credential: credential), !Task.isCancelled else { return false }
        // Refresh credentials after the read. Never send a queued choice with a
        // newly selected account's token, nor apply a reply to a new local edit.
        guard let current = await existingCredential(),
              await ownerKey(for: current) == owner,
              !Task.isCancelled else { return false }
        if let change = sync.read(appearance, owner: owner, generation: generation) {
            guard let result = try? await Self.request(credential: current, change: change), !Task.isCancelled,
                  let latest = await existingCredential(),
                  await ownerKey(for: latest) == owner else { return false }
            sync.finish(result.0, conflict: result.1 == 409, owner: owner, generation: generation)
        }
        if sync.generation == generation, !sync.hasPendingChoice, cache.saved != nil {
            looks.showSaved()
        }
        return true
    }

    private final class NoRedirects: NSObject, URLSessionTaskDelegate {
        func urlSession(_ session: URLSession, task: URLSessionTask,
                        willPerformHTTPRedirection response: HTTPURLResponse,
                        newRequest request: URLRequest,
                        completionHandler: @escaping @Sendable (URLRequest?) -> Void) {
            completionHandler(nil)
        }
    }

    nonisolated static func read(token: String) async throws -> BearAppearance? {
        try await read(credential: .cloudflared(token))
    }

    nonisolated static func read(credential: CogoraCredential) async throws -> BearAppearance? {
        try await request(credential: credential, change: nil)?.0
    }

    nonisolated static func request(token: String, change: BearAppearanceSync.Change?) async throws -> (BearAppearance, Int)? {
        try await request(credential: .cloudflared(token), change: change)
    }

    nonisolated static func request(credential: CogoraCredential, change: BearAppearanceSync.Change?) async throws -> (BearAppearance, Int)? {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.httpShouldSetCookies = false
        configuration.timeoutIntervalForRequest = 10
        configuration.timeoutIntervalForResource = 15
        let session = URLSession(configuration: configuration, delegate: NoRedirects(), delegateQueue: nil)
        defer { session.finishTasksAndInvalidate() }
        var request = URLRequest(url: URL(string: "https://cogora.nexus.softmax.com/v1/connect/appearance")!)
        request.setValue(credential.headerValue, forHTTPHeaderField: credential.headerName)
        if let change {
            request.httpMethod = "PUT"
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
            request.httpBody = try JSONEncoder().encode(change)
        }
        // Stream with a bound: a failed/older server's HTML is not an appearance.
        let (bytes, response) = try await session.bytes(for: request)
        guard let status = (response as? HTTPURLResponse)?.statusCode,
              status == 200 || (change != nil && status == 409) else { return nil }
        var data = Data()
        for try await byte in bytes {
            guard data.count < 65_536 else { return nil }
            data.append(byte)
        }
        guard let appearance = try? JSONDecoder().decode(BearAppearance.self, from: data) else { return nil }
        return (appearance, status)
    }

    private func existingCredential() async -> CogoraCredential? {
        if let session = signInSession, session.signedIn,
           let token = try? await session.token(), !token.isEmpty {
            return .bearer(token)
        }
        if let token = await existingToken() {
            return .cloudflared(token)
        }
        return nil
    }

    private func existingToken() async -> String? {
        guard let data = await BearAppearanceTokenCommand.collect(tokenConfiguration),
              !Task.isCancelled else { return nil }
        return ConsoleCohortReader.token(printed: data)
    }

    deinit { task?.cancel() }
}
