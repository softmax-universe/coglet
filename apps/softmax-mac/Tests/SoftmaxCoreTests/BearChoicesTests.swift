import XCTest
import FaceMac
@testable import SoftmaxCore

@MainActor private final class BearKeys: PushToTalkKeySource {
    var onEvent: ((PushToTalkKeyEvent) -> Void)?
    func start() -> Bool { true }
    func stop() {}
}
@MainActor private final class BearCapture: AudioCapture {
    let frames = AsyncStream<PCMFrame> { $0.finish() }
    var inputLevel: Float { 0 }
    func start() throws {}
    func stop() -> [PCMFrame] { [] }
}

final class BearChoicesTests: XCTestCase {
    func testCatalogHasTodaysBearAndTheTenNewOnes() {
        XCTAssertEqual(BearCatalog.bears.map(\.id), ["classic", "biscuit", "mochi", "purl", "pebble", "pop",
                                                     "nimbus", "bramble", "cocoa", "fig", "luna"])
        XCTAssertEqual(BearCatalog.schemes.map(\.id), ["original", "tuxedo", "panda", "cocoa", "blossom",
                                                       "mint", "midnight", "sunshine"])
    }

    func testSavedChoicesAreIndependentAndUnknownIdsFallBackWithoutBeingErased() throws {
        let suite = "BearChoicesTests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let preferences = BearPreferences(defaults: defaults)
        XCTAssertNil(preferences.bear); XCTAssertNil(preferences.scheme)
        preferences.bear = "bramble"
        XCTAssertNil(preferences.scheme)
        preferences.scheme = "panda"
        let reopened = BearPreferences(defaults: defaults)
        XCTAssertEqual(reopened.bear, "bramble"); XCTAssertEqual(reopened.scheme, "panda")

        func bear(_ saved: String?, _ offered: [BearChoice]) -> String {
            BearPreferences.resolve(saved, offered: offered, fallback: BearCatalog.classic.id)
        }
        XCTAssertEqual(bear(reopened.bear, BearCatalog.bears), "bramble")
        XCTAssertEqual(bear(reopened.bear, [BearCatalog.classic]), "classic")
        XCTAssertEqual(bear(nil, BearCatalog.bears), "classic")
        XCTAssertEqual(bear("grizzly", BearCatalog.bears), "classic")
        XCTAssertEqual(BearPreferences.resolve("plaid", offered: BearCatalog.schemes,
                                               fallback: BearCatalog.defaultScheme), "original")
        XCTAssertEqual(reopened.bear, "bramble", "reading never rewrites the saved choice")
    }

    func testEveryStateAndExpressionHasABehaviourAndUnknownNamesPlayANearOne() {
        let states: [FaceState] = [.idle, .listening(level: 0), .thinking, .speaking(level: 0)]
        let names = states.map { $0.label.lowercased() } + ["happy", "sad", "listening", "thinking", "speaking", "disconnected"]
        let available: Set = ["idle", "listening", "thinking", "speaking", "happy", "concerned"]
        for name in names { XCTAssertTrue(available.contains(BearBehaviour.resolve(name, available: available)), name) }
        XCTAssertEqual(BearBehaviour.resolve("sad", available: available), "concerned")
        XCTAssertEqual(BearBehaviour.resolve("disconnected", available: available), "concerned")
        XCTAssertEqual(BearBehaviour.resolve("Excited_Wiggle", available: available), "happy")
        XCTAssertEqual(BearBehaviour.resolve("backflip", available: available), "idle")
        XCTAssertEqual(BearBehaviour.resolve("backflip", available: available.union(["backflip"])), "backflip")
        XCTAssertEqual(BearBehaviour.resolve("happy", available: []), "idle")
        XCTAssertEqual(FaceExpression.nearest("very-worried"), .concerned)
        XCTAssertEqual(FaceExpression.nearest(""), .neutral)
        for expression in FaceExpression.allCases {
            XCTAssertEqual(FaceExpression.nearest(expression.rawValue), expression)
        }
    }

    @MainActor func testGestureReturnsToMoodWithoutChangingSpeech() throws {
        var time = 0.0
        let driver = LocalFaceDriver(now: { time })
        driver.setState(.speaking(level: 0.8))
        try driver.setExpression("love", intensity: 700, durationMS: 10000)
        XCTAssertEqual(driver.behaviour, "love")
        try driver.setExpression("nod", intensity: 1000, durationMS: 5000)
        XCTAssertEqual(driver.behaviour, "nod")
        time = 1.21; driver.tick()
        XCTAssertEqual(driver.behaviour, "love")
        XCTAssertEqual(driver.intensity, 0.7)
        XCTAssertEqual(driver.state, .speaking(level: 0.8))
        time = 10; driver.tick()
        XCTAssertEqual(driver.behaviour, "neutral")
    }

    @MainActor func testMoodReplacementAndExpiryUnderGesture() throws {
        var time = 0.0
        let driver = LocalFaceDriver(now: { time })
        try driver.setExpression("happy", intensity: 500, durationMS: 100)
        try driver.setExpression("wave", intensity: 1000, durationMS: 60000)
        time = 0.2; driver.tick()
        XCTAssertEqual(driver.behaviour, "wave")
        try driver.setExpression("shy", intensity: 600, durationMS: 5000)
        XCTAssertEqual(driver.behaviour, "wave")
        time = 2.81; driver.tick()
        XCTAssertEqual(driver.behaviour, "shy")
        XCTAssertEqual(driver.intensity, 0.6)
        driver.reset()
        XCTAssertEqual(driver.behaviour, "neutral")
    }

    @MainActor func testAnUnknownMoodShowsANearFaceAndTheReplyKeepsPlaying() throws {
        let ptt = PushToTalk(keys: BearKeys(), audio: BearCapture())
        let synth = BridgeTestSynthesis(), device = BridgeTestDevice(), driver = LocalFaceDriver()
        let player = RuntimeSpeechPlayback(session: FacePlaybackSession(ptt: ptt, speech: FaceSpeechSink(device: device)), synthesis: synth)
        let conversation = HubConversationPlayback(speech: player, driver: driver)
        var failures = 0; conversation.onFailure = { failures += 1 }
        conversation.begin("one")
        conversation.receive(.speech(turn: "one", text: "hello", chunk: 0, final: true))
        conversation.receive(.mood(turn: "one", name: "excited", intensity: 800, durationMS: 1000))
        XCTAssertEqual(driver.expression, .happy)
        conversation.receive(.mood(turn: "one", name: "backflip", intensity: 800, durationMS: 1000))
        XCTAssertEqual(driver.expression, .neutral)
        XCTAssertEqual(failures, 0); XCTAssertEqual(conversation.turn, "one")
        synth.completions[0](.success([PCMFrame(samples: [0.1], sampleRate: 16000, timestamp: 0)]))
        XCTAssertEqual(device.scheduled, 1)
        device.renderedFrames = 1; device.callbacks[0]()
        XCTAssertNil(conversation.turn)
        XCTAssertEqual(failures, 0)
        conversation.stop()
    }
}
