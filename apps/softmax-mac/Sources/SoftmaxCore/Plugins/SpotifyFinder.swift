import Combine
import CryptoKit
import Foundation

public enum SpotifyKind: String, CaseIterable, Sendable { case track, album, artist, playlist }

/// The address of one thing in Spotify. Only this checked form reaches `MusicScript`.
public struct SpotifyAddress: Equatable, Sendable {
    public let text: String
    public init?(_ text: String, kind: SpotifyKind) {
        let id = text.split(separator: ":", omittingEmptySubsequences: false).last ?? ""
        guard text == "spotify:\(kind.rawValue):\(id)", id.utf8.count == 22,
              id.utf8.allSatisfy({ (48...57).contains($0) || (65...90).contains($0) || (97...122).contains($0) }) else { return nil }
        self.text = text
    }
}

public struct SpotifyItem: Equatable, Sendable {
    public let address: SpotifyAddress
    public let name: String
    /// Who made it, or whose playlist it is. Empty for an artist.
    public let by: String
}

public enum SpotifyFailure: Error, Equatable {
    /// Nobody has signed in here, or Spotify ended the sign-in.
    case signedOut
    /// Spotify refuses this account or app.
    case refused
    case unavailable
}

@MainActor public protocol SpotifyFinding: AnyObject {
    /// The best match, or nil when Spotify has none.
    func find(_ words: String, kind: SpotifyKind, within limit: Duration) async throws -> SpotifyItem?
}

/// Authorization Code with PKCE. The app has no secret, and the browser returns to a loopback port.
public struct SpotifySignIn: Sendable {
    public static let path = "/spotify/callback"
    /// Only what finding the person's own playlists needs. Playing goes through the Spotify app.
    static let scopes = "playlist-read-private playlist-read-collaborative"
    public let clientID: String
    public let redirect: String
    let verifier: String
    let state: String

    public init(clientID: String, port: UInt16) throws {
        self.clientID = clientID
        redirect = "http://127.0.0.1:\(port)\(Self.path)"
        verifier = Self.base64URL(try HubAccount.randomKey() + HubAccount.randomKey())
        state = Self.base64URL(try HubAccount.randomKey())
    }

    static func base64URL(_ data: Data) -> String {
        data.base64EncodedString().replacingOccurrences(of: "+", with: "-")
            .replacingOccurrences(of: "/", with: "_").replacingOccurrences(of: "=", with: "")
    }

    public static func validClientID(_ text: String) -> Bool {
        text.utf8.count == 32 && text.utf8.allSatisfy { (48...57).contains($0) || (97...102).contains($0) }
    }

    public var page: URL {
        SpotifyRequest.url("https://accounts.spotify.com/authorize", [
            ("client_id", clientID), ("response_type", "code"), ("redirect_uri", redirect), ("scope", Self.scopes),
            ("code_challenge_method", "S256"), ("state", state),
            ("code_challenge", Self.base64URL(Data(SHA256.hash(data: Data(verifier.utf8)))))
        ])
    }

    public enum Callback: Equatable, Sendable { case code(String), declined }

    /// Reads the browser's request line. nil means that it is not the answer to this sign-in.
    public func callback(requestLine: String) -> Callback? {
        let parts = requestLine.split(separator: " ")
        guard parts.count == 3, parts[0] == "GET", parts[1].hasPrefix("/"),
              let url = URLComponents(string: "http://127.0.0.1" + parts[1]), url.path == Self.path else { return nil }
        func value(_ name: String) -> String? { url.queryItems?.first { $0.name == name }?.value }
        guard value("state") == state else { return nil }
        if let code = value("code"), !code.isEmpty { return .code(code) }
        return value("error") == nil ? nil : .declined
    }
}

enum SpotifyRequest {
    static let token = URL(string: "https://accounts.spotify.com/api/token")!

    static func form(_ fields: [(String, String)]) -> String {
        let plain = CharacterSet(charactersIn: "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~")
        return fields.map { "\($0)=\($1.addingPercentEncoding(withAllowedCharacters: plain) ?? "")" }.joined(separator: "&")
    }

    static func url(_ base: String, _ query: [(String, String)]) -> URL { URL(string: base + "?" + form(query))! }
}

