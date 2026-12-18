import XCTest
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif
@testable import SoftmaxCore

/// A hub link that can also report conversation support (like softmax-conversation-bridge).
@MainActor
private final class ConversationFakeLink: ConversationHubLink {
    var callback: ((HubLinkEvent) -> Void)?
    var conversationSupported = false
    var onConversation: ((HubConversationEvent) -> Void)?
    func start(key: Data, event: @escaping (HubLinkEvent) -> Void) throws { callback = event }
    func connect(_ pairing: HubPairing) throws {}
    func stop() { callback = nil }
    func conversationTurn(text: String, turnID: String, source: ConversationSource) throws {}
    func conversationCancel(turnID: String) throws {}
}

/// Token broker that is unavailable until the hub connects.
private final class GatedTokens: RealtimeTokenSource, @unchecked Sendable {
    private let lock = NSLock()
    private var isUp = false
    var up: Bool {
        get { lock.lock(); defer { lock.unlock() }; return isUp }
        set { lock.lock(); isUp = newValue; lock.unlock() }
    }
    func mint(route: VoiceRoute) async throws -> EphemeralRealtimeToken {
        guard up else { throw HubError.unavailable }
        return EphemeralRealtimeToken(route: route, token: "ephemeral-test", expiresAt: Date().addingTimeInterval(100), model: "test")
    }
}

@MainActor private final class SocketCounter {
    var requests = 0
    let socket = FakeSocket()
    func make(_ request: URLRequest, _ receive: @escaping @MainActor (String) -> Void,
              _ disconnected: @escaping @MainActor () -> Void) -> any RealtimeSocket {
        requests += 1; return socket
    }
}

@MainActor
final class HubWarmAndRoutingTests: XCTestCase, @unchecked Sendable {
    private func pairing() throws -> HubPairing {
        try HubPairing.parse(#"{"name":"Stored router","hub":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","addresses":["127.0.0.1:1234"]}"#)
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
        XCTAssertEqual(warm.state, .warming); XCTAssertEqual(connects, 2)
        warm.connected(); warm.turnBegan(); warm.warmFailed()
        XCTAssertEqual(warm.state, .inUse, "a failed warm never cuts a live turn")
    }

    func testSessionWarmWithoutTokenNotifiesWarmFailed() async {
        let session = RealtimeVoiceSession(manager: RealtimeSessionManager(preferred: .openaiRealtime, tokens: GatedTokens()))
        var reason: String?, failed = 0
        session.onRoute = { _, r in reason = r }
        session.onWarmFailed = { failed += 1 }
        session.warm()
        for _ in 0..<1000 where failed == 0 { await Task.yield() }
        XCTAssertEqual(failed, 1)
        XCTAssertEqual(reason, "token_unavailable")
        XCTAssertEqual(session.route, .localMac)
    }

    func testLaunchPrewarmFailureThenHubConnectedRewarms() async {
        let tokens = GatedTokens(), sockets = SocketCounter()
        let session = RealtimeVoiceSession(manager: RealtimeSessionManager(preferred: .openaiRealtime, tokens: tokens), sockets: sockets.make)
        var warm: WarmEarsController!
        warm = WarmEarsController(microphone: nil, now: { 0 }, connect: { session.warm() }, disconnect: { _ in session.close() })
        session.onWarmFailed = { warm.warmFailed() }
        warm.userActive() // launch: hub still connecting, broker unavailable
        for _ in 0..<1000 where warm.state == .warming { await Task.yield() }
        XCTAssertEqual(warm.state, .cold, "failed pre-warm must not stay warming for the TTL")
        XCTAssertEqual(sockets.requests, 0)
        tokens.up = true
        warm.userActive() // what AppRealtimeVoice.hubConnected() does
        for _ in 0..<1000 where sockets.requests == 0 { await Task.yield() }
        XCTAssertEqual(warm.state, .warming)
        XCTAssertEqual(sockets.requests, 1, "cloud socket opens as soon as the hub connects")
        session.close()
    }

    func testConversationDestinationRoutesByHubCapability() throws {
        let store = MemoryHubStore(), link = ConversationFakeLink()
        store.key = Data(repeating: 8, count: 32); store.hub = try pairing()
        let hub = HubConnection(account: HubAccount(store: store), link: link)
        hub.start()
        XCTAssertEqual(hub.destination, .remote)
        XCTAssertEqual(hub.conversationDestination, .remote, "not yet connected: fail closed, never local")
        link.callback?(.ready(device: String(repeating: "a", count: 64)))
        link.callback?(.connected)
        XCTAssertEqual(hub.state, .connected)
        XCTAssertFalse(hub.conversationSupported)
        XCTAssertEqual(hub.conversationDestination, .local, "Router 2.2 coglet-hub has no conversation: run locally")
        link.conversationSupported = true
        XCTAssertEqual(hub.conversationDestination, .remote, "conversation companion: remote")
        link.conversationSupported = false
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
