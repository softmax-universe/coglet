import XCTest
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif
@testable import SoftmaxCore

@MainActor
private final class ConversationFakeLink: HubLink, ConversationHubLink {
    var callback: ((HubLinkEvent) -> Void)?
    var conversationSupported = false
    var onConversation: ((HubConversationEvent) -> Void)?
    func start(key: Data, event: @escaping (HubLinkEvent) -> Void) throws { callback = event }
    func connect(_ pairing: HubPairing) throws {}
    func stop() { callback = nil }
    func conversationTurn(text: String, turnID: String, source: ConversationSource) throws {}
    func conversationCancel(turnID: String) throws {}
}

@MainActor
final class HubWarmAndRoutingTests: XCTestCase, @unchecked Sendable {
    private let device = String(repeating: "a", count: 64)
    private func pairing() throws -> HubPairing {
        try HubPairing.parse(#"{"name":"Hub","hub":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","addresses":["127.0.0.1:1234"]}"#)
    }

    func testWarmFailedReturnsWarmingToColdAndAllowsRewarm() {
        var connects = 0, teardowns = 0
        let warm = WarmEarsController(microphone: nil, now: { 0 }, connect: { connects += 1 }, disconnect: { _ in teardowns += 1 })
        warm.userActive()
        XCTAssertEqual(warm.state, .warming); XCTAssertEqual(connects, 1)
        warm.userActive(); XCTAssertEqual(connects, 1, "warming: no duplicate connect")
        warm.warmFailed()
        XCTAssertEqual(warm.state, .cold); XCTAssertEqual(teardowns, 0)
        warm.userActive()
        XCTAssertEqual(warm.state, .warming); XCTAssertEqual(connects, 2, "re-warms once the hub can mint a token")
        warm.connected(); warm.turnBegan(); warm.warmFailed()
        XCTAssertEqual(warm.state, .inUse, "a failed warm never cuts a live turn")
    }

    func testSessionWarmWithoutTokenNotifiesWarmFailed() async {
        struct Down: RealtimeTokenSource {
            func mint(route: VoiceRoute) async throws -> EphemeralRealtimeToken { throw HubError.unavailable }
        }
        let session = RealtimeVoiceSession(manager: RealtimeSessionManager(preferred: .openaiRealtime, tokens: Down()))
        var reason: String?, failed = 0
        session.onRoute = { _, r in reason = r }
        session.onWarmFailed = { failed += 1 }
        session.warm()
        for _ in 0..<1000 where failed == 0 { await Task.yield() }
        XCTAssertEqual(failed, 1); XCTAssertEqual(reason, "token_unavailable"); XCTAssertEqual(session.route, .localMac)
    }

    func testLaunchPrewarmFailureThenHubConnectedRewarms() async {
        struct Gate: RealtimeTokenSource {
            let up: @Sendable () -> Bool
            func mint(route: VoiceRoute) async throws -> EphemeralRealtimeToken {
                guard up() else { throw HubError.unavailable }
                return .init(route: route, token: "t", expiresAt: Date().addingTimeInterval(100), model: "m")
            }
        }
        final class Flag: @unchecked Sendable { var up = false }
        let flag = Flag()
        let h = RouteSocketCounter()
        let session = RealtimeVoiceSession(manager: RealtimeSessionManager(preferred: .openaiRealtime, tokens: Gate(up: { flag.up })), sockets: h.make)
        var warm: WarmEarsController!
        warm = WarmEarsController(microphone: nil, now: { 0 }, connect: { session.warm() }, disconnect: { _ in session.close() })
        session.onWarmFailed = { warm.warmFailed() }
        warm.userActive() // launch: hub still connecting
        for _ in 0..<1000 where warm.state == .warming { await Task.yield() }
        XCTAssertEqual(warm.state, .cold); XCTAssertEqual(h.requests, 0)
        flag.up = true
        warm.userActive() // AppRealtimeVoice.hubConnected()
        for _ in 0..<1000 where h.requests == 0 { await Task.yield() }
        XCTAssertEqual(warm.state, .warming); XCTAssertEqual(h.requests, 1, "cloud socket opened as soon as the hub connects")
        session.close()
    }

    func testConversationDestinationRoutesByHubCapability() throws {
        let store = MemoryHubStore(), link = ConversationFakeLink()
        store.key = Data(repeating: 8, count: 32); store.hub = try pairing()
        let hub = HubConnection(account: HubAccount(store: store), link: link)
        hub.start()
        XCTAssertEqual(hub.destination, .remote)
        XCTAssertEqual(hub.conversationDestination, .remote, "not yet connected: fail closed, never local")
        link.callback?(.ready(device: device))
        link.callback?(.connected)
        XCTAssertEqual(hub.state, .connected)
        XCTAssertFalse(hub.conversationSupported)
        XCTAssertEqual(hub.conversationDestination, .local, "Router 2.2 coglet-hub has no conversation: run locally")
        link.conversationSupported = true
        XCTAssertEqual(hub.conversationDestination, .remote, "conversation companion: remote")
        link.callback?(.offline)
        XCTAssertEqual(hub.conversationDestination, .remote, "companion disconnect fails closed")
        hub.stop()
        let local = HubConnection(account: HubAccount(store: MemoryHubStore()), link: ConversationFakeLink())
        XCTAssertEqual(local.conversationDestination, .unknown)
        local.start()
        XCTAssertEqual(local.conversationDestination, .local)
        local.stop()
    }
}

@MainActor
private final class RouteSocketCounter {
    var requests = 0
    func make(_ request: URLRequest, _ receive: @escaping @MainActor (String) -> Void,
              _ disconnected: @escaping @MainActor () -> Void) -> any RealtimeSocket {
        requests += 1; return FakeSocket()
    }
}
