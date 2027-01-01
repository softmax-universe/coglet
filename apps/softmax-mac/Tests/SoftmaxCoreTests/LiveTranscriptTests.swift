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
    func testShortPrePauseSegmentPreservedWhenPostPauseSegmentIsLonger() {
        var acc = SpeechSegmentAccumulator()
        acc.update("Hey Pebble")
        // Pause reset: new segment starts with a disjoint phrase that is longer than the first.
        acc.update("I")
        acc.update("I don't know why it took you long")
        XCTAssertEqual(acc.text, "Hey Pebble I don't know why it took you long")

        // Single-word, contraction, and first-word revisions stay in-place without false joins.
        var rev = SpeechSegmentAccumulator()
        rev.update("hey")
        rev.update("hi")
        XCTAssertEqual(rev.text, "hi")
        rev.reset()
        rev.update("it is fine")
        rev.update("it's fine")
        XCTAssertEqual(rev.text, "it's fine")
        rev.reset()
        rev.update("I am going to the store")
        rev.update("I'm going to the store")
        XCTAssertEqual(rev.text, "I'm going to the store")
        rev.reset()
        rev.update("Hey Pebble")
        rev.update("Hi Pebble")
        XCTAssertEqual(rev.text, "Hi Pebble")

        // Transient empty partial while listening must not wipe committed segments.
        var live = LiveTranscript(); live.begin(1)
        live.update("Hey Pebble", operation: 1)
        live.update("", operation: 1)
        live.update("I don't know why it took you long", operation: 1)
        XCTAssertEqual(live.text, "Hey Pebble I don't know why it took you long")

        // Prepended word (recognizer recovers missed lead word) does not duplicate.
        var prep = SpeechSegmentAccumulator()
        prep.update("a house")
        prep.update("build a house")
        XCTAssertEqual(prep.text, "build a house")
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