/// This Mac's sign-in to Spotify, and the lookups that use it. The refresh token stays in the
/// Keychain and goes only to accounts.spotify.com. The access token stays in memory.
@MainActor public final class SpotifyAccount: ObservableObject, SpotifyFinding {
    public typealias Send = @Sendable (URLRequest) async throws -> (Data, Int)

    @Published public private(set) var signedIn: Bool
    @Published public var clientID: String { didSet { defaults.set(clientID, forKey: Self.clientKey) } }

    private struct Saved: Codable { let client: String; let refresh: String }
    private struct Grant: Decodable { let access_token: String; let expires_in: Double?; let refresh_token: String? }
    private struct Access { let token: String; let until: Date }
    static let service = "com.softmax.mac.spotify"
    static let clientKey = "plugins.music-control.spotify.clientID"
    static let mostPlaylistPages = 4

    private let keychain: any HubKeychain
    private let defaults: UserDefaults
    private let send: Send
    private var access: Access?
    /// Changes with every sign-in and sign-out, so an older answer cannot bring back an ended one.
    private var generation = 0

    public init(keychain: any HubKeychain, defaults: UserDefaults = .standard, send: @escaping Send) {
        self.keychain = keychain; self.defaults = defaults; self.send = send
        clientID = defaults.string(forKey: Self.clientKey) ?? ""
        signedIn = (try? keychain.read(service: Self.service)) != nil
    }

    // MARK: signing in and out

    public func finish(_ signIn: SpotifySignIn, code: String) async throws {
        let started = generation
        let grant = try await self.grant([("grant_type", "authorization_code"), ("code", code), ("redirect_uri", signIn.redirect),
                                     ("client_id", signIn.clientID), ("code_verifier", signIn.verifier)], timeout: 20)
        try Task.checkCancellation()
        guard started == generation, let refresh = grant.refresh_token else { throw SpotifyFailure.unavailable }
        try save(Saved(client: signIn.clientID, refresh: refresh))
        generation += 1
        remember(grant)
        signedIn = true
    }

    public func signOut() throws {
        generation += 1
        access = nil
        try keychain.delete(service: Self.service)
        signedIn = false
    }

    private func save(_ saved: Saved) throws {
        let data = try JSONEncoder().encode(saved)
        try keychain.delete(service: Self.service)
        try keychain.add(data, service: Self.service, accessibility: .afterFirstUnlockThisDeviceOnly)
    }

    private func remember(_ grant: Grant) {
        access = Access(token: grant.access_token, until: Date(timeIntervalSinceNow: (grant.expires_in ?? 3600) - 60))
    }

    private func grant(_ fields: [(String, String)], timeout: TimeInterval) async throws -> Grant {
        var request = URLRequest(url: SpotifyRequest.token, timeoutInterval: timeout)
        request.httpMethod = "POST"
        request.setValue("application/x-www-form-urlencoded", forHTTPHeaderField: "Content-Type")
        request.httpBody = Data(SpotifyRequest.form(fields).utf8)
        let (data, status) = try await answer(request)
        if status == 200, let grant = try? JSONDecoder().decode(Grant.self, from: data) { return grant }
        let reason = (try? JSONSerialization.jsonObject(with: data) as? [String: Any])?["error"] as? String
        // Only this says that the sign-in itself is over. Anything else may pass.
        throw status == 400 && reason == "invalid_grant" ? SpotifyFailure.signedOut
            : (400...403).contains(status) ? .refused : .unavailable
    }

    private func answer(_ request: URLRequest) async throws -> (Data, Int) {
        do { return try await send(request) } catch { throw SpotifyFailure.unavailable }
    }

    private func token(until deadline: ContinuousClock.Instant) async throws -> String {
        if let access, access.until > Date() { return access.token }
        let data: Data?
        do { data = try keychain.read(service: Self.service) } catch { throw SpotifyFailure.unavailable }
        guard let data, let saved = try? JSONDecoder().decode(Saved.self, from: data) else {
            signedIn = false
            throw SpotifyFailure.signedOut
        }
        let started = generation
        do {
            let grant = try await self.grant([("grant_type", "refresh_token"), ("refresh_token", saved.refresh), ("client_id", saved.client)],
                                        timeout: try Self.left(deadline))
            guard started == generation else { throw SpotifyFailure.signedOut }
            remember(grant)
            // The old one stops working once Spotify sends a new one. If the Keychain refuses it,
            // this access token still works for its hour.
            if let refresh = grant.refresh_token, refresh != saved.refresh {
                try? save(Saved(client: saved.client, refresh: refresh))
            }
            signedIn = true
            return grant.access_token
        } catch SpotifyFailure.signedOut {
            if started == generation { try? signOut() }
            throw SpotifyFailure.signedOut
        } catch let failure as SpotifyFailure { throw failure }
        catch { throw SpotifyFailure.unavailable }
    }

