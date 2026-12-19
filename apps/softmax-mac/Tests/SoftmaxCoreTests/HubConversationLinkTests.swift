import Foundation
import XCTest
@testable import SoftmaxCore

final class HubConversationLinkTests: XCTestCase {
    @MainActor func testForegroundSnapshotReplaysBeforeConnectAfterHelperRestart() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let helper = directory.appendingPathComponent("helper")
        let trace = directory.appendingPathComponent("trace")
        let script = """
        #!/bin/sh
        read -r key
        echo '{"state":"ready","device":"\(String(repeating: "a", count: 64))"}'
        while IFS= read -r command; do
            printf '%s\\n' "$command" >> '\(trace.path)'
            case "$command" in
                *'"hub"'*) echo '{"state":"connected","conversation_version":3}' ;;
            esac
        done
        """
        try Data(script.utf8).write(to: helper)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: helper.path)
        let link = ProcessHubLink(executable: helper)
        defer { link.stop() }
        let snapshot = ForegroundSnapshot(seq: 42, appBundleID: "com.mojang.minecraft",
                                          appName: "Minecraft", executableName: "java")
        // Startup observation may precede helper readiness; still retain it.
        XCTAssertThrowsError(try link.foregroundChanged(snapshot))
        for generation in 0..<2 {
            let ready = expectation(description: "ready \(generation)")
            let connected = expectation(description: "connected \(generation)")
            try link.start(key: Data(repeating: 3, count: 32)) { event in
                switch event { case .ready: ready.fulfill(); case .connected: connected.fulfill(); default: break }
            }
            await fulfillment(of: [ready], timeout: 3)
            try link.connect(HubPairing(name: "fixture", hub: String(repeating: "b", count: 64), addresses: ["127.0.0.1:1"]))
            await fulfillment(of: [connected], timeout: 3)
            link.stop()
        }
        let commands = try String(contentsOf: trace, encoding: .utf8).split(separator: "\n").map {
            try JSONSerialization.jsonObject(with: Data($0.utf8)) as! [String: Any]
        }
        XCTAssertEqual(commands.count, 4)
        guard commands.count == 4 else { return }
        for index in [0, 2] {
            XCTAssertEqual(commands[index]["type"] as? String, "foreground_changed")
            XCTAssertEqual(commands[index]["seq"] as? Int, 42)
            XCTAssertNotNil(commands[index + 1]["hub"], "snapshot must precede every generation's connect")
        }
    }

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
            default: break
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

    @MainActor func testV2ProactiveAudioAdoptsTurnDecodesPCMAndRetiresOnTurnDone() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let helper = directory.appendingPathComponent("helper")
        let id = "87654321-4321-4321-4321-cba987654321"
        // 4 bytes of s16le PCM: 0x0000, 0x4000 -> "AAAAQA=="
        let script = """
        #!/bin/sh
        read -r key
        echo '{"state":"ready","device":"\(String(repeating: "a", count: 64))"}'
        read -r pairing
        echo '{"state":"connected","conversation_version":2}'
        echo '{"type":"speech_audio","turn_id":"\(id)","chunk":0,"seq":0,"pcm":"AAAAQA==","final_audio":false,"final_chunk":false}'
        echo '{"type":"speech_audio","turn_id":"\(id)","chunk":0,"seq":1,"pcm":"","final_audio":true,"final_chunk":true}'
        echo '{"type":"speech_audio","turn_id":"\(id)","chunk":0,"seq":2,"pcm":"AAAAQA==","final_audio":true,"final_chunk":true}'
        echo '{"type":"turn_done","turn_id":"\(id)"}'
        read -r done
        """
        try Data(script.utf8).write(to: helper)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: helper.path)
        let link = ProcessHubLink(executable: helper)
        let ready = expectation(description: "ready"), connected = expectation(description: "connected")
        let second = expectation(description: "second frame")
        var seqs: [UInt64] = [], samples: [Float] = [], failed = 0
        link.onConversation = { event in
            switch event {
            case .audio(let turn, _, let seq, let frames, _, _):
                XCTAssertEqual(turn, id); seqs.append(seq)
                if seq == 0 { samples = frames.flatMap { $0.samples } }
                if seq == 1 { second.fulfill() }
            case .failed: failed += 1
            default: break
            }
        }
        try link.start(key: Data(repeating: 3, count: 32)) { event in
            switch event { case .ready: ready.fulfill(); case .connected: connected.fulfill(); default: break }
        }
        defer { link.stop() }
        await fulfillment(of: [ready], timeout: 3)
        try link.connect(HubPairing(name: "fixture", hub: String(repeating: "b", count: 64), addresses: ["127.0.0.1:1"]))
        await fulfillment(of: [connected, second], timeout: 3)
        try await Task.sleep(for: .milliseconds(200))
        XCTAssertEqual(seqs, [0, 1], "terminal frame retires the proactive turn; later frames are ignored")
        XCTAssertEqual(samples, [0, 0.5]); XCTAssertEqual(failed, 0)
    }
}
