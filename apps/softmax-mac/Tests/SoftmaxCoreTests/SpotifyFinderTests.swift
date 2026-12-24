import XCTest
@testable import SoftmaxCore

@MainActor private final class MemoryKeychain: HubKeychain {
    var items: [String: Data] = [:]
    func read(service: String) throws -> Data? { items[service] }
    func add(_ data: Data, service: String, accessibility: HubKeyAccessibility) throws {
        guard items[service] == nil else { throw HubError.storage }
        items[service] = data
    }
    func delete(service: String) throws { items[service] = nil }
}

/// Answers in order and keeps what was asked.
private actor FakeSpotifyWeb {
    private var answers: [(Int, String)]
    private(set) var requests: [URLRequest] = []
    init(_ answers: [(Int, String)]) { self.answers = answers }
    func answer(_ request: URLRequest) throws -> (Data, Int) {
        requests.append(request)
        guard !answers.isEmpty else { throw URLError(.timedOut) }
        let (status, body) = answers.removeFirst()
        return (Data(body.utf8), status)
    }
    var paths: [String] { requests.map { $0.url?.path ?? "" } }
}

@MainActor final class SpotifyFinderTests: XCTestCase {
    private static let client = String(repeating: "0a", count: 16)
    private static let id = "4aawyAB9vmqN3uQ7FjRGTy"
    private static let otherID = "5KqPklnt0motIzsG1mJkWc"

