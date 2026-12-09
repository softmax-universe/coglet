import XCTest
import FaceMac
@testable import SoftmaxCore

private struct NativeTestTokens: RealtimeTokenSource {
    func mint(route: VoiceRoute) async throws -> EphemeralRealtimeToken {
        try RealtimeTokenReceipt.decode(["route": route.rawValue, "token": "test-only", "model": "test-model",
            "expires_at": Int(Date().addingTimeInterval(60).timeIntervalSince1970),
            "url": route == .openaiRealtime ? "wss://api.openai.com/v1/realtime?model=test-model"
                : "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1alpha.GenerativeService.BidiGenerateContentConstrained"], route: route)
    }
}
@MainActor private final class TestNativeMedia: RealtimeNativeMedia {
    var commands: [RealtimeNativeCommand] = []
    var retired = 0
    func enqueue(_ command: RealtimeNativeCommand) { commands.append(command) }
    func retire() { retired += 1 }
}

final class NativeRealtimeMediaTests: XCTestCase, @unchecked Sendable {
    func testNativeReceiptMatchesFixedOriginalProviderAndModel() async throws {
        for route in [VoiceRoute.openaiRealtime, .geminiLive] {
            let token = try await NativeTestTokens().mint(route: route)
            XCTAssertNotNil(token.url)
            XCTAssertTrue(RealtimeNativeEndpoint.accepts(token))
            for url in [nil, "wss://other.example/v1/realtime", "wss://api.openai.com/v1/realtime?model=wrong",
                        "wss://api.openai.com/v1/realtime?model=test-model&model=test-model"] as [String?] {
                let wrong = EphemeralRealtimeToken(route: route, token: token.token, expiresAt: token.expiresAt,
                    model: token.model, url: url)
                XCTAssertFalse(RealtimeNativeEndpoint.accepts(wrong))
            }
        }
    }

    @MainActor func testStartupPrecedesFirstObservationAndNoFoundationSocketOrResultWriter() async {
        let manager = RealtimeSessionManager(preferred: .openaiRealtime, tokens: NativeTestTokens())
        var sockets = 0, events: [SpeechSessionEvent] = []
        let session = RealtimeVoiceSession(manager: manager, sockets: { _, _, _ in
            sockets += 1; fatalError("native mode must not construct a Foundation socket")
        })
        session.requiresSessionAdmission = true
        let media = TestNativeMedia(), entered = expectation(description: "factory")
        var release: CheckedContinuation<Void, Never>?
        session.selectNativeMedia(retire: {}) { token, _ in
            XCTAssertTrue(RealtimeNativeEndpoint.accepts(token))
            entered.fulfill()
            await withCheckedContinuation { release = $0 }
            return media
        }
        session.onEvent = { events.append($0) }
        session.warm() // selection does not preconnect without a real PTT turn
        XCTAssertEqual(sockets, 0)
        session.begin(operation: 1)
        await fulfillment(of: [entered], timeout: 2)
        XCTAssertTrue(events.isEmpty)
        release?.resume()
        for _ in 0..<100 where events.isEmpty { await Task.yield() }
        XCTAssertEqual(events.count, 1)
        XCTAssertEqual(events.first?.kind, "speech.start")
        XCTAssertEqual(sockets, 0)
        guard case .setup? = media.commands.first else { return XCTFail("closed setup required") }
        session.receiveNative("{\"type\":\"session.updated\"}")
        var admitted = false
        session.openSpeechSession(id: "session", route: VoiceRoute.openaiRealtime.rawValue) { admitted = $0 }
        XCTAssertTrue(admitted)
        session.liveFrame(.init(samples: [0.1, 0.2], sampleRate: 24000, timestamp: 0), operation: 1)
        XCTAssertTrue(media.commands.contains(.begin))
        XCTAssertTrue(media.commands.contains { if case .audio = $0 { return true }; return false })
        XCTAssertFalse(session.workResult(call: "untrusted", status: "succeeded", value: [:]))
        XCTAssertFalse(session.toolResult(call: "untrusted", status: "started"))
        session.close()
        XCTAssertEqual(media.retired, 1)
    }

    @MainActor func testLateStartupCannotPublishAfterClose() async {
        let session = RealtimeVoiceSession(manager: .init(preferred: .openaiRealtime, tokens: NativeTestTokens()))
        let media = TestNativeMedia(), entered = expectation(description: "held")
        var release: CheckedContinuation<Void, Never>?
        var fences = 0
        session.selectNativeMedia(retire: { fences += 1 }) { _, _ in
            entered.fulfill(); await withCheckedContinuation { release = $0 }; return media
        }
        session.begin(operation: 1)
        await fulfillment(of: [entered], timeout: 2)
        session.close()
        XCTAssertEqual(fences, 1) // pending owner fenced synchronously, BEFORE startup returns
        release?.resume()
        for _ in 0..<100 where media.retired == 0 { await Task.yield() }
        XCTAssertEqual(media.retired, 1); XCTAssertTrue(media.commands.isEmpty)
    }

