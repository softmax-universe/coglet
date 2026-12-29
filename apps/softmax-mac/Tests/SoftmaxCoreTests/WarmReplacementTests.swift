import XCTest
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif
@testable import SoftmaxCore

@MainActor private final class WarmClock { var time = 0.0 }
private actor RenewalTokens: RealtimeTokenSource {
    var requests = 0
    func mint(route: VoiceRoute) async throws -> EphemeralRealtimeToken {
        requests += 1
        // First token reaches its retirement margin at t=85. Later tokens stay
        // usable for the duration of these deterministic tests.
        return .init(route: route, token: "test", expiresAt: Date(timeIntervalSince1970: requests == 1 ? 100 : 1000), model: "test")
    }
}
@MainActor private final class RenewalSockets {
    var sockets: [FakeSocket] = []
    var receive: [@MainActor (String) -> Void] = []
    var drop: [@MainActor () -> Void] = []
    func make(_ request: URLRequest, _ text: @escaping @MainActor (String) -> Void,
              _ close: @escaping @MainActor () -> Void) -> any RealtimeSocket {
        let socket = FakeSocket()
        sockets.append(socket); receive.append(text); drop.append(close)
        return socket
    }
}
@MainActor final class WarmReplacementTests: XCTestCase, @unchecked Sendable {
    private func settle(_ h: RenewalSockets, count: Int) async {
        for _ in 0..<1000 {
            if h.sockets.count >= count { return }
            await Task.yield()
        }
        XCTFail("replacement socket did not open")
    }
    private func fixture(_ clock: WarmClock, _ h: RenewalSockets, route: VoiceRoute = .openaiRealtime)
        -> (RealtimeVoiceSession, WarmEarsController) {
        let session = RealtimeVoiceSession(manager: RealtimeSessionManager(preferred: route,
            tokens: RenewalTokens(), now: { Date(timeIntervalSince1970: clock.time) }), sockets: h.make)
        let warm = WarmEarsController(microphone: nil, now: { clock.time },
            connect: { session.warm() }, disconnect: { _ in session.close() })
        session.onReady = { warm.connected() }
        session.onWarmFailed = { warm.warmFailed() }
        session.onSocketClosed = { warm.socketClosed() }
        return (session, warm)
    }
    private func ready(_ h: RenewalSockets, route: VoiceRoute = .openaiRealtime) {
        h.receive.last?(route == .openaiRealtime ? #"{"type":"session.updated"}"# : #"{"setupComplete":{}}"#)
    }

    func testTokenRetirementReplacesIdleSocketBeforeKeyPressForBothProviders() async {
        for route in [VoiceRoute.openaiRealtime, .geminiLive] {
            let clock = WarmClock(), h = RenewalSockets()
            let (session, warm) = fixture(clock, h, route: route)
            warm.userActive(); await settle(h, count: 1); ready(h, route: route)
            let staleDrop = h.drop[0]
            clock.time = 85; session.tick(); warm.tick()
            XCTAssertFalse(session.isReady)
            clock.time = 86; warm.tick(); await settle(h, count: 2); ready(h, route: route)
            XCTAssertTrue(session.isReady); XCTAssertEqual(warm.state, .warm)
            staleDrop(); XCTAssertTrue(session.isReady, "old generation cannot close replacement")
            XCTAssertFalse(session.isTurnActive)
            XCTAssertEqual(warm.lastActivity, 0, "automatic work is not user activity")
            XCTAssertEqual(warm.micOpenDuringPrewarm, 0)
            XCTAssertTrue(h.sockets.allSatisfy { !$0.types.contains("input_audio_buffer.append") })
            warm.close()
        }
    }
    func testExpiredTokenWithinActivityTTLReachesReadyWithoutPress() async {
        let clock = WarmClock(), h = RenewalSockets()
        let (session, warm) = fixture(clock, h)
        warm.userActive(); await settle(h, count: 1); ready(h)
        clock.time = 100; session.tick(); warm.tick()
        clock.time = 101; warm.tick(); await settle(h, count: 2); ready(h)
        XCTAssertTrue(session.isReady); XCTAssertEqual(warm.state, .warm)
        XCTAssertFalse(session.isTurnActive)
        warm.close()
    }
    func testExpiryAfterIdleTTLDoesNotReplaceEvenWhenSessionTicksFirst() async {
        let clock = WarmClock(), h = RenewalSockets()
        let (session, warm) = fixture(clock, h)
        warm.userActive(); await settle(h, count: 1); ready(h)
        clock.time = 121; session.tick(); warm.tick()
        clock.time = 130; warm.tick()
        XCTAssertEqual(h.sockets.count, 1); XCTAssertEqual(warm.state, .cold)
        XCTAssertFalse(session.isReady)
    }
    func testProviderClosuresAndSetupFailuresStopAfterTwoAutomaticAttempts() async {
        let clock = WarmClock(), h = RenewalSockets()
        let (session, warm) = fixture(clock, h)
        warm.userActive(); await settle(h, count: 1); ready(h)
        h.drop.last?()
        clock.time = 1; warm.tick(); await settle(h, count: 2)
        // This replacement fails during setup, before ready.
        h.drop.last?()
        clock.time = 2; warm.tick(); XCTAssertEqual(h.sockets.count, 2)
        clock.time = 3; warm.tick(); await settle(h, count: 3); ready(h)
        h.drop.last?()
        for t in 4...119 { clock.time = Double(t); warm.tick() }
        XCTAssertEqual(h.sockets.count, 3, "success does not refill the retry budget")
        XCTAssertEqual(warm.state, .cold)
        session.close()
    }
    func testNoProactiveRetirementDuringTurn() async {
        let clock = WarmClock(), h = RenewalSockets()
        let (session, warm) = fixture(clock, h)
        warm.userActive(); await settle(h, count: 1); ready(h)
        warm.turnBegan(); session.begin(operation: 1)
        clock.time = 85; session.tick(); warm.tick()
        XCTAssertTrue(session.isReady); XCTAssertTrue(session.isTurnActive)
        XCTAssertEqual(h.sockets.count, 1); XCTAssertEqual(warm.state, .inUse)
        warm.close()
    }
    func testLifecycleTeardownCancelsPendingRetryWhileCold() {
        for reason in [WarmEarsController.TeardownReason.sleep, .network, .closed] {
            let clock = WarmClock()
            var connects = 0
            let warm = WarmEarsController(microphone: nil, now: { clock.time },
                connect: { connects += 1 }, disconnect: { _ in })
            warm.userActive(); warm.connected(); warm.socketClosed()
            switch reason {
            case .sleep: warm.systemWillSleep()
            case .network: warm.networkLost()
            default: warm.close()
            }
            clock.time = 10; warm.tick(); warm.socketClosed(); warm.tick()
            XCTAssertEqual(connects, 1); XCTAssertEqual(warm.state, .cold)
        }
    }
    func testTokenFailuresAreBoundedAndActivityDoesNotRefillAutomaticBudget() {
        let clock = WarmClock()
        var connects = 0
        var warm: WarmEarsController!
        warm = WarmEarsController(microphone: nil, now: { clock.time },
            connect: { connects += 1; warm.warmFailed() }, disconnect: { _ in })
        warm.userActive()
        clock.time = 1; warm.tick()
        clock.time = 3; warm.tick()
        XCTAssertEqual(connects, 3)
        clock.time = 4; warm.userActive() // explicit activity may try, but does not refill auto budget
        clock.time = 10; warm.tick(); XCTAssertEqual(connects, 4)
        clock.time = 125; warm.tick(); warm.userActive()
        clock.time = 126; warm.tick(); XCTAssertEqual(connects, 6, "new idle-separated window refills budget")
    }
    func testRetryRechecksEligibilityAndNeverConnectsWithOpenMicrophone() {
        for micOpen in [false, true] {
            let clock = WarmClock(), mic = FakeMic()
            var eligible = true, connects = 0
            let warm = WarmEarsController(microphone: mic, now: { clock.time }, canReconnect: { eligible },
                connect: { connects += 1 }, disconnect: { _ in })
            warm.userActive(); warm.connected(); warm.socketClosed()
            if micOpen { mic.isOpen = true } else { eligible = false }
            clock.time = 1; warm.tick()
            XCTAssertEqual(connects, 1)
            warm.close()
        }
    }
}