    private func make(_ answers: [(Int, String)], signedIn: Bool = true) throws -> (SpotifyAccount, FakeSpotifyWeb, MemoryKeychain) {
        let web = FakeSpotifyWeb(answers), keychain = MemoryKeychain()
        if signedIn { keychain.items[SpotifyAccount.service] = Data(#"{"client":"\#(Self.client)","refresh":"R1"}"#.utf8) }
        let suite = "SpotifyFinderTests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        addTeardownBlock { UserDefaults.standard.removePersistentDomain(forName: suite) }
        return (SpotifyAccount(keychain: keychain, defaults: defaults, send: { try await web.answer($0) }), web, keychain)
    }

    private func body(_ request: URLRequest) -> String { String(decoding: request.httpBody ?? Data(), as: UTF8.self) }
    private static let grant = (200, #"{"access_token":"A1","token_type":"Bearer","expires_in":3600}"#)
    private static func playlists(_ items: [String], next: Bool = false) -> String {
        #"{"items":[\#(items.joined(separator: ","))],"next":\#(next ? #""more""# : "null")}"#
    }
    private static func playlist(_ name: String, _ id: String) -> String {
        #"{"uri":"spotify:playlist:\#(id)","name":"\#(name)","owner":{"display_name":"Someone"}}"#
    }

    private func failure(_ account: SpotifyAccount, kind: SpotifyKind = .track) async -> SpotifyFailure? {
        do { _ = try await account.find("x", kind: kind, within: .seconds(5)); return nil }
        catch { return error as? SpotifyFailure }
    }

    func testOnlyCheckedAddressesAreMade() {
        XCTAssertEqual(SpotifyAddress("spotify:track:\(Self.id)", kind: .track)?.text, "spotify:track:\(Self.id)")
        for bad in ["spotify:album:\(Self.id)", "spotify:track:short", "spotify:track:\(Self.id)\n", "spotify:track:\(Self.id.dropLast())\"",
                    "https://open.spotify.com/track/\(Self.id)", "x:spotify:track:\(Self.id)", "spotify:track:", ""] {
            XCTAssertNil(SpotifyAddress(bad, kind: .track), bad)
        }
    }

    func testTheSignInPageAsksOnlyForPlaylistsAndCarriesNoVerifier() throws {
        let signIn = try SpotifySignIn(clientID: Self.client, port: 50123)
        let url = try XCTUnwrap(URLComponents(url: signIn.page, resolvingAgainstBaseURL: false))
        let query = Dictionary(uniqueKeysWithValues: try XCTUnwrap(url.queryItems).map { ($0.name, $0.value ?? "") })
        XCTAssertEqual(url.host, "accounts.spotify.com")
        XCTAssertEqual(query["scope"], "playlist-read-private playlist-read-collaborative")
        XCTAssertEqual(query["redirect_uri"], "http://127.0.0.1:50123/spotify/callback")
        XCTAssertEqual(query["code_challenge_method"], "S256")
        XCTAssertEqual(query["code_challenge"]?.count, 43)
        XCTAssertTrue((43...128).contains(signIn.verifier.count))
        XCTAssertFalse(signIn.page.absoluteString.contains(signIn.verifier))
        XCTAssertNotEqual(try SpotifySignIn(clientID: Self.client, port: 50123).state, signIn.state)
    }

    func testOnlyTheAnswerToThisSignInIsRead() throws {
        let signIn = try SpotifySignIn(clientID: Self.client, port: 1)
        XCTAssertEqual(signIn.callback(requestLine: "GET /spotify/callback?code=abc&state=\(signIn.state) HTTP/1.1"), .code("abc"))
        XCTAssertEqual(signIn.callback(requestLine: "GET /spotify/callback?error=access_denied&state=\(signIn.state) HTTP/1.1"), .declined)
        for other in ["GET /spotify/callback?code=abc&state=wrong HTTP/1.1", "GET /spotify/callback?code=abc HTTP/1.1",
                      "GET /favicon.ico HTTP/1.1", "POST /spotify/callback?code=abc&state=\(signIn.state) HTTP/1.1",
                      "GET /spotify/callback?state=\(signIn.state) HTTP/1.1", "GET @evil/spotify/callback HTTP/1.1", ""] {
            XCTAssertNil(signIn.callback(requestLine: other), other)
        }
        XCTAssertTrue(SpotifySignIn.validClientID(Self.client))
        XCTAssertFalse(SpotifySignIn.validClientID(Self.client.uppercased()))
        XCTAssertFalse(SpotifySignIn.validClientID("abc"))
    }

    func testSigningInKeepsTheRefreshTokenAndSigningOutRemovesIt() async throws {
        let (account, web, keychain) = try make([(200, #"{"access_token":"A1","expires_in":3600,"refresh_token":"R9"}"#)], signedIn: false)
        XCTAssertFalse(account.signedIn)
        let none = await failure(account)
        XCTAssertEqual(none, .signedOut)
        let signIn = try SpotifySignIn(clientID: Self.client, port: 50123)
        try await account.finish(signIn, code: "c+/=")
        XCTAssertTrue(account.signedIn)
        let requests = await web.requests
        XCTAssertEqual(requests.count, 1)
        XCTAssertTrue(body(requests[0]).contains("code=c%2B%2F%3D&redirect_uri=http%3A%2F%2F127.0.0.1%3A50123%2Fspotify%2Fcallback"))
        XCTAssertTrue(body(requests[0]).contains("code_verifier=\(signIn.verifier)"))
        XCTAssertTrue(String(decoding: try XCTUnwrap(keychain.items[SpotifyAccount.service]), as: UTF8.self).contains("R9"))
        try account.signOut()
        XCTAssertFalse(account.signedIn)
        XCTAssertTrue(keychain.items.isEmpty)
    }

    func testFindReturnsTheFirstUsableMatchAndReusesTheAccessToken() async throws {
        let found = #"{"tracks":{"items":[null,{"uri":"spotify:episode:\#(Self.otherID)","name":"No"},{"uri":"spotify:track:\#(Self.id)","name":"So\nng","artists":[{"name":"A"},{"name":"B"}]}]}}"#
        let (account, web, _) = try make([Self.grant, (200, found), (200, #"{"tracks":{"items":[]}}"#)])
        let item = try await account.find("a & b+c", kind: .track, within: .seconds(5))
        XCTAssertEqual(item?.address.text, "spotify:track:\(Self.id)")
        XCTAssertEqual(item?.name, "So ng")
        XCTAssertEqual(item?.by, "A, B")
        let none = try await account.find("nothing", kind: .track, within: .seconds(5))
        XCTAssertNil(none)
        let requests = await web.requests
        XCTAssertEqual(requests.map { $0.url?.path }, ["/api/token", "/v1/search", "/v1/search"])
        XCTAssertEqual(requests[1].url?.query(percentEncoded: true), "q=a%20%26%20b%2Bc&type=track&limit=5")
        XCTAssertEqual(requests[1].value(forHTTPHeaderField: "Authorization"), "Bearer A1")
    }

    func testThePersonsOwnPlaylistComesFirst() async throws {
        let (account, web, _) = try make([
            Self.grant,
            (200, Self.playlists(["null", Self.playlist("Workout 2024", Self.otherID)], next: true)),
            (200, Self.playlists([Self.playlist("Wörkout", Self.id)])),
            (200, Self.playlists([Self.playlist("Workout 2024", Self.otherID)])),
            (200, Self.playlists([])),
            (200, #"{"playlists":{"items":[\#(Self.playlist("Jazz", Self.id))]}}"#)
        ])
        let exact = try await account.find("my workout playlist", kind: .playlist, within: .seconds(5))
        XCTAssertEqual(exact?.address.text, "spotify:playlist:\(Self.id)", "the same name wins over one that contains it")
        let partial = try await account.find("workout", kind: .playlist, within: .seconds(5))
        XCTAssertEqual(partial?.address.text, "spotify:playlist:\(Self.otherID)")
        let shared = try await account.find("jazz", kind: .playlist, within: .seconds(5))
        XCTAssertEqual(shared?.name, "Jazz")
        let paths = await web.paths
        XCTAssertEqual(paths, ["/api/token", "/v1/me/playlists", "/v1/me/playlists", "/v1/me/playlists", "/v1/me/playlists", "/v1/search"])
    }

    func testAFailedPageKeepsThePlaylistAlreadyFound() async throws {
        let (account, _, _) = try make([
            Self.grant, (200, Self.playlists([Self.playlist("Workout 2024", Self.id)], next: true)), (429, "{}"),
            (200, Self.playlists([], next: true)), (429, "{}")])
        let kept = try await account.find("workout", kind: .playlist, within: .seconds(5))
        XCTAssertEqual(kept?.name, "Workout 2024")
        let none = await failure(account, kind: .playlist)
        XCTAssertEqual(none, .unavailable, "a stranger's playlist does not stand in for one that could not be read")
    }

    func testANewRefreshTokenReplacesTheOldOne() async throws {
        let (account, _, keychain) = try make([
            (200, #"{"access_token":"A1","expires_in":3600,"refresh_token":"R2"}"#), (200, #"{"albums":{"items":[]}}"#)])
        _ = try await account.find("x", kind: .album, within: .seconds(5))
        XCTAssertTrue(String(decoding: try XCTUnwrap(keychain.items[SpotifyAccount.service]), as: UTF8.self).contains("R2"))
    }

    func testOnlyAnEndedSignInSignsOut() async throws {
        for answer in [(500, ""), (429, "{}"), (400, #"{"error":"invalid_client"}"#)] {
            let (account, _, keychain) = try make([answer])
            let failed = await failure(account)
            XCTAssertNotNil(failed)
            XCTAssertNotEqual(failed, .signedOut)
            XCTAssertTrue(account.signedIn)
            XCTAssertFalse(keychain.items.isEmpty)
        }
        let (account, _, keychain) = try make([(400, #"{"error":"invalid_grant"}"#)])
        let ended = await failure(account)
        XCTAssertEqual(ended, .signedOut)
        XCTAssertFalse(account.signedIn)
        XCTAssertTrue(keychain.items.isEmpty)
    }

    func testAnExpiredAccessTokenIsRenewedOnce() async throws {
        let (account, web, _) = try make([Self.grant, (401, "{}"), Self.grant, (401, "{}")])
        let refused = await failure(account)
        XCTAssertEqual(refused, .refused)
        let paths = await web.paths
        XCTAssertEqual(paths, ["/api/token", "/v1/search", "/api/token", "/v1/search"])
        let (limited, _, _) = try make([Self.grant, (429, "{}")])
        let busy = await failure(limited)
        XCTAssertEqual(busy, .unavailable)
    }
}
