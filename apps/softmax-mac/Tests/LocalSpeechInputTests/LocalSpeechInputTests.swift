import XCTest
import Speech
@testable import SoftmaxCore
#if SWIFT_PACKAGE
import SpeechCallbackFixture
#endif

/// Uses the real app source (the adjacent symlink), not a Swift closure imitation:
/// the imported legacy Objective-C block thunk is what trapped in the signed RC.
@MainActor final class LocalSpeechInputTests: XCTestCase {
    private func waitFor(_ predicate: () -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(3)
        while !predicate() {
            guard ContinuousClock.now < deadline else {
                XCTFail("Speech callback was not registered"); throw CancellationError()
            }
            try await Task.sleep(for: .milliseconds(5))
        }
    }
    private var utterance: Utterance { Utterance(operationID: 1, frames: [], startedAt: 0, endedAt: 1) }
    private func authorize(_ index: UInt, _ status: SFSpeechRecognizerAuthorizationStatus) async {
        await withCheckedContinuation { continuation in
            SpeechFixtureAuthorize(index, status) { @Sendable in continuation.resume() }
        }
    }
    private func recognize(_ index: UInt, _ text: String, final: Bool = true, failed: Bool = false) async {
        // Acknowledge actual background invocation/return, not just enqueueing.
        await withCheckedContinuation { continuation in
            SpeechFixtureRecognize(index, text, final, failed) { @Sendable in continuation.resume() }
        }
    }
    private func assertUnavailable(_ task: Task<String, any Error>, file: StaticString = #filePath, line: UInt = #line) async {
        do { _ = try await task.value; XCTFail("Unavailable speech must fail", file: file, line: line) }
        catch {
            XCTAssertEqual(error as? LocalSpeechInput.Failure, .unavailable, file: file, line: line)
            XCTAssertTrue(error.localizedDescription.contains("No audio was uploaded"), file: file, line: line)
        }
    }

    func testStreamingPartialsEndOnReleaseAndLateOnesAreDropped() async throws {
        SpeechFixtureInstall()
        let input = LocalSpeechInput(); defer { input.cancel() }
        var partials: [String] = []
        XCTAssertTrue(input.startStreaming(hints: ["quillfern"]) { partials.append($0) })
        XCTAssertEqual(SpeechFixtureHints(0), ["quillfern"])
        await recognize(0, "hello", final: false)
        try await waitFor { partials == ["hello"] }
        await recognize(0, "hello bear", final: false)
        try await waitFor { partials.last == "hello bear" }
        input.finishStreaming()
        XCTAssertEqual(SpeechFixtureCancellationCount(), 1)
        await recognize(0, "stale", final: false)
        for _ in 0..<10 { await Task.yield() }
        XCTAssertEqual(partials, ["hello", "hello bear"])
    }

    func testEndStreamingFlushesTrailingWordsBeforeClosing() async throws {
        SpeechFixtureInstall()
        let input = LocalSpeechInput(); defer { input.cancel() }
        var partials: [String] = []
        var finals: [String] = []
        XCTAssertTrue(input.startStreaming(hints: ["quillfern"], onPartial: { partials.append($0) }, onFinal: { finals.append($0) }))
        await recognize(0, "hello", final: false)
        try await waitFor { partials == ["hello"] }
        // Key released: endStreaming signals endAudio without cancelling the recognition task yet.
        input.endStreaming(grace: .seconds(2))
        XCTAssertEqual(SpeechFixtureCancellationCount(), 0)
        await recognize(0, "hello bear, complete words", final: true)
        try await waitFor { finals == ["hello bear, complete words"] }
        XCTAssertEqual(partials, ["hello", "hello bear, complete words"])
        // After final arrives, the stream tears down and fences any later callback.
        await recognize(0, "stale after final", final: false)
        for _ in 0..<10 { await Task.yield() }
        XCTAssertEqual(partials, ["hello", "hello bear, complete words"])
    }

    func testEndStreamingGraceTimeoutCancelsAndFencesLateCallbacks() async throws {
        SpeechFixtureInstall()
        let input = LocalSpeechInput(); defer { input.cancel() }
        var partials: [String] = []
        XCTAssertTrue(input.startStreaming { partials.append($0) })
        await recognize(0, "hello", final: false)
        try await waitFor { partials == ["hello"] }
        input.endStreaming(grace: .milliseconds(30))
        try await waitFor { SpeechFixtureCancellationCount() == 1 }
        await recognize(0, "late after grace", final: false)
        for _ in 0..<10 { await Task.yield() }
        XCTAssertEqual(partials, ["hello"])
    }

    func testStreamingErrorTearsDownAndFencesLaterCallbacks() async throws {
        SpeechFixtureInstall()
        let input = LocalSpeechInput(); defer { input.cancel() }
        var partials: [String] = []
        XCTAssertTrue(input.startStreaming { partials.append($0) })
        await recognize(0, "", final: false, failed: true)
        try await waitFor { SpeechFixtureCancellationCount() == 1 }
        await recognize(0, "after error", final: false)
        for _ in 0..<10 { await Task.yield() }
        XCTAssertEqual(partials, [])
    }

