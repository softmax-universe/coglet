import Network
import SoftmaxCore
import XCTest
@testable import Softmax

@MainActor private final class OneItemKeychain: HubKeychain {
    var item: Data?
    func read(service: String) throws -> Data? { item }
    func add(_ data: Data, service: String, accessibility: HubKeyAccessibility) throws { item = data }
    func delete(service: String) throws { item = nil }
}

@MainActor final class SpotifySignInTests: XCTestCase {
    private func waitFor(_ condition: () -> Bool) async -> Bool {
        for _ in 0..<200 where !condition() { try? await Task.sleep(for: .milliseconds(20)) }
        return condition()
    }

    private func make(status: Int = 200, expectedRedirect: String? = nil) throws -> (SpotifyAccount, OneItemKeychain) {
        let suite = "SpotifySignInTests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        addTeardownBlock { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let keychain = OneItemKeychain()
        let account = SpotifyAccount(keychain: keychain, defaults: defaults, send: { request in
            if let expectedRedirect {
                let body = String(decoding: request.httpBody ?? Data(), as: UTF8.self)
                let fields = URLComponents(string: "http://localhost/?" + body)?.queryItems
                XCTAssertEqual(fields?.first { $0.name == "redirect_uri" }?.value, expectedRedirect)
            }
            return (Data(#"{"access_token":"A","expires_in":3600,"refresh_token":"R"}"#.utf8), status)
        })
        account.clientID = String(repeating: "0a", count: 16)
        return (account, keychain)
    }

    /// What the browser is sent back to: the address in the page, with an answer.
    private func returned(_ page: URL, _ answer: String, state: String? = nil) throws -> URL {
        let items = try XCTUnwrap(URLComponents(url: page, resolvingAgainstBaseURL: false)?.queryItems)
        let redirect = try XCTUnwrap(items.first { $0.name == "redirect_uri" }?.value)
        let given = try XCTUnwrap(items.first { $0.name == "state" }?.value)
        return try XCTUnwrap(URL(string: "\(redirect)?\(answer)&state=\(state ?? given)"))
    }

    private func status(_ url: URL) async throws -> Int {
        let session = URLSession(configuration: .ephemeral)
        defer { session.finishTasksAndInvalidate() }
        return try await (session.data(from: url).1 as? HTTPURLResponse)?.statusCode ?? 0
    }

    func testTheBrowsersAnswerSignsInAndAForeignOneDoesNot() async throws {
        let expected = "http://127.0.0.1:43827/spotify/callback"
        let setup = SpotifyAccountRow.subtitle(signedIn: false, flow: .idle, signOutFailed: false, clientID: "")
        XCTAssertTrue(setup.contains(expected))
        let (account, keychain) = try make(expectedRedirect: expected)
        var pages: [URL] = []
        let flow = SpotifySignInFlow(account: account, openPage: { pages.append($0) })
        defer { flow.cancel() }
        flow.start()
        let opened = await waitFor { !pages.isEmpty }
        XCTAssertTrue(opened)
        let page = try XCTUnwrap(pages.first)
        let redirect = URLComponents(url: page, resolvingAgainstBaseURL: false)?.queryItems?
            .first { $0.name == "redirect_uri" }?.value
        XCTAssertEqual(redirect, expected)
        let foreign = try await status(try returned(page, "code=c", state: "other"))
        XCTAssertEqual(foreign, 404)
        XCTAssertEqual(flow.state, .waiting)
        XCTAssertFalse(account.signedIn)
        let own = try await status(try returned(page, "code=c"))
        XCTAssertEqual(own, 200)
        let done = await waitFor { account.signedIn && flow.state == .idle }
        XCTAssertTrue(done)
        XCTAssertNotNil(keychain.item)
    }

    func testDecliningAndCancellingLeaveThePersonSignedOut() async throws {
        let (account, _) = try make()
        var pages: [URL] = []
        let flow = SpotifySignInFlow(account: account, openPage: { pages.append($0) })
        flow.start()
        _ = await waitFor { !pages.isEmpty }
        _ = try await status(try returned(try XCTUnwrap(pages.first), "error=access_denied"))
        let declined = await waitFor { flow.state == .failed("Spotify was not connected.") }
        XCTAssertTrue(declined)
        flow.start()
        flow.cancel()
        XCTAssertEqual(flow.state, .idle)
        try? await Task.sleep(for: .milliseconds(200))
        XCTAssertEqual(pages.count, 1, "a cancelled sign-in opens no page")
        XCTAssertFalse(account.signedIn)
    }

    func testAnOccupiedCallbackPortFailsWithoutOpeningTheBrowserAndCanRetry() async throws {
        let parameters = NWParameters.tcp
        parameters.requiredLocalEndpoint = .hostPort(host: .ipv4(.loopback), port: 43827)
        let occupying = try NWListener(using: parameters)
        defer { occupying.cancel() }
        var listening = false
        occupying.stateUpdateHandler = { change in
            MainActor.assumeIsolated {
                if case .ready = change { listening = true }
            }
        }
        occupying.newConnectionHandler = { $0.cancel() }
        occupying.start(queue: .main)
        let ready = await waitFor { listening }
        XCTAssertTrue(ready)
        guard ready else { return }

        let (account, keychain) = try make()
        var pages: [URL] = []
        let flow = SpotifySignInFlow(account: account, openPage: { pages.append($0) })
        defer { flow.cancel() }
        flow.start()
        let failed = await waitFor { if case .failed = flow.state { return true }; return false }
        XCTAssertTrue(failed, "an occupied registered port must fail instead of choosing another port")
        XCTAssertTrue(pages.isEmpty)
        XCTAssertFalse(account.signedIn)
        XCTAssertNil(keychain.item)
        occupying.cancel()
        // Cancellation releases the listener asynchronously on its queue.
        try? await Task.sleep(for: .milliseconds(200))
        flow.start()
        let retried = await waitFor { !pages.isEmpty }
        XCTAssertTrue(retried, "the existing Connect Spotify action can retry after the port is released")
    }

    func testAWrongClientIDOpensNothing() throws {
        let (account, _) = try make()
        account.clientID = "not one"
        let flow = SpotifySignInFlow(account: account, openPage: { _ in XCTFail("opened") })
        flow.start()
        guard case .failed = flow.state else { return XCTFail("\(flow.state)") }
    }

    func testTheKeptIDFillsAnEmptyBoxOnly() async throws {
        let (account, _) = try make()
        let kept = String(repeating: "1b", count: 16), own = account.clientID
        let flow = SpotifySignInFlow(account: account, findID: { kept }, openPage: { _ in })
        await flow.lookForID()
        XCTAssertEqual(account.clientID, own)
        account.clientID = ""
        await flow.lookForID()
        XCTAssertEqual(account.clientID, kept)
        account.clientID = ""
        await SpotifySignInFlow(account: account, findID: { "not one" }, openPage: { _ in }).lookForID()
        XCTAssertEqual(account.clientID, "")
    }

    func testTheRowSaysWhatIsNext() {
        func text(_ id: String) -> String {
            SpotifyAccountRow.subtitle(signedIn: false, flow: .idle, signOutFailed: false, clientID: id)
        }
        XCTAssertTrue(text("").contains("developer.spotify.com"))
        XCTAssertTrue(text("not one").hasPrefix("That is not a client ID."))
        XCTAssertTrue(text(" " + String(repeating: "0a", count: 16) + "\n").contains("Connect opens Spotify"))
    }
}
