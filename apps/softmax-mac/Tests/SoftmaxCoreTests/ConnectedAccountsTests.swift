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

    private func listed(_ accounts: [(String, Bool)], state: String = "connected") -> AccountAnswer {
        AccountAnswer(["kind": "account", "service": "gmail", "state": state, "accounts": accounts.map {
            ["id": $0.0, "address": "\($0.0)@example.com", "expired": $0.1, "default": $0.0 == "ca_1"] as [String: Any]
        }], for: .gmail)
    }
    private func settle(_ done: () -> Bool) async {
        for _ in 0..<2000 where !done() { try? await Task.sleep(for: .milliseconds(1)) }
        let met = done()
        XCTAssertTrue(met)
    }

    func testAddingWaitsForASecondWorkingAccount() async {
        let one = listed([("ca_1", false)])
        let two = listed([("ca_1", false), ("ca_2", false)])
        let hub = Hub([one, .signIn(page), one, two])
        let accounts = make(hub)
        accounts.look(.gmail)
        await settle { accounts.state(.gmail) == .connected }
        accounts.add(.gmail)
        await settle { accounts.accounts(.gmail).count == 2 }
        XCTAssertEqual(accounts.state(.gmail), .connected)
        XCTAssertEqual(hub.asked, [.status, .add, .status, .status])
        XCTAssertEqual(hub.opened, [page])
        accounts.openAgain(.gmail)
        XCTAssertEqual(hub.opened, [page, page])
    }

    func testEachButtonNamesOneAccountAndAFailureKeepsTheList() async {
        let hub = Hub([listed([("ca_1", true), ("ca_2", false)]), .failed])
        let accounts = make(hub)
        accounts.look(.gmail)
        await settle { accounts.accounts(.gmail).count == 2 }
        XCTAssertTrue(accounts.accounts(.gmail)[0].expired)
        XCTAssertEqual(accounts.state(.gmail), .connected)
        accounts.disconnect(.gmail, account: "ca_2")
        await settle { accounts.state(.gmail) == .failed }
        XCTAssertEqual(accounts.accounts(.gmail).map(\.id), ["ca_1", "ca_2"])
        XCTAssertEqual(hub.named, [nil, "ca_2"])
    }

    func testOnlyExpiredAccountsAreNotConnected() async {
        let accounts = make(Hub([listed([("ca_1", true)], state: "not_connected")]))
        accounts.look(.gmail)
        await settle { accounts.state(.gmail) == .notConnected }
        XCTAssertEqual(accounts.accounts(.gmail).count, 1)
    }

    /// A product's switch is the hub's too: looking sets it on, and switching off sets it off.
    func testAProductsSwitchReachesTheHub() async {
        let hub = Hub([.accounts([], forgotten: false), .notConnected, .accounts([], forgotten: false)])
        let accounts = make(hub)
        func answered() async {
            for _ in 0..<2000 where accounts.state(.googledrive) == .asking { try? await Task.sleep(for: .milliseconds(1)) }
        }
        accounts.look(.googledrive)
        await answered()
        accounts.disable(.googledrive)
        await answered()
        accounts.enable(.googledrive)
        await answered()
        XCTAssertEqual(hub.asked, [.enable, .disable, .enable])
        XCTAssertFalse(AccountService.gmail.isProduct)
        XCTAssertEqual(AccountService.products.count, 7)
    }

    /// A damaged file leaves the hub's switch off, and choosing an account is the only press that repairs it.
    func testChoosingAProductsAccountSwitchesTheHubOnAgain() async {
        let hub = Hub([.accounts([LinkedAccount(id: "ca_1", address: "")], forgotten: false)])
        let accounts = make(hub)
        for service in [AccountService.googledrive, .gmail] {
            accounts.makeDefault(service, account: "ca_1")
            for _ in 0..<2000 where accounts.state(service) == .asking { try? await Task.sleep(for: .milliseconds(1)) }
        }
        XCTAssertEqual(hub.asked, [.makeDefault, .enable, .makeDefault])
    }

    func testAccountsAreOffUntilThePersonTurnsThemOn() async {
        for service in AccountService.allCases { XCTAssertFalse(service.descriptor.enabledByDefault) }
    }
}
