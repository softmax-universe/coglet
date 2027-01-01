import AppKit
import AuthenticationServices
import Combine
import CryptoKit
import Darwin
import Foundation
import SoftmaxCore

/// A short-lived credential for authenticating to Cogora (`https://cogora.nexus.softmax.com`).
enum CogoraCredential: Equatable, Sendable {
    case bearer(String)
    case cloudflared(String)

    var headerName: String {
        switch self {
        case .bearer: return "Authorization"
        case .cloudflared: return "cf-access-token"
        }
    }

    var socketHeaderName: String {
        switch self {
        case .bearer: return "authorization"
        case .cloudflared: return "cf-access-token"
        }
    }

    var headerValue: String {
        switch self {
        case .bearer(let token): return "Bearer " + token
        case .cloudflared(let token): return token
        }
    }

    var rawToken: String {
        switch self {
        case .bearer(let token), .cloudflared(let token): return token
        }
    }
}

/// Cloudflare Access Managed OAuth endpoints advertised by Cogora's discovery document.
struct SoftmaxOAuthEndpoints: Codable, Equatable, Sendable {
    let authorize: URL
    let token: URL
    let register: URL
    let revoke: URL?

    init?(_ data: Data) {
        guard let fields = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] else { return nil }
        func address(_ name: String) -> URL? {
            guard let url = (fields[name] as? String).flatMap(URL.init(string:)),
                  url.scheme == "https",
                  let host = url.host,
                  host == SoftmaxSignInSession.host || host.hasSuffix(".cloudflareaccess.com") else { return nil }
            return url
        }
        guard let authorize = address("authorization_endpoint"),
              let token = address("token_endpoint"),
              let register = address("registration_endpoint") else { return nil }
        self.authorize = authorize
        self.token = token
        self.register = register
        self.revoke = address("revocation_endpoint")
    }
}

/// Persisted OAuth refresh grant stored in Keychain (or debug store in DEBUG builds).
struct SoftmaxOAuthGrant: Codable, Equatable, Sendable {
    let client: String
    let endpoints: SoftmaxOAuthEndpoints
    var refresh: String
    var owner: String?
}

enum SoftmaxSignInFailure: LocalizedError, Equatable, Sendable {
    case signedOut, closed, notOffered, notSaved, notSignedIn, unreachable

    var errorDescription: String? {
        switch self {
        case .signedOut: return "Your Softmax sign-in has ended."
        case .closed: return "Sign-in was cancelled."
        case .notOffered: return "Softmax sign-in is not available right now."
        case .notSaved: return "Could not save your Softmax sign-in."
        case .notSignedIn: return "Softmax could not complete sign-in."
        case .unreachable: return "Could not reach Softmax."
        }
    }
}

#if DEBUG
/// Development-only file-backed `HubKeychain` so unsigned DEBUG builds can persist OAuth grants
/// without requiring a Data Protection Keychain provisioning profile.
@MainActor
final class DevelopmentCogoraKeychain: HubKeychain {
    private let directory: URL
    private let fileName: String

    init(directory: URL = DevelopmentHubStore.defaultDirectory, fileName: String = "cogora-grant.json") {
        self.directory = directory
        self.fileName = fileName
    }

    private func directoryFD() throws -> Int32 {
        if mkdir(directory.path, 0o700) != 0 && errno != EEXIST { throw HubError.storage }
        let fd = open(directory.path, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)
        guard fd >= 0 else { throw HubError.storage }
        var info = stat()
        guard fstat(fd, &info) == 0, info.st_uid == getuid(),
              info.st_mode & 0o777 == 0o700 else { close(fd); throw HubError.storage }
        return fd
    }

    func read(service: String) throws -> Data? {
        let dir = try directoryFD(); defer { close(dir) }
        let fd = openat(dir, fileName, O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC)
        if fd < 0 && errno == ENOENT { return nil }
        guard fd >= 0 else { throw HubError.storage }
        defer { close(fd) }
        var info = stat()
        guard fstat(fd, &info) == 0, info.st_uid == getuid(),
              info.st_mode & S_IFMT == S_IFREG, info.st_mode & 0o777 == 0o600 else { throw HubError.storage }
        var data = Data()
        var buffer = [UInt8](repeating: 0, count: 4096)
        while true {
            let count = Darwin.read(fd, &buffer, buffer.count)
            guard count >= 0 else { throw HubError.storage }
            if count == 0 { return data }
            data.append(contentsOf: buffer.prefix(count))
            guard data.count <= 65_536 else { throw HubError.storage }
        }
    }

