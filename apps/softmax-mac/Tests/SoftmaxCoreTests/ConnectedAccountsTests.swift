import XCTest
@testable import SoftmaxCore

@MainActor final class ConnectedAccountsTests: XCTestCase {
    private final class Hub {
        var answers: [AccountAnswer]
        private(set) var asked: [AccountAction] = []
        private(set) var opened: [URL] = []
        init(_ answers: [AccountAnswer]) { self.answers = answers }
        private(set) var named: [String?] = []
        func answer(_ action: AccountAction, _ account: String?) -> AccountAnswer {
            named.append(account)
            asked.append(action)
            return answers.count > 1 ? answers.removeFirst() : answers[0]
        }
        func open(_ url: URL) { opened.append(url) }
    }
    private let page = URL(string: "https://connect.composio.dev/link/lk_1")!

    private func make(_ hub: Hub) -> ConnectedAccounts {
        ConnectedAccounts(ask: { _, action, account in hub.answer(action, account) }, open: { hub.open($0) }, pause: .milliseconds(1))
    }
    private func wait(_ accounts: ConnectedAccounts, for state: ConnectedAccounts.State) async {
        for _ in 0..<2000 where accounts.state(.slack) != state { try? await Task.sleep(for: .milliseconds(1)) }
        XCTAssertEqual(accounts.state(.slack), state)
    }

    func testLookingNeverOpensASignInPage() async {
        let hub = Hub([.notConnected])
        let accounts = make(hub)
        accounts.look(.slack)
        await wait(accounts, for: .notConnected)
        XCTAssertEqual(hub.asked, [.status])
        XCTAssertTrue(hub.opened.isEmpty)
    }

    func testConnectingOpensThePageOnceAndWaitsForTheSignIn() async {
        let hub = Hub([.signIn(page), .notConnected, .failed, .connected])
        let accounts = make(hub)
        accounts.connect(.slack)
        await wait(accounts, for: .connected)
        XCTAssertEqual(hub.asked, [.connect, .status, .status, .status])
        XCTAssertEqual(hub.opened, [page])
    }

    func testASignInThatNobodyFinishesEnds() async {
        let hub = Hub([.signIn(page), .notConnected])
        let accounts = make(hub)
        accounts.connect(.slack)
        await wait(accounts, for: .notConnected)
        XCTAssertEqual(hub.asked.count, 1 + ConnectedAccounts.looks)
    }

    func testDisconnecting() async {
        let hub = Hub([.notConnected])
        let accounts = make(hub)
        accounts.disconnect(.slack)
        await wait(accounts, for: .notConnected)
        XCTAssertEqual(hub.asked, [.disconnect])
        hub.answers = [AccountAnswer(["kind": "account", "service": "slack", "state": "forgotten"], for: .slack)]
        accounts.disconnect(.slack)
        await wait(accounts, for: .forgotten)
        accounts.look(.slack)
        XCTAssertEqual(accounts.state(.slack), .forgotten, "coming back to the page keeps the warning")
    }

    func testOnlyComposiosOwnPageIsASignInPage() async {
        func answer(_ url: String, service: String = "slack") -> AccountAnswer {
            AccountAnswer(["kind": "account", "service": service, "state": "sign_in", "url": url], for: .slack)
        }
        XCTAssertEqual(answer(page.absoluteString), .signIn(page))
        for bad in ["http://connect.composio.dev/", "https://connect.composio.dev.evil.example/", "https://a@connect.composio.dev/",
                    "https://connect.composio.dev:8443/", "file:///etc/passwd", ""] {
            XCTAssertEqual(answer(bad), .failed, bad)
        }
        XCTAssertEqual(answer(page.absoluteString, service: "github"), .failed)
        XCTAssertEqual(AccountAnswer(["kind": "account", "service": "slack", "error": "no_key"], for: .slack), .noKey)
        XCTAssertEqual(AccountAnswer([:], for: .slack), .failed)
    }

    func testAccountsAreOffUntilThePersonTurnsThemOn() async {
        for service in AccountService.allCases { XCTAssertFalse(service.descriptor.enabledByDefault) }
    }
}