    func testCancelEndsTheStream() async throws {
        SpeechFixtureInstall()
        let input = LocalSpeechInput()
        var partials: [String] = []
        XCTAssertTrue(input.startStreaming { partials.append($0) })
        input.cancel()
        await recognize(0, "stale", final: false)
        for _ in 0..<10 { await Task.yield() }
        XCTAssertEqual(partials, [])
        XCTAssertEqual(SpeechFixtureCancellationCount(), 1)
    }

    func testDeniedAndRestrictedAreDistinctFromUnavailableWithoutRecognition() async throws {
        for status in [SFSpeechRecognizerAuthorizationStatus.denied, .restricted] {
            SpeechFixtureInstall()
            let input = LocalSpeechInput(); defer { input.cancel() }
            let task = Task { try await input.transcribe(utterance) }
            try await waitFor { SpeechFixtureAuthorizationCount() == 1 }
            await authorize(0, status)
            do { _ = try await task.value; XCTFail("Permission must fail") }
            catch { XCTAssertEqual(error as? LocalSpeechInput.Failure, .permissionDenied) }
            XCTAssertEqual(SpeechFixtureRecognitionCount(), 0)
        }
    }

    func testBackgroundAuthorizationAuthorizedAndRecognitionFinalComplete() async throws {
        SpeechFixtureInstall()
        _ = try XCTUnwrap(SFSpeechRecognizer(), "Native Speech test host must support its default locale")
        let input = LocalSpeechInput(); defer { input.cancel() }
        let task = Task { try await input.transcribe(utterance) }
        try await waitFor { SpeechFixtureAuthorizationCount() == 1 }
        await authorize(0, .authorized)
        try await waitFor { SpeechFixtureRecognitionCount() == 1 }
        await recognize(0, "local final")
        let text = try await task.value
        XCTAssertEqual(text, "local final")
        XCTAssertEqual(SpeechFixtureCancellationCount(), 1)
    }

    /// What the recognition request on this Mac was given as hints.
    private func hints(_ input: LocalSpeechInput) async throws -> [String] {
        SpeechFixtureInstall()
        defer { input.cancel() }
        let task = Task { try await input.transcribe(utterance) }
        try await waitFor { SpeechFixtureAuthorizationCount() == 1 }
        await authorize(0, .authorized)
        try await waitFor { SpeechFixtureRecognitionCount() == 1 }
        let hints = SpeechFixtureHints(0)
        await recognize(0, "done")
        _ = try await task.value
        return hints
    }

    func testProjectNamesReachTheLocalRequest() async throws {
        let given = try await hints(LocalSpeechInput { ["quillfern", "Marrow Tide"] })
        XCTAssertEqual(given, ["quillfern", "Marrow Tide"])
    }

    func testWithoutProjectNamesTheRequestIsUnchanged() async throws {
        let none = try await hints(LocalSpeechInput())
        XCTAssertEqual(none, [])
        let blank = try await hints(LocalSpeechInput { ["", "  "] })
        XCTAssertEqual(blank, [])
    }

    func testHintsAreLimitedInNumberAndLength() {
        let long = String(repeating: "x", count: SpeechHints.longestName + 1)
        let fits = String(repeating: "y", count: SpeechHints.longestName)
        XCTAssertEqual(SpeechHints.bounded([" quillfern ", "Quillfern", long, "a\nb", fits]), ["quillfern", fits])
        let many = (0..<SpeechHints.mostNames + 5).map { "invented-\($0)" }
        XCTAssertEqual(SpeechHints.bounded(many), Array(many.prefix(SpeechHints.mostNames)))
    }

    func testBackgroundRecognitionErrorFailsAndCancelsExactlyOnce() async throws {
        SpeechFixtureInstall()
        let input = LocalSpeechInput(); defer { input.cancel() }
        let task = Task { try await input.transcribe(utterance) }
        try await waitFor { SpeechFixtureAuthorizationCount() == 1 }
        await authorize(0, .authorized)
        try await waitFor { SpeechFixtureRecognitionCount() == 1 }
        await recognize(0, "partial", final: false, failed: true)
        await assertUnavailable(task)
        XCTAssertEqual(SpeechFixtureCancellationCount(), 1)
    }

    private var noSpeech: NSError { NSError(domain: "kAFAssistantErrorDomain", code: 1110) }

    func testNoSpeechIsAnEmptyTranscriptAndOtherErrorsStillThrow() throws {
        XCTAssertEqual(try LocalSpeechInput.outcome(of: noSpeech).get(), "")
        for other in [NSError(domain: "kAFAssistantErrorDomain", code: 1101), NSError(domain: "elsewhere", code: 1110)] {
            XCTAssertThrowsError(try LocalSpeechInput.outcome(of: other).get())
        }
    }