    func add(_ data: Data, service: String, accessibility: HubKeyAccessibility) throws {
        let dir = try directoryFD(); defer { close(dir) }
        let staging = ".cogora-grant-" + UUID().uuidString
        let fd = openat(dir, staging, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, 0o600)
        guard fd >= 0 else { throw HubError.storage }
        defer { close(fd); _ = unlinkat(dir, staging, 0) }
        try data.withUnsafeBytes { bytes in
            var offset = 0
            while offset < bytes.count {
                let count = Darwin.write(fd, bytes.baseAddress!.advanced(by: offset), bytes.count - offset)
                guard count > 0 else { throw HubError.storage }
                offset += count
            }
        }
        guard fsync(fd) == 0, renameat(dir, staging, dir, fileName) == 0, fsync(dir) == 0 else {
            throw HubError.storage
        }
    }

    func delete(service: String) throws {
        let dir = try directoryFD(); defer { close(dir) }
        if unlinkat(dir, fileName, 0) != 0 && errno != ENOENT { throw HubError.storage }
    }
}
#endif

/// Presents Cloudflare Access Managed OAuth in the system browser sheet where Safari sign-ins and passkeys work.
@MainActor
final class SoftmaxSignInBrowser: NSObject, ASWebAuthenticationPresentationContextProviding {
    private var session: ASWebAuthenticationSession?
    private var waiting: CheckedContinuation<URL, Error>?

    func browse(_ page: URL) async throws -> URL {
        defer { session = nil }
        NSApp.activate(ignoringOtherApps: true)
        return try await withCheckedThrowingContinuation { continuation in
            waiting = continuation
            let auth = ASWebAuthenticationSession(url: page, callbackURLScheme: SoftmaxSignInSession.scheme) { [weak self] url, error in
                Task { @MainActor in
                    if let url { self?.finish(.success(url)) }
                    else { self?.finish(.failure(Self.failure(error))) }
                }
            }
            auth.presentationContextProvider = self
            self.session = auth
            if !auth.start() { finish(.failure(SoftmaxSignInFailure.notSignedIn)) }
        }
    }

    private func finish(_ result: Result<URL, Error>) {
        waiting?.resume(with: result)
        waiting = nil
    }

    static func failure(_ error: Error?) -> SoftmaxSignInFailure {
        (error as? ASWebAuthenticationSessionError)?.code == .canceledLogin ? .closed : .notSignedIn
    }

    func presentationAnchor(for session: ASWebAuthenticationSession) -> ASPresentationAnchor {
        NSApplication.shared.keyWindow
            ?? NSApplication.shared.windows.first(where: \.isVisible)
            ?? NSApplication.shared.windows.first
            ?? ASPresentationAnchor()
    }
}

/// Native OAuth 2.0 + PKCE + Dynamic Client Registration session for Softmax / Cogora.
@MainActor
final class SoftmaxSignInSession: ObservableObject {
    typealias Transport = @Sendable (URLRequest) async throws -> (Int, Data)

    nonisolated static let host = "cogora.nexus.softmax.com"
    nonisolated static let origin = "https://" + host
    nonisolated static let scheme = "softmax"
    nonisolated static let callbackURL = scheme + "://cogora/callback"
    nonisolated static let keychainService = "com.softmax.mac.cogora"
    private static let clientKey = "softmax.cogora.oauth.client"

    @Published private(set) var signedIn = false
    @Published private(set) var signingIn = false
    var onChange: (() -> Void)?

    private let keychain: any HubKeychain
    private let defaults: UserDefaults
    private let transport: Transport
    private let browse: @MainActor (URL) async throws -> URL
    private var browserHolder: SoftmaxSignInBrowser?

    private var grant: SoftmaxOAuthGrant? {
        didSet {
            let nowSignedIn = grant != nil
            if signedIn != nowSignedIn { signedIn = nowSignedIn }
        }
    }
    private var access: (token: String, until: Date)?
    private var renewing: Task<String, Error>?
    private var attemptID = UUID()

    init(
        keychain: any HubKeychain,
        defaults: UserDefaults = .standard,
        transport: @escaping Transport = SoftmaxSignInSession.defaultTransport,
        browse: (@MainActor (URL) async throws -> URL)? = nil
    ) {
        self.keychain = keychain
        self.defaults = defaults
        self.transport = transport
        if let browse {
            self.browse = browse
        } else {
            let browser = SoftmaxSignInBrowser()
            self.browserHolder = browser
            self.browse = { try await browser.browse($0) }
        }
        load()
    }

