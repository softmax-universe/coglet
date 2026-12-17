import Foundation
import XCTest
@testable import SoftmaxCore

final class HubConversationLinkTests: XCTestCase {
    @MainActor func testPipeNegotiationCorrelatesRepliesAndCancelDiscardsLateOutput() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let helper = directory.appendingPathComponent("helper")
        let id = "12345678-1234-1234-1234-123456789abc"
        let script = """
        #!/bin/sh
        read -r key
        echo '{"state":"ready","device":"\(String(repeating: "a", count: 64))"}'
        read -r pairing
        echo '{"state":"connected","conversation_version":1}'
        read -r turn
        echo '{"type":"face_mood","turn_id":"old","name":"concerned","intensity":1000,"duration_ms":1000}'
        echo '{"type":"face_mood","turn_id":"\(id)","name":"happy","intensity":800,"duration_ms":1000}'
        echo '{"type":"speech_reply","turn_id":"\(id)","text":"reply","chunk":0,"final_chunk":true}'
        read -r cancel
        echo '{"type":"speech_reply","turn_id":"\(id)","text":"late","chunk":1,"final_chunk":true}'
        echo '{"state":"offline"}'
        read -r done
        """
        try Data(script.utf8).write(to: helper)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: helper.path)
        let link = ProcessHubLink(executable: helper)
        let ready = expectation(description: "ready"), connected = expectation(description: "connected")
        let mood = expectation(description: "mood"), speech = expectation(description: "speech"), offline = expectation(description: "offline")
        var speechCount = 0, failed = 0
        link.onConversation = { event in
            switch event {
            case .mood(let turn, let name, let intensity, let duration):
                XCTAssertEqual(turn, id); XCTAssertEqual(name, "happy"); XCTAssertEqual(intensity, 800); XCTAssertEqual(duration, 1000); mood.fulfill()
            case .speech(let turn, let text, let chunk, let final):
                speechCount += 1
                XCTAssertEqual(turn, id); XCTAssertEqual(text, "reply"); XCTAssertEqual(chunk, 0); XCTAssertTrue(final); speech.fulfill()
            case .failed: failed += 1
            }
        }
        try link.start(key: Data(repeating: 3, count: 32)) { event in
            switch event {
            case .ready: ready.fulfill()
            case .connected: connected.fulfill()
            case .offline: offline.fulfill()
            case .failed: break
            }
        }
        defer { link.stop() }
        await fulfillment(of: [ready], timeout: 3)
        try link.connect(HubPairing(name: "fixture", hub: String(repeating: "b", count: 64), addresses: ["127.0.0.1:1"]))
        await fulfillment(of: [connected], timeout: 3)
        XCTAssertTrue(link.conversationSupported)
        try link.conversationTurn(text: "hello", turnID: id, source: .voice)
        await fulfillment(of: [mood, speech], timeout: 3)
        try link.conversationCancel(turnID: id)
        await fulfillment(of: [offline], timeout: 3)
        XCTAssertEqual(speechCount, 1); XCTAssertEqual(failed, 0)
        XCTAssertFalse(link.conversationSupported)
        XCTAssertThrowsError(try link.conversationTurn(text: "offline", turnID: id, source: .text))
    }
}