    private static func left(_ deadline: ContinuousClock.Instant) throws -> TimeInterval {
        let left = ContinuousClock.now.duration(to: deadline)
        guard left > .zero else { throw SpotifyFailure.unavailable }
        return Double(left.components.seconds) + Double(left.components.attoseconds) / 1e18
    }

    // MARK: finding

    private struct Named: Decodable { let name: String?; let display_name: String? }
    private struct Found: Decodable { let uri: String; let name: String; let artists: [Named]?; let owner: Named? }
    /// Spotify leaves holes (null) in lists of playlists.
    private struct Page: Decodable { let items: [Found?]; let next: String? }

    private func get<Answer: Decodable>(_ type: Answer.Type, _ path: String, _ query: [(String, String)],
                                        until deadline: ContinuousClock.Instant) async throws -> Answer {
        for attempt in 0..<2 {
            let token = try await self.token(until: deadline)
            var request = URLRequest(url: SpotifyRequest.url("https://api.spotify.com/v1/" + path, query),
                                     timeoutInterval: try Self.left(deadline))
            request.setValue("Bearer " + token, forHTTPHeaderField: "Authorization")
            let (data, status) = try await answer(request)
            switch status {
            case 200:
                guard let value = try? JSONDecoder().decode(type, from: data) else { throw SpotifyFailure.unavailable }
                return value
            case 401 where attempt == 0: access = nil
            case 401, 403: throw SpotifyFailure.refused
            default: throw SpotifyFailure.unavailable
            }
        }
        throw SpotifyFailure.unavailable
    }

    private static func item(_ found: Found, _ kind: SpotifyKind) -> SpotifyItem? {
        guard let address = SpotifyAddress(found.uri, kind: kind) else { return nil }
        let by = found.artists?.compactMap(\.name).joined(separator: ", ") ?? found.owner?.display_name ?? ""
        return SpotifyItem(address: address, name: UntrustedText.line(found.name), by: UntrustedText.line(by))
    }

    public func find(_ words: String, kind: SpotifyKind, within limit: Duration) async throws -> SpotifyItem? {
        let deadline = ContinuousClock.now + limit
        // The person's own playlist comes before a stranger's with the same name.
        if kind == .playlist, let own = try await ownPlaylist(words, until: deadline) { return own }
        let results = try await get([String: Page].self, "search", [("q", words), ("type", kind.rawValue), ("limit", "5")], until: deadline)
        return results[kind.rawValue + "s"]?.items.lazy.compactMap { $0 }.compactMap { Self.item($0, kind) }.first
    }

    private func ownPlaylist(_ words: String, until deadline: ContinuousClock.Instant) async throws -> SpotifyItem? {
        let wanted = Self.plain(words)
        guard !wanted.isEmpty else { return nil }
        var partial: SpotifyItem?
        for page in 0..<Self.mostPlaylistPages {
            let answer: Page
            do { answer = try await get(Page.self, "me/playlists", [("limit", "50"), ("offset", String(page * 50))], until: deadline) }
            catch SpotifyFailure.unavailable where partial != nil { return partial }
            for found in answer.items.compactMap({ $0 }) {
                guard let item = Self.item(found, .playlist) else { continue }
                let name = Self.plain(found.name)
                if name == wanted { return item }
                if partial == nil, Set(wanted).isSubset(of: name) { partial = item }
            }
            if answer.next == nil { break }
        }
        return partial
    }

    /// Lowercase words without accents, and without the ones people add when they ask.
    static func plain(_ text: String) -> [String] {
        text.folding(options: [.caseInsensitive, .diacriticInsensitive], locale: Locale(identifier: "en_US_POSIX"))
            .split { !$0.isLetter && !$0.isNumber }.map(String.init).filter { !["my", "the", "playlist"].contains($0) }
    }
}