    static func makeProduction(testing: Bool) -> SoftmaxSignInSession {
        if testing {
            return SoftmaxSignInSession(keychain: EmptyKeychain())
        }
        #if DEBUG
        return SoftmaxSignInSession(keychain: DevelopmentCogoraKeychain())
        #else
        return SoftmaxSignInSession(keychain: SecurityHubKeychain())
        #endif
    }

    func load() {
        guard grant == nil else { return }
        guard let data = try? keychain.read(service: Self.keychainService),
              let loaded = try? JSONDecoder().decode(SoftmaxOAuthGrant.self, from: data) else { return }
        grant = loaded
    }

    private func save(_ value: SoftmaxOAuthGrant?) throws {
        try keychain.delete(service: Self.keychainService)
        if let value {
            let data = try JSONEncoder().encode(value)
            try keychain.add(data, service: Self.keychainService, accessibility: .afterFirstUnlockThisDeviceOnly)
        }
    }

    func discover() async throws -> SoftmaxOAuthEndpoints {
        let url = URL(string: Self.origin + "/.well-known/oauth-authorization-server")!
        let reply = try await send(URLRequest(url: url, timeoutInterval: 20))
        guard reply.0 < 500, reply.0 != 429 else { throw SoftmaxSignInFailure.unreachable }
        guard reply.0 == 200, let endpoints = SoftmaxOAuthEndpoints(reply.1) else {
            throw SoftmaxSignInFailure.notOffered
        }
        return endpoints
    }

    func signIn() async throws {
        guard !signingIn else { return }
        signingIn = true
        defer { signingIn = false }
        attemptID = UUID()
        let attempt = attemptID
        do {
            let endpoints = try await discover()
            guard attemptID == attempt else { throw SoftmaxSignInFailure.signedOut }
            let client = try await registered(endpoints, attempt: attempt)
            let state = Self.random()
            let verifier = Self.random()
            let callback = try await browse(Self.authorizeURL(endpoints, client: client, state: state, verifier: verifier))
            guard attemptID == attempt else { throw SoftmaxSignInFailure.signedOut }
            guard let code = Self.code(in: callback, state: state) else { throw SoftmaxSignInFailure.notSignedIn }
            let tokens = try await exchange(endpoints, [
                "grant_type": "authorization_code",
                "code": code,
                "redirect_uri": Self.callbackURL,
                "client_id": client,
                "code_verifier": verifier,
            ])
            guard let refresh = tokens.refresh else { throw SoftmaxSignInFailure.notSignedIn }
            let owner = tokens.idToken.flatMap(BearAppearanceSync.account(token:))
                ?? BearAppearanceSync.account(token: tokens.access)
            let newGrant = SoftmaxOAuthGrant(client: client, endpoints: endpoints, refresh: refresh, owner: owner)
            do {
                guard attemptID == attempt else { throw SoftmaxSignInFailure.signedOut }
                try save(newGrant)
                grant = newGrant
            } catch {
                revoke(endpoints, client: client, refresh)
                throw error is SoftmaxSignInFailure ? error : SoftmaxSignInFailure.notSaved
            }
            access = (tokens.access, tokens.until)
            onChange?()
        } catch {
            if attemptID == attempt, error as? SoftmaxSignInFailure == .signedOut {
                defaults.removeObject(forKey: Self.clientKey)
            }
            throw error
        }
    }

    func signOut() {
        attemptID = UUID()
        renewing?.cancel()
        renewing = nil
        if let current = grant {
            revoke(current.endpoints, client: current.client, current.refresh)
        }
        try? save(nil)
        grant = nil
        access = nil
        defaults.removeObject(forKey: Self.clientKey)
        onChange?()
    }

    /// Returns a valid OAuth access token, refreshing and coalescing concurrent callers when needed.
    func token(now: Date = Date()) async throws -> String {
        if let access, access.until.timeIntervalSince(now) > 30 { return access.token }
        if let renewing { return try await renewing.value }
        guard let current = grant else { throw SoftmaxSignInFailure.signedOut }
        let task = Task { try await self.renew(current) }
        renewing = task
        defer { renewing = nil }
        return try await task.value
    }

    /// Invalidates a cached access token that Cogora/Access refused (`401`/`3xx`).
    /// Accepts either a raw access token or an `"Authorization"` header value (`"Bearer <token>"`).
    func reject(_ headerOrToken: String) {
        let stripped = Self.stripBearerPrefix(headerOrToken)
        if access?.token == stripped { access = nil }
    }

