import XCTest
@testable import SoftmaxCore

final class LiveTranscriptTests: XCTestCase {
    func testListeningPartialReplacementPostReleaseCompletionAndFence() {
        var transcript = LiveTranscript()
        XCTAssertFalse(transcript.isVisible)
        transcript.begin(7)
        XCTAssertTrue(transcript.isVisible)
        XCTAssertEqual(transcript.caption, "…")
        transcript.update("hello", operation: 7)
        transcript.update("hello bear", operation: 7)
        XCTAssertEqual(transcript.text, "hello bear")
        transcript.release()
        XCTAssertFalse(transcript.isListening)
        XCTAssertFalse(transcript.isCompleted)
        XCTAssertTrue(transcript.isVisible)
        // Trailing words arriving after key release still complete the sentence.
        transcript.update("hello bear, check my calendar", operation: 7)
        XCTAssertEqual(transcript.text, "hello bear, check my calendar")
        // Empty post-release partial does not wipe already-heard words.
        transcript.update("  ", operation: 7)
        XCTAssertEqual(transcript.text, "hello bear, check my calendar")
        // Authoritative final transcript completes and fences later stale partials.
        transcript.complete("Hello Bear, check my calendar.", operation: 7)
        XCTAssertTrue(transcript.isCompleted)
        XCTAssertTrue(transcript.isVisible)
        XCTAssertEqual(transcript.text, "Hello Bear, check my calendar.")
        transcript.update("late stale partial", operation: 7)
        XCTAssertEqual(transcript.text, "Hello Bear, check my calendar.")
        // Operation-fenced clear ignores mismatched operations and clears matching ones.
        transcript.clear(operation: 6)
        XCTAssertTrue(transcript.isVisible)
        transcript.clear(operation: 7)
        XCTAssertFalse(transcript.isVisible)
    }
    func testEmptyReleaseStaysVisibleUntilCompletionOrSilence() {
        var transcript = LiveTranscript()
        transcript.begin(1)
        transcript.release()
        XCTAssertFalse(transcript.isListening)
        XCTAssertTrue(transcript.isVisible)
        XCTAssertEqual(transcript.caption, "…")
        transcript.complete("short phrase", operation: 1)
        XCTAssertEqual(transcript.text, "short phrase")
        XCTAssertTrue(transcript.isVisible)

        transcript.begin(2)
        transcript.release()
        XCTAssertTrue(transcript.isVisible)
        transcript.complete(" \n ", operation: 2)
        XCTAssertFalse(transcript.isVisible)
    }
    func testLaggingProviderDoesNotHoldBackLocalWords() {
        var transcript = LiveTranscript(); transcript.begin(1)
        transcript.update("hello", operation: 1, fromProvider: true)
        transcript.update("hello bear", operation: 1)
        XCTAssertEqual(transcript.text, "hello bear")
        transcript.update("hello bear, please", operation: 1, fromProvider: true)
        XCTAssertEqual(transcript.text, "hello bear, please")
    }
    func testCancelAndReplacementFence() {
        var transcript = LiveTranscript()
        transcript.begin(2); transcript.update("old", operation: 2); transcript.clear()
        transcript.update("cancelled", operation: 2)
        XCTAssertEqual(transcript.text, "")
        transcript.begin(3); transcript.update("stale", operation: 2)
        XCTAssertEqual(transcript.caption, "…")
        transcript.complete("stale final", operation: 2)
        XCTAssertEqual(transcript.caption, "…")
    }
    func testPresentationMemoryIsBounded() {
        var transcript = LiveTranscript(); transcript.begin(1)
        transcript.update(String(repeating: "x", count: 3000), operation: 1)
        XCTAssertEqual(transcript.text.count, 2048)
    }
    func testLongDictationPreservesPreviousTextAcrossRecognizerReset() {
        var transcript = LiveTranscript(); transcript.begin(1)
        transcript.update("I want tall ceilings and a wraparound porch on the second floor", operation: 1)
        // On-device recognizer resets after a mid-sentence pause to only the new segment.
        transcript.update("also add glass", operation: 1)
        XCTAssertEqual(transcript.text, "I want tall ceilings and a wraparound porch on the second floor also add glass")
        transcript.update("also add glass windows", operation: 1)
        XCTAssertEqual(transcript.text, "I want tall ceilings and a wraparound porch on the second floor also add glass windows")
    }
    func testRealtimeCompletionPreservesLongerLocalWords() {
        var transcript = LiveTranscript(); transcript.begin(1)
        transcript.update("hello bear, check my calendar", operation: 1)
        transcript.release()
        // Realtime provider `.end` arriving with empty or shorter text must not wipe/truncate local words.
        transcript.complete("", operation: 1, preferLongerExisting: true)
        XCTAssertTrue(transcript.isVisible)
        XCTAssertTrue(transcript.isCompleted)
        XCTAssertEqual(transcript.text, "hello bear, check my calendar")

        transcript.begin(2)
        transcript.update("hello bear, check my calendar", operation: 2)
        transcript.release()
        transcript.complete("hello", operation: 2, preferLongerExisting: true)
        XCTAssertEqual(transcript.text, "hello bear, check my calendar")
    }
}