    @MainActor func testLateStartupFailureDoesNotCloseSuccessorSelection() async {
        let session = RealtimeVoiceSession(manager: .init(preferred: .openaiRealtime, tokens: NativeTestTokens()))
        let entered = expectation(description: "old startup"), resumed = expectation(description: "old failure")
        var release: CheckedContinuation<Void, Never>?
        session.selectNativeMedia(retire: {}) { token, _ in
            XCTAssertTrue(RealtimeNativeEndpoint.accepts(token))
            entered.fulfill(); await withCheckedContinuation { release = $0 }
            resumed.fulfill(); throw URLError(.cancelled)
        }
        session.begin(operation: 1)
        await fulfillment(of: [entered], timeout: 2)
        session.close()
        let media = TestNativeMedia(), started = expectation(description: "new startup")
        session.onEvent = { _ in started.fulfill() }
        session.selectNativeMedia(retire: {}) { _, _ in media }
        session.begin(operation: 2)
        await fulfillment(of: [started], timeout: 2)
        let generation = session.incarnation
        release?.resume(); await fulfillment(of: [resumed], timeout: 2)
        for _ in 0..<100 { await Task.yield() }
        XCTAssertEqual(session.incarnation, generation)
        XCTAssertTrue(session.isTurnActive); XCTAssertEqual(media.retired, 0)
        session.close()
    }

    @MainActor func testStaleSelectionLeaseCannotRetireSuccessor() {
        var epoch = 1, fences = 0, sent = 0
        let old = RealtimeNativeMediaLease(current: { epoch == 1 }, send: { _ in sent += 1 }, fence: { fences += 1 })
        old.enqueue(.begin); XCTAssertEqual(sent, 1)
        epoch = 2
        old.retire(); old.enqueue(.commit)
        XCTAssertEqual(fences, 0); XCTAssertEqual(sent, 1)
        let current = RealtimeNativeMediaLease(current: { epoch == 2 }, send: { _ in sent += 1 }, fence: { fences += 1 })
        current.retire(); current.retire(); current.enqueue(.begin)
        XCTAssertEqual(fences, 1); XCTAssertEqual(sent, 1)
    }

    @MainActor func testFIFOOrderBoundsAndRetirementWhileHandlerHeld() async throws {
        var fences = 0, seen: [Int] = []
        let lane = NativeRealtimeFIFO<Int>(maximumCount: 2, maximumBytes: 4) { fences += 1 }
        XCTAssertTrue(lane.append(1, bytes: 2)); XCTAssertTrue(lane.append(2, bytes: 2))
        let entered = expectation(description: "held"), done = expectation(description: "finished")
        var release: CheckedContinuation<Void, Never>?
        Task { @MainActor in
            try await lane.drain { value in
                seen.append(value); entered.fulfill()
                await withCheckedContinuation { release = $0 }
            }
            done.fulfill()
        }
        await fulfillment(of: [entered], timeout: 2)
        XCTAssertFalse(lane.append(3, bytes: 1)) // in-flight counts, no unbounded chain
        XCTAssertEqual(fences, 1); XCTAssertTrue(lane.retired)
        release?.resume(); await fulfillment(of: [done], timeout: 2)
        XCTAssertEqual(seen, [1]); XCTAssertFalse(lane.append(4, bytes: 0))
        lane.retire(); XCTAssertEqual(fences, 1)
        let ordered = NativeRealtimeFIFO<Int>(fence: {})
        for n in 0..<5 { XCTAssertTrue(ordered.append(n, bytes: 1)) }
        var order: [Int] = []
        try await ordered.drain { order.append($0) }
        XCTAssertEqual(order, [0, 1, 2, 3, 4]); XCTAssertTrue(ordered.isEmpty)
    }

    @MainActor func testBrowserOnlyNormalizersRecognizeExactOriginalCallTrigger() {
        let openai = OpenAIRealtimeTransport(session: "s", browserOnly: true)
        func message(_ name: String, id: String) -> String {
            let object: [String: Any] = ["type": "response.function_call_arguments.done", "call_id": id,
                "name": name, "arguments": "{\"app\":\"browser\",\"request\":\"open https://example.com/\"}"]
            return String(decoding: try! JSONSerialization.data(withJSONObject: object), as: UTF8.self)
        }
        XCTAssertTrue(openai.receive(message("do", id: "wrong")).events.isEmpty)
        XCTAssertEqual(openai.receive(message("face.do", id: "original")).events.count, 1)
        XCTAssertTrue(openai.receive(message("face.do", id: "original")).events.isEmpty)
        let ordinary = OpenAIRealtimeTransport(session: "s")
        XCTAssertTrue(ordinary.receive(message("face.do", id: "original")).events.isEmpty)
        let gemini = GeminiLiveTransport(session: "s", browserOnly: true)
        let text = "{\"toolCall\":{\"functionCalls\":[{\"id\":\"original\",\"name\":\"face.do\",\"args\":{\"app\":\"browser\",\"request\":\"open https://example.com/\"}}]}}"
        XCTAssertEqual(gemini.receive(text).events.count, 1)
        XCTAssertTrue(gemini.receive(text).events.isEmpty)
    }
}