    nonisolated static func stripBearerPrefix(_ value: String) -> String {
        let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.lowercased().hasPrefix("bearer ") {
            return String(trimmed.dropFirst(7)).trimmingCharacters(in: .whitespacesAndNewlines)
        }
        return trimmed
    }

    /// Stable owner key for `BearAppearanceReader`, handling opaque OAuth access tokens.
    func ownerKey() async -> String? {
        if let cached = grant?.owner, !cached.isEmpty { return cached }
        let attempt = attemptID
        guard let currentToken = try? await token() else { return nil }
        guard attemptID == attempt else { return nil }
        if let fromToken = BearAppearanceSync.account(token: currentToken) {
            cacheOwner(fromToken, attempt: attempt)
            return fromToken
        }
        guard let url = URL(string: Self.origin + "/v1/connect/cogent") else { return nil }
        var request = URLRequest(url: url, timeoutInterval: 10)
        request.setValue("Bearer " + currentToken, forHTTPHeaderField: "Authorization")
        guard let reply = try? await send(request) else { return nil }
        guard attemptID == attempt else { return nil }
        if reply.0 == 401 || (300..<400).contains(reply.0) {
            reject(currentToken)
            return nil
        }
        guard reply.0 == 200,
              let json = (try? JSONSerialization.jsonObject(with: reply.1)) as? [String: Any] else {
            // 404 (no_cogent) or transient error: skip appearance sync until a cogent exists.
            return nil
        }
        let path = (json["real_path"] as? String).flatMap { $0.isEmpty ? nil : $0 }
            ?? (json["path"] as? String).flatMap { $0.isEmpty ? nil : $0 }
        guard let path else { return nil }
        let key = "cogora|\(path)"
        cacheOwner(key, attempt: attempt)
        return key
    }

    private func cacheOwner(_ owner: String, attempt: UUID) {
        guard attemptID == attempt, var current = grant, current.owner != owner else { return }
        current.owner = owner
        grant = current
        try? save(current)
    }

    private func renew(_ old: SoftmaxOAuthGrant) async throws -> String {
        do {
            let tokens = try await exchange(old.endpoints, [
                "grant_type": "refresh_token",
                "refresh_token": old.refresh,
                "client_id": old.client,
            ])
            guard grant == old else {
                if let refresh = tokens.refresh { revoke(old.endpoints, client: old.client, refresh) }
                throw SoftmaxSignInFailure.signedOut
            }
            if let refresh = tokens.refresh, refresh != old.refresh {
                var updated = old
                updated.refresh = refresh
                if updated.owner == nil {
                    updated.owner = tokens.idToken.flatMap(BearAppearanceSync.account(token:))
                }
                grant = updated
                try? save(updated)
            }
            access = (tokens.access, tokens.until)
            return tokens.access
        } catch SoftmaxSignInFailure.signedOut {
            if grant == old {
                try? save(nil)
                grant = nil
                access = nil
                defaults.removeObject(forKey: Self.clientKey)
                onChange?()
            }
            throw SoftmaxSignInFailure.signedOut
        }
    }

    private func registered(_ endpoints: SoftmaxOAuthEndpoints, attempt: UUID) async throws -> String {
        if let known = defaults.string(forKey: Self.clientKey), !known.isEmpty { return known }
        var request = URLRequest(url: endpoints.register, timeoutInterval: 20)
        request.httpMethod = "POST"
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.httpBody = try JSONSerialization.data(withJSONObject: [
            "client_name": "Softmax for Mac",
            "redirect_uris": [Self.callbackURL],
            "token_endpoint_auth_method": "none",
            "grant_types": ["authorization_code", "refresh_token"],
            "response_types": ["code"],
        ] as [String: Any])
        let reply = try await send(request)
        guard (200..<300).contains(reply.0),
              let id = Self.object(reply.1)["client_id"] as? String, !id.isEmpty else {
            throw SoftmaxSignInFailure.notOffered
        }
        guard attemptID == attempt else { throw SoftmaxSignInFailure.signedOut }
        defaults.set(id, forKey: Self.clientKey)
        return id
    }