    func testBackgroundNoSpeechErrorCompletesWithEmptyText() async throws {
        SpeechFixtureInstall()
        let input = LocalSpeechInput(); defer { input.cancel() }
        let task = Task { try await input.transcribe(utterance) }
        try await waitFor { SpeechFixtureAuthorizationCount() == 1 }
        await authorize(0, .authorized)
        try await waitFor { SpeechFixtureRecognitionCount() == 1 }
        await withCheckedContinuation { continuation in
            SpeechFixtureFail(0, noSpeech) { @Sendable in continuation.resume() }
        }
        let text = try await task.value
        XCTAssertEqual(text, "")
        XCTAssertEqual(SpeechFixtureCancellationCount(), 1)
    }

    func testPreferredLanguageIsUsedWhenItIsRecognizedOnThisMac() {
        let local: Set = ["de-DE", "en-AU", "en-US"]
        for (languages, expected) in [(["de-DE", "en-US"], "de-DE"), (["en-AU"], "en-AU"), (["en-DE"], "en-US")] {
            XCTAssertEqual(LocalSpeechInput.recognitionLanguage(languages, onDevice: local.contains), expected)
        }
    }

    func testUnsupportedPreferredLanguageKeepsTheDefault() {
        for languages in [["fr-FR", "en-US"], ["tlh"], []] {
            XCTAssertNil(LocalSpeechInput.recognitionLanguage(languages) { $0 == "en-US" })
        }
    }

    func testBackgroundPartialIsNotDeliveredAsFinal() async throws {
        SpeechFixtureInstall()
        let input = LocalSpeechInput(); defer { input.cancel() }
        let task = Task { try await input.transcribe(utterance) }
        try await waitFor { SpeechFixtureAuthorizationCount() == 1 }
        await authorize(0, .authorized)
        try await waitFor { SpeechFixtureRecognitionCount() == 1 }
        await recognize(0, "partial", final: false)
        await recognize(0, "complete")
        let text = try await task.value
        XCTAssertEqual(text, "complete")
        XCTAssertEqual(SpeechFixtureCancellationCount(), 1)
    }

    func testTranscribePreservesEarlierSegmentAcrossPauseReset() async throws {
        SpeechFixtureInstall()
        let input = LocalSpeechInput(); defer { input.cancel() }
        let task = Task { try await input.transcribe(utterance) }
        try await waitFor { SpeechFixtureAuthorizationCount() == 1 }
        await authorize(0, .authorized)
        try await waitFor { SpeechFixtureRecognitionCount() == 1 }
        await recognize(0, "Hey Pebble", final: false)
        await recognize(0, "I don't know", final: false)
        await recognize(0, "I don't know why it took you long", final: true)
        let text = try await task.value
        XCTAssertEqual(text, "Hey Pebble I don't know why it took you long")
        XCTAssertEqual(SpeechFixtureCancellationCount(), 1)
    }

    func testCancelledAuthorizationCannotStartRecognitionForNewRevision() async throws {
        SpeechFixtureInstall()
        let input = LocalSpeechInput(); defer { input.cancel() }
        let old = Task { try await input.transcribe(utterance) }
        try await waitFor { SpeechFixtureAuthorizationCount() == 1 }
        input.cancel()
        let current = Task { try await input.transcribe(utterance) }
        try await waitFor { SpeechFixtureAuthorizationCount() == 2 }
        await authorize(0, .authorized)
        await assertUnavailable(old)
        XCTAssertEqual(SpeechFixtureRecognitionCount(), 0)
        await authorize(1, .authorized)
        try await waitFor { SpeechFixtureRecognitionCount() == 1 }
        await recognize(0, "current")
        let text = try await current.value
        XCTAssertEqual(text, "current")
    }

    func testCancelledRecognitionLateFinalAndErrorCannotFinishNewRevision() async throws {
        SpeechFixtureInstall()
        let input = LocalSpeechInput(); defer { input.cancel() }
        let old = Task { try await input.transcribe(utterance) }
        try await waitFor { SpeechFixtureAuthorizationCount() == 1 }
        await authorize(0, .authorized)
        try await waitFor { SpeechFixtureRecognitionCount() == 1 }
        input.cancel()
        await assertUnavailable(old)
        XCTAssertEqual(SpeechFixtureCancellationCount(), 1)
        let current = Task { try await input.transcribe(utterance) }
        try await waitFor { SpeechFixtureAuthorizationCount() == 2 }
        await authorize(1, .authorized)
        try await waitFor { SpeechFixtureRecognitionCount() == 2 }
        await recognize(0, "stale final")
        await recognize(0, "stale error", final: false, failed: true)
        await recognize(1, "current")
        let text = try await current.value
        XCTAssertEqual(text, "current")
        XCTAssertEqual(SpeechFixtureCancellationCount(), 2)
    }
}
