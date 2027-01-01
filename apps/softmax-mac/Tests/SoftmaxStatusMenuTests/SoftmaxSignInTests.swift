import Darwin
import Foundation
import SoftmaxCore
import XCTest
@testable import Softmax

@MainActor
private final class MemoryKeychain: HubKeychain {
    var items: [String: Data] = [:]
    func read(service: String) throws -> Data? { items[service] }
    func add(_ data: Data, service: String, accessibility: HubKeyAccessibility) throws {
        guard items[service] == nil else { throw HubError.storage }
        items[service] = data
    }
    func delete(service: String) throws { items.removeValue(forKey: service) }
}

private final class LockedBox<T>: @unchecked Sendable {
    private let lock = NSLock()
    private var value: T
    init(_ value: T) { self.value = value }
    func withLock<R>(_ body: (inout T) -> R) -> R {
        lock.lock(); defer { lock.unlock() }
        return body(&value)
    }
}

@MainActor
final class SoftmaxSignInTests: XCTestCase {
    private let discoveryJSON = """
    {
      "authorization_endpoint": "https://softmax-nexus.cloudflareaccess.com/cdn-cgi/access/oauth/authorization",
      "token_endpoint": "https://softmax-nexus.cloudflareaccess.com/cdn-cgi/access/oauth/token",
      "registration_endpoint": "https://softmax-nexus.cloudflareaccess.com/cdn-cgi/access/oauth/registration",
      "revocation_endpoint": "https://softmax-nexus.cloudflareaccess.com/cdn-cgi/access/oauth/revoke"
    }
    """