    private func exchange(
        _ endpoints: SoftmaxOAuthEndpoints,
        _ fields: [String: String]
    ) async throws -> (access: String, refresh: String?, idToken: String?, until: Date) {
        let now = Date()
        let request = Self.form(endpoints.token, fields.merging(["resource": Self.origin]) { current, _ in current })
        let reply = try await send(request)
        if reply.0 == 400 || reply.0 == 401 { throw SoftmaxSignInFailure.signedOut }
        guard reply.0 < 500, reply.0 != 429 else { throw SoftmaxSignInFailure.unreachable }
        let body = Self.object(reply.1)
        guard reply.0 == 200, let access = body["access_token"] as? String, !access.isEmpty else {
            throw SoftmaxSignInFailure.notSignedIn
        }
        let seconds = (body["expires_in"] as? NSNumber)?.doubleValue ?? 300
        let refresh = (body["refresh_token"] as? String).flatMap { $0.isEmpty ? nil : $0 }
        let idToken = (body["id_token"] as? String).flatMap { $0.isEmpty ? nil : $0 }
        return (access, refresh, idToken, now.addingTimeInterval(max(seconds, 60)))
    }

    private func revoke(_ endpoints: SoftmaxOAuthEndpoints, client: String, _ refresh: String) {
        guard let address = endpoints.revoke else { return }
        let request = Self.form(address, ["token": refresh, "client_id": client])
        let send = self.transport
        Task.detached { _ = try? await send(request) }
    }

    private func send(_ request: URLRequest) async throws -> (Int, Data) {
        do { return try await transport(request) }
        catch { throw SoftmaxSignInFailure.unreachable }
    }

    static func authorizeURL(_ endpoints: SoftmaxOAuthEndpoints, client: String, state: String, verifier: String) -> URL {
        let challenge = base64url(Data(SHA256.hash(data: Data(verifier.utf8))))
        var page = URLComponents(url: endpoints.authorize, resolvingAgainstBaseURL: false)!
        page.percentEncodedQuery = query([
            "response_type": "code",
            "client_id": client,
            "redirect_uri": callbackURL,
            "state": state,
            "code_challenge": challenge,
            "code_challenge_method": "S256",
            "resource": origin,
        ])
        return page.url!
    }

    static func code(in callback: URL, state: String) -> String? {
        guard callback.scheme?.lowercased() == scheme,
              let items = URLComponents(url: callback, resolvingAgainstBaseURL: false)?.queryItems,
              items.first(where: { $0.name == "state" })?.value == state,
              let code = items.first(where: { $0.name == "code" })?.value,
              !code.isEmpty else { return nil }
        return code
    }

    private static func form(_ url: URL, _ fields: [String: String]) -> URLRequest {
        var request = URLRequest(url: url, timeoutInterval: 20)
        request.httpMethod = "POST"
        request.setValue("application/x-www-form-urlencoded", forHTTPHeaderField: "Content-Type")
        request.httpBody = Data(query(fields).utf8)
        return request
    }

    private static func query(_ fields: [String: String]) -> String {
        let allowed = CharacterSet.alphanumerics.union(CharacterSet(charactersIn: "-._~"))
        return fields.sorted { $0.key < $1.key }.map { key, value in
            let k = key.addingPercentEncoding(withAllowedCharacters: allowed) ?? key
            let v = value.addingPercentEncoding(withAllowedCharacters: allowed) ?? value
            return "\(k)=\(v)"
        }.joined(separator: "&")
    }

    private static func object(_ data: Data) -> [String: Any] {
        (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] ?? [:]
    }

    private static func random() -> String {
        var bytes = [UInt8](repeating: 0, count: 32)
        _ = SecRandomCopyBytes(kSecRandomDefault, bytes.count, &bytes)
        return base64url(Data(bytes))
    }

    private static func base64url(_ data: Data) -> String {
        data.base64EncodedString()
            .replacingOccurrences(of: "+", with: "-")
            .replacingOccurrences(of: "/", with: "_")
            .replacingOccurrences(of: "=", with: "")
    }

    private final class NoRedirects: NSObject, URLSessionTaskDelegate, Sendable {
        func urlSession(
            _ session: URLSession,
            task: URLSessionTask,
            willPerformHTTPRedirection response: HTTPURLResponse,
            newRequest request: URLRequest,
            completionHandler: @escaping (URLRequest?) -> Void
        ) {
            completionHandler(nil)
        }
    }

    nonisolated static func defaultTransport(_ request: URLRequest) async throws -> (Int, Data) {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.httpCookieStorage = nil
        configuration.httpShouldSetCookies = false
        configuration.urlCache = nil
        configuration.timeoutIntervalForRequest = 20
        configuration.timeoutIntervalForResource = 30
        let session = URLSession(configuration: configuration, delegate: NoRedirects(), delegateQueue: nil)
        defer { session.finishTasksAndInvalidate() }
        let (data, response) = try await session.data(for: request)
        return ((response as? HTTPURLResponse)?.statusCode ?? 0, data)
    }
}
