import XCTest
@testable import SoftmaxCore

final class LiveTranscriptTests: XCTestCase {
    func testListeningPartialReplacementAndReleaseHold() {
        var transcript = LiveTranscript()
        XCTAssertFalse(transcript.isVisible)
        transcript.begin(7)
        XCTAssertTrue(transcript.isVisible)
        XCTAssertEqual(transcript.caption, "Listening…")
        transcript.update("hello", operation: 7)
        transcript.update("hello bear", operation: 7)
        XCTAssertEqual(transcript.text, "hello bear")
        transcript.release()
        XCTAssertFalse(transcript.isListening)
        XCTAssertTrue(transcript.isVisible)
        transcript.update("late", operation: 7)
        XCTAssertEqual(transcript.text, "hello bear")
        transcript.clear()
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
    func testNoSpeechCancelAndReplacementFence() {
        var transcript = LiveTranscript()
        transcript.begin(1); transcript.release()
        XCTAssertFalse(transcript.isVisible)
        transcript.begin(2); transcript.update("old", operation: 2); transcript.clear()
        transcript.update("cancelled", operation: 2)
        XCTAssertEqual(transcript.text, "")
        transcript.begin(3); transcript.update("stale", operation: 2)
        XCTAssertEqual(transcript.caption, "Listening…")
        transcript.update(" \n ", operation: 3); transcript.release()
        XCTAssertFalse(transcript.isVisible)
    }
    func testPresentationMemoryIsBounded() {
        var transcript = LiveTranscript(); transcript.begin(1)
        transcript.update(String(repeating: "x", count: 3000), operation: 1)
        XCTAssertEqual(transcript.text.count, 2048)
    }
}