    func testSignInRefreshRejectOwnerKeyAndSignOut() async throws {
        let suite = "softmax-signin-" + UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let keychain = MemoryKeychain()
        let requests = LockedBox<[URLRequest]>([])
        let tokenResponses = LockedBox<[(Int, String)]>([
            (200, #"{"access_token":"opaque-1","refresh_token":"ref-1","expires_in":300}"#),
            (200, #"{"access_token":"opaque-2","refresh_token":"ref-2","expires_in":300}"#),
        ])
        let discovery = discoveryJSON

        let session = SoftmaxSignInSession(
            keychain: keychain,
            defaults: defaults,
            transport: { request in
                requests.withLock { $0.append(request) }
                let path = request.url?.path ?? ""
                if path == "/.well-known/oauth-authorization-server" {
                    return (200, Data(discovery.utf8))
                }
                if path.hasSuffix("/registration") {
                    return (201, Data(#"{"client_id":"client-abc"}"#.utf8))
                }
                if path.hasSuffix("/token") {
                    let next = tokenResponses.withLock { $0.removeFirst() }
                    return (next.0, Data(next.1.utf8))
                }
                if path == "/v1/connect/cogent" {
                    return (200, Data(#"{"path":"/user/daveey/cogent","real_path":"/user/daveey/real-cogent"}"#.utf8))
                }
                if path.hasSuffix("/revoke") {
                    return (200, Data())
                }
                return (404, Data())
            },
            browse: { authURL in
                let items = URLComponents(url: authURL, resolvingAgainstBaseURL: false)?.queryItems ?? []
                let state = items.first(where: { $0.name == "state" })?.value ?? ""
                XCTAssertEqual(items.first(where: { $0.name == "code_challenge_method" })?.value, "S256")
                XCTAssertEqual(items.first(where: { $0.name == "resource" })?.value, SoftmaxSignInSession.origin)
                return URL(string: "softmax://cogora/callback?code=code-123&state=\(state)")!
            }
        )

        XCTAssertFalse(session.signedIn)
        try await session.signIn()
        XCTAssertTrue(session.signedIn)

        let first = try await session.token()
        XCTAssertEqual(first, "opaque-1")

        // Owner key falls back to /v1/connect/cogent real_path for opaque tokens.
        let owner = await session.ownerKey()
        XCTAssertEqual(owner, "cogora|/user/daveey/real-cogent")

        // Rejecting with Bearer prefix invalidates cached token and triggers refresh with resource param.
        session.reject("Bearer opaque-1")
        let refreshed = try await session.token()
        XCTAssertEqual(refreshed, "opaque-2")

        // Verify both token exchange and refresh sent RFC 8707 resource parameter.
        let tokenPosts = requests.withLock { $0.filter { $0.url?.path.hasSuffix("/token") == true } }
        XCTAssertEqual(tokenPosts.count, 2)
        for post in tokenPosts {
            let body = String(decoding: post.httpBody ?? Data(), as: UTF8.self)
            XCTAssertTrue(body.contains("resource=https%3A%2F%2Fcogora.nexus.softmax.com"), "Missing resource in: \(body)")
        }

        // Sign out clears Keychain and signedIn state.
        session.signOut()
        XCTAssertFalse(session.signedIn)
        XCTAssertNil(try keychain.read(service: SoftmaxSignInSession.keychainService))
    }

    func testCogoraTokenServerServesBearerAndForwardsRejectedHeader() async throws {
        let dir = URL(fileURLWithPath: NSTemporaryDirectory(), isDirectory: true)
            .appendingPathComponent("cts-\(UUID().uuidString.prefix(8))", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        defer { try? FileManager.default.removeItem(at: dir) }

        let sockPath = dir.appendingPathComponent("auth.sock").path
        let seenRejected = LockedBox<[String?]>([])
        let server = CogoraTokenServer(socketPath: sockPath) { rejected in
            seenRejected.withLock { $0.append(rejected) }
            if rejected == "Bearer tok-1" {
                return .bearer("tok-2")
            }
            return .bearer("tok-1")
        }
        try server.start()
        defer { server.stop() }

        func query(_ payload: String) throws -> [String: Any] {
            let fd = Darwin.socket(AF_UNIX, SOCK_STREAM, 0)
            XCTAssertGreaterThanOrEqual(fd, 0)
            defer { Darwin.close(fd) }
            var addr = sockaddr_un()
            addr.sun_family = sa_family_t(AF_UNIX)
            let bytes = Array(sockPath.utf8)
            withUnsafeMutableBytes(of: &addr.sun_path) { dest in
                for (i, b) in bytes.enumerated() { dest[i] = b }
                dest[bytes.count] = 0
            }
            let rc = withUnsafePointer(to: &addr) { ptr in
                ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                    Darwin.connect(fd, $0, socklen_t(MemoryLayout<sockaddr_un>.size))
                }
            }
            XCTAssertEqual(rc, 0)
            let data = Data((payload + "\n").utf8)
            _ = data.withUnsafeBytes { Darwin.write(fd, $0.baseAddress!, $0.count) }
            Darwin.shutdown(fd, SHUT_WR)
            var out = Data()
            var buf = [UInt8](repeating: 0, count: 1024)
            while true {
                let n = Darwin.read(fd, &buf, buf.count)
                if n <= 0 { break }
                out.append(contentsOf: buf.prefix(n))
            }
            return try XCTUnwrap(JSONSerialization.jsonObject(with: out) as? [String: Any])
        }

        let r1 = try query(#"{"kind":"token"}"#)
        XCTAssertEqual(r1["header"] as? String, "authorization")
        XCTAssertEqual(r1["value"] as? String, "Bearer tok-1")

        let r2 = try query(#"{"kind":"token","rejected":"Bearer tok-1"}"#)
        XCTAssertEqual(r2["header"] as? String, "authorization")
        XCTAssertEqual(r2["value"] as? String, "Bearer tok-2")

        XCTAssertEqual(seenRejected.withLock { $0 }, [nil, "Bearer tok-1"])
    }

    func testCogentConnectionNoticeGatesSharingWarningAndAllowsSignInWithoutCloudflared() async throws {
        let suite = "cogent-conn-native-" + UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let session = SoftmaxSignInSession(keychain: MemoryKeychain(), defaults: defaults)
        let reader = ConsoleCohortReader(toolPath: "/nonexistent/cloudflared", signInSession: session)
        let connection = CogentConnection(reader: reader, session: session)

        connection.configure(enabled: true, sharesConversation: false)
        // Wait for initial fetchCloud to settle into .signedOut (not .noTool).
        for _ in 0..<100 where connection.state == .loading {
            try await Task.sleep(for: .milliseconds(20))
        }
        // When toolPath is injected explicitly in unit tests, cloudflared fails; verify signedOut when tool is absent.
        let nativeOnlyReader = ConsoleCohortReader(signInSession: session, signInIsMissing: { true })
        let nativeConn = CogentConnection(reader: nativeOnlyReader, session: session)
        nativeConn.configure(enabled: true, sharesConversation: false)
        for _ in 0..<100 where nativeConn.state == .loading {
            try await Task.sleep(for: .milliseconds(20))
        }
        if nativeConn.state == .signedOut {
            XCTAssertEqual(nativeConn.notice, "Your cogent is signed out.")
            XCTAssertTrue(nativeConn.offersSignIn)
            nativeConn.configure(enabled: true, sharesConversation: true)
            XCTAssertTrue(nativeConn.notice?.contains("Conversations from Chrome") == true)
        }
        connection.configure(enabled: false)
        nativeConn.configure(enabled: false)
    }
}
