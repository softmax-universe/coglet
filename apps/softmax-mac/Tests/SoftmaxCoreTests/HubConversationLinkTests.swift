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

    @MainActor func testRichMoodVersionAndLegacyRouterStaySupported() async throws {
        for version in [1, 7, 9, 10] {
            let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
            defer { try? FileManager.default.removeItem(at: directory) }
            let helper = try replayHelper("{\"state\":\"connected\",\"conversation_version\":\(version)}\n", in: directory)
            let link = ProcessHubLink(executable: helper)
            defer { link.stop() }
            let connected = expectation(description: "version \(version)")
            try link.start(key: Data(repeating: 3, count: 32)) { event in
                if case .connected = event { connected.fulfill() }
            }
            await fulfillment(of: [connected], timeout: 3)
            XCTAssertTrue(link.conversationSupported)
            XCTAssertEqual(link.conversationImagesSupported, version >= 7)
        }
    }

    @MainActor func testV10DeliversPlaceSnapshotWithUnreadItems() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let output = """
        {"state":"connected","conversation_version":10}
        {"type":"place_presence","revision":42,"places":[],"pending_updates":[{"domain":"minecraft","badge":{"symbol":"M","label":"Minecraft"},"count":1,"items":[{"id":"a","text":"Iron smelted"}]}]}

        """
        let helper = try replayHelper(output, in: directory)
        let link = ProcessHubLink(executable: helper)
        defer { link.stop() }
        let received = expectation(description: "v10 place snapshot and unread items")
        link.onConversation = { event in
            guard case .placePresence(let places, let pending) = event else { return }
            XCTAssertTrue(places.isEmpty)
            XCTAssertEqual(pending.first?.domain, "minecraft")
            XCTAssertEqual(pending.first?.count, 1)
            XCTAssertEqual(pending.first?.items.first?.text, "Iron smelted")
            received.fulfill()
        }
        try link.start(key: Data(repeating: 3, count: 32)) { _ in }
        await fulfillment(of: [received], timeout: 3)
    }

    @MainActor func testV10ForwardedProgressDoesNotFailActiveReply() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let helper = directory.appendingPathComponent("helper")
        let id = "12345678-1234-1234-1234-123456789abc"
        let script = """
        #!/bin/sh
        read -r key
        echo '{"state":"connected","conversation_version":10}'
        read -r turn
        echo '{"type":"turn_progress","turn_id":"\(id)","step":"searching"}'
        echo '{"type":"face_mood","turn_id":"\(id)","name":"happy","intensity":800,"duration_ms":3000}'
        echo '{"type":"speech_reply","turn_id":"\(id)","text":"Hello","chunk":0,"final_chunk":false}'
        echo '{"type":"turn_progress","turn_id":"\(id)","step":"searching"}'
        echo '{"type":"speech_audio","turn_id":"\(id)","chunk":0,"seq":0,"pcm":"AAA=","final_audio":true,"final_chunk":false}'
        echo '{"type":"turn_done","turn_id":"\(id)"}'
        read -r done
        """
        try Data(script.utf8).write(to: helper)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: helper.path)
        let link = ProcessHubLink(executable: helper)
        defer { link.stop() }
        let connected = expectation(description: "v10 connected")
        let done = expectation(description: "reply completes after progress")
        var kinds: [String] = [], failures = 0
        link.onConversation = { event in
            switch event {
            case .mood: kinds.append("mood")
            case .speech: kinds.append("speech")
            case .audio: kinds.append("audio")
            case .turnDone: kinds.append("done"); done.fulfill()
            case .failed: failures += 1
            default: break
            }
        }
        try link.start(key: Data(repeating: 3, count: 32)) { event in
            if case .connected = event { connected.fulfill() }
            if case .failed = event { failures += 1 }
            if case .offline = event { failures += 1 }
        }
        await fulfillment(of: [connected], timeout: 3)
        try link.conversationTurn(text: "Hello", turnID: id, source: .text)
        await fulfillment(of: [done], timeout: 3)
        XCTAssertEqual(kinds, ["mood", "speech", "audio", "done"])
        XCTAssertEqual(failures, 0)
        XCTAssertTrue(link.conversationSupported)
    }

    /// A presence line of exactly `bytes` bytes, padded with JSON whitespace.
    private func presenceLine(revision: Int, bytes: Int? = nil) -> String {
        let head = "{\"type\":\"presence_update\",\"revision\":\(revision),\"active_app\":\"fixture\""
        let padding = bytes.map { String(repeating: " ", count: $0 - head.utf8.count - 1) } ?? ""
        return head + padding + "}"
    }

    /// A helper that writes `output` after ready and then stays alive.
    private func replayHelper(_ output: String, in directory: URL) throws -> URL {
        let helper = directory.appendingPathComponent("helper")
        let payload = directory.appendingPathComponent("payload")
        try Data(output.utf8).write(to: payload)
        let script = """
        #!/bin/sh
        read -r key
        echo '{"state":"ready","device":"\(String(repeating: "a", count: 64))"}'
        cat '\(payload.path)'
        read -r done
        """
        try Data(script.utf8).write(to: helper)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: helper.path)
        return helper
    }

    @MainActor func testV9PlaceSnapshotsArriveWithoutAnActiveTurn() async throws {
        try await placeSnapshotsArrive(version: 9)
        try await placeSnapshotsArrive(version: 10)
    }

    @MainActor private func placeSnapshotsArrive(version: Int) async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let place: [String: Any] = ["id": "https://example.com", "name": "Example", "device": String(repeating: "a", count: 64),
                                  "attribution": "inferred", "icon": NSNull(), "coglets": [], "in_front": true]
        let object: [String: Any] = ["type": "place_presence", "revision": 1, "places": [place], "pending_updates": []]
        let json = String(decoding: try JSONSerialization.data(withJSONObject: object), as: UTF8.self)
        let padded = json + String(repeating: " ", count: 20_000)
        let helper = try replayHelper("{\"state\":\"connected\",\"conversation_version\":\(version)}\n" + padded + "\n" + json + "\n", in: directory)
        let link = ProcessHubLink(executable: helper)
        defer { link.stop() }
        let received = expectation(description: "two snapshots with the same revision")
        received.expectedFulfillmentCount = 2
        link.onConversation = { event in
            guard case .placePresence(let places, let pending) = event else { return }
            XCTAssertEqual(places.first?.displayName, "Example (example.com)")
            XCTAssertTrue(pending.isEmpty)
            received.fulfill()
        }
        try link.start(key: Data(repeating: 3, count: 32)) { _ in }
        await fulfillment(of: [received], timeout: 3)
        XCTAssertTrue(link.conversationSupported)
    }

    @MainActor func testLongestLineFollowedByMoreLinesIsDelivered() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let long = presenceLine(revision: 1, bytes: 16384)
        XCTAssertEqual(long.utf8.count, 16384)
        let helper = try replayHelper([
            "{\"state\":\"connected\",\"conversation_version\":3}",
            long, presenceLine(revision: 2), presenceLine(revision: 3),
        ].joined(separator: "\n") + "\n", in: directory)
        let link = ProcessHubLink(executable: helper)
        defer { link.stop() }
        let last = expectation(description: "last presence")
        var revisions: [UInt64] = [], failed = 0
        link.onConversation = { event in
            guard case .presenceUpdate(let revision, _, _, _) = event else { return }
            revisions.append(revision)
            if revision == 3 { last.fulfill() }
        }
        try link.start(key: Data(repeating: 3, count: 32)) { event in
            if case .failed = event { failed += 1 }
        }
        await fulfillment(of: [last], timeout: 3)
        XCTAssertEqual(revisions, [1, 2, 3])
        XCTAssertEqual(failed, 0)
    }

    @MainActor func testOversizedOrUnterminatedLineFails() async throws {
        let oversized = presenceLine(revision: 1, bytes: 16385)
        for output in [oversized + "\n", String(repeating: "x", count: 16385)] {
            let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
            defer { try? FileManager.default.removeItem(at: directory) }
            let helper = try replayHelper("{\"state\":\"connected\",\"conversation_version\":3}\n" + output,
                                          in: directory)
            let link = ProcessHubLink(executable: helper)
            defer { link.stop() }
            let failed = expectation(description: "failed")
            var delivered = 0
            link.onConversation = { _ in delivered += 1 }
            try link.start(key: Data(repeating: 3, count: 32)) { event in
                if case .failed = event { failed.fulfill() }
            }
            await fulfillment(of: [failed], timeout: 3)
            XCTAssertEqual(delivered, 0)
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

    @MainActor func testRejectedProactiveCancelDropsLateOutputAndAllowsFreshTurn() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let helper = directory.appendingPathComponent("helper")
        let proactive = "87654321-4321-4321-4321-cba987654321"
        let fresh = "12345678-1234-1234-1234-123456789abc"
        let script = """
        #!/bin/sh
        read -r key
        echo '{"state":"ready","device":"\(String(repeating: "a", count: 64))"}'
        read -r pairing
        echo '{"state":"connected","conversation_version":5}'
        echo '{"type":"speech_caption","turn_id":"\(proactive)","text":"proactive","chunk":0}'
        read -r cancel
        echo '{"type":"speech_caption","turn_id":"\(proactive)","text":"late","chunk":0}'
        echo '{"type":"speech_audio","turn_id":"\(proactive)","chunk":0,"seq":0,"pcm":"AAAAQA==","final_audio":true,"final_chunk":true}'
        echo '{"type":"turn_done","turn_id":"\(proactive)"}'
        read -r turn
        echo '{"type":"speech_reply","turn_id":"\(fresh)","text":"fresh","chunk":0,"final_chunk":true}'
        read -r done
        """
        try Data(script.utf8).write(to: helper)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: helper.path)
        let link = ProcessHubLink(executable: helper)
        let ready = expectation(description: "ready"), connected = expectation(description: "connected")
        let rejected = expectation(description: "rejected"), answered = expectation(description: "fresh")
        var stale = 0
        link.onConversation = { event in
            switch event {
            case .caption(let id, let text, _) where id == proactive && text == "proactive":
                try? link.conversationCancel(turnID: id)
                rejected.fulfill()
            case .speech(let id, let text, _, _) where id == fresh:
                XCTAssertEqual(text, "fresh"); answered.fulfill()
            case .caption, .audio, .turnDone: stale += 1
            default: break
            }
        }
        try link.start(key: Data(repeating: 3, count: 32)) { event in
            switch event {
            case .ready: ready.fulfill()
            case .connected: connected.fulfill()
            default: break
            }
        }
        defer { link.stop() }
        await fulfillment(of: [ready], timeout: 3)
        try link.connect(HubPairing(name: "fixture", hub: String(repeating: "b", count: 64), addresses: ["127.0.0.1:1"]))
        await fulfillment(of: [connected, rejected], timeout: 3)
        try link.conversationTurn(text: "fresh request", turnID: fresh, source: .text)
        await fulfillment(of: [answered], timeout: 3)
        XCTAssertEqual(stale, 0)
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

    @MainActor func testV4NegotiationDecodesPendingUpdatesValidatesBoundsAndConsumesDomainUpdates() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let helper = directory.appendingPathComponent("helper")
        let trace = directory.appendingPathComponent("trace")
        let activeTurn = "11111111-1111-1111-1111-111111111111"
        let consumeTurn = "22222222-2222-2222-2222-222222222222"
        let failedConsumeTurn = "33333333-3333-3333-3333-333333333333"
        let script = """
        #!/bin/sh
        read -r key
        echo '{"state":"ready","device":"\(String(repeating: "a", count: 64))"}'
        while IFS= read -r command; do
            printf '%s\\n' "$command" >> '\(trace.path)'
            case "$command" in
                *'"addresses":["127.0.0.1:4"]'*)
                    echo '{"state":"connected","conversation_version":4}'
                    echo '{"type":"presence_update","revision":1,"active_app":"computer","pending_updates":[{"domain":"minecraft","badge":{"symbol":"M","label":"Minecraft"},"count":1}]}'
                    echo '{"type":"presence_update","revision":11,"active_app":"computer","pending_updates":[{"domain":"minecraft","badge":{"symbol":"M","label":"Minecraft"},"count":4},{"domain":"slack-app","badge":{"symbol":"SA","label":"Slack"},"count":256}]}'
                    echo '{"type":"presence_update","revision":2,"active_app":"computer","pending_updates":[{"domain":"computer","badge":{"symbol":"C","label":"Computer"},"count":1}]}'
                    echo '{"type":"presence_update","revision":3,"active_app":"computer","pending_updates":[{"domain":"minecraft","badge":{"symbol":"M","label":"Minecraft"},"count":0}]}'
                    echo '{"type":"presence_update","revision":4,"active_app":"computer","pending_updates":[{"domain":"minecraft","badge":{"symbol":"M","label":"Minecraft"},"count":257}]}'
                    echo '{"type":"presence_update","revision":5,"active_app":"computer","pending_updates":[{"domain":"minecraft","badge":{"symbol":"M","label":"Minecraft"},"count":1},{"domain":"minecraft","badge":{"symbol":"M","label":"Minecraft"},"count":2}]}'
                    echo '{"type":"presence_update","revision":6,"active_app":"computer","pending_updates":[{"domain":"minecraft","badge":{"symbol":"M","label":"Minecraft"},"count":1,"extra":true}]}'
                    echo '{"type":"presence_update","revision":12,"active_app":"computer","pending_updates":[{"domain":"minecraft","badge":{"symbol":"M","label":"Minecraft"},"count":true}]}'
                    echo '{"type":"presence_update","revision":13,"active_app":"computer","pending_updates":[{"domain":"minecraft","badge":{"symbol":"M","label":"Minecraft"},"count":false}]}'
                    echo '{"type":"presence_update","revision":14,"active_app":"computer","pending_updates":[{"domain":"minecraft","badge":{"symbol":"M","label":"Minecraft"},"count":2.0}]}'
                    echo '{"type":"presence_update","revision":7,"active_app":"computer","badge":null,"pending_updates":null}'
                    ;;
                *'"turn_id":"\(consumeTurn)"'*)
                    echo '{"type":"presence_update","revision":8,"active_app":"computer"}'
                    echo '{"type":"speech_reply","turn_id":"\(consumeTurn)","text":"Update from Minecraft: Iron smelted.","chunk":0,"final_chunk":false}'
                    echo '{"type":"turn_done","turn_id":"\(consumeTurn)"}'
                    ;;
                *'"turn_id":"\(failedConsumeTurn)"'*)
                    echo '{"type":"conversation_error","turn_id":"\(failedConsumeTurn)"}'
                    ;;
                *'{}'*)
                    echo '{"state":"offline"}'
                    ;;
                *'"addresses":["127.0.0.1:3"]'*)
                    echo '{"state":"connected","conversation_version":3}'
                    echo '{"type":"presence_update","revision":9,"active_app":"computer","pending_updates":[{"domain":"minecraft","badge":{"symbol":"M","label":"Minecraft"},"count":1}]}'
                    echo '{"type":"presence_update","revision":10,"active_app":"computer"}'
                    ;;
            esac
        done
        """
        try Data(script.utf8).write(to: helper)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: helper.path)
        let link = ProcessHubLink(executable: helper)
        defer { link.stop() }
        let ready = expectation(description: "ready")
        let connectedV4 = expectation(description: "connected v4")
        let initialPresence = expectation(description: "presence rev 7")
        let consumedDone = expectation(description: "consume turn done")
        let failedDone = expectation(description: "consume error")
        let offline = expectation(description: "offline")
        let connectedV3 = expectation(description: "connected v3")
        let v3Presence = expectation(description: "v3 presence rev 10")
        var revisions: [UInt64] = []
        var pendingByRevision: [UInt64: [HubPendingDomainUpdate]] = [:]
        var speechTexts: [String] = []
        var failedTurns: [String] = []
        var connectCount = 0
        link.onConversation = { event in
            switch event {
            case .presenceUpdate(let rev, _, _, let pending):
                revisions.append(rev)
                pendingByRevision[rev] = pending
                if rev == 7 { initialPresence.fulfill() }
                if rev == 10 { v3Presence.fulfill() }
            case .speech(let turn, let text, _, _):
                if turn == consumeTurn { speechTexts.append(text) }
            case .turnDone(let turn):
                if turn == consumeTurn { consumedDone.fulfill() }
            case .failed(let turn):
                failedTurns.append(turn)
                if turn == failedConsumeTurn { failedDone.fulfill() }
            default: break
            }
        }
        try link.start(key: Data(repeating: 4, count: 32)) { event in
            switch event {
            case .ready: ready.fulfill()
            case .connected:
                connectCount += 1
                if connectCount == 1 { connectedV4.fulfill() } else { connectedV3.fulfill() }
            case .offline: offline.fulfill()
            case .failed: break
            }
        }
        await fulfillment(of: [ready], timeout: 5)
        try link.connect(HubPairing(name: "v4", hub: String(repeating: "b", count: 64), addresses: ["127.0.0.1:4"]))
        await fulfillment(of: [connectedV4, initialPresence], timeout: 5)
        XCTAssertTrue(link.conversationSupported)
        XCTAssertTrue(link.domainUpdatesSupported)
        XCTAssertEqual(revisions, [1, 11, 7], "count=1 and count=256 must decode while booleans, floats, and out-of-range counts fail closed")
        XCTAssertEqual(pendingByRevision[1], [HubPendingDomainUpdate(domain: "minecraft", badge: .init(symbol: "M", label: "Minecraft"), count: 1)])
        XCTAssertEqual(pendingByRevision[11], [
            HubPendingDomainUpdate(domain: "minecraft", badge: .init(symbol: "M", label: "Minecraft"), count: 4),
            HubPendingDomainUpdate(domain: "slack-app", badge: .init(symbol: "SA", label: "Slack"), count: 256),
        ])
        XCTAssertEqual(pendingByRevision[7], [])

        XCTAssertThrowsError(try link.consumeDomainUpdates(domain: "computer", turnID: consumeTurn))
        XCTAssertThrowsError(try link.consumeDomainUpdates(domain: "minecraft", turnID: "not-a-uuid"))

        try link.conversationTurn(text: "hello", turnID: activeTurn, source: .text)
        try link.consumeDomainUpdates(domain: "minecraft", turnID: consumeTurn)
        await fulfillment(of: [consumedDone], timeout: 5)
        XCTAssertEqual(speechTexts, ["Update from Minecraft: Iron smelted."])
        XCTAssertEqual(pendingByRevision[8], [])

        try link.consumeDomainUpdates(domain: "minecraft", turnID: failedConsumeTurn)
        await fulfillment(of: [failedDone], timeout: 5)
        XCTAssertEqual(failedTurns, [failedConsumeTurn])

        try link.disconnect()
        await fulfillment(of: [offline], timeout: 5)
        try link.connect(HubPairing(name: "v3", hub: String(repeating: "b", count: 64), addresses: ["127.0.0.1:3"]))
        await fulfillment(of: [connectedV3, v3Presence], timeout: 5)
        XCTAssertTrue(link.conversationSupported)
        XCTAssertFalse(link.domainUpdatesSupported)
        XCTAssertFalse(revisions.contains(9), "v3 session must reject presence_update carrying pending_updates")
        XCTAssertThrowsError(try link.consumeDomainUpdates(domain: "minecraft", turnID: UUID().uuidString.lowercased()))

        let commands = try String(contentsOf: trace, encoding: .utf8).split(separator: "\n").map {
            try JSONSerialization.jsonObject(with: Data($0.utf8)) as! [String: Any]
        }
        let types = commands.compactMap { $0["type"] as? String }
        XCTAssertEqual(types, ["conversation_turn", "conversation_cancel", "consume_domain_updates", "consume_domain_updates"])
    }

    @MainActor func testV6DecodesUnreadTextAndSendsDismissals() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let helper = directory.appendingPathComponent("helper"), trace = directory.appendingPathComponent("trace")
        func update(_ revision: Int, count: Int = 2, items: String) -> String {
            """
            echo '{"type":"presence_update","revision":\(revision),"active_app":"computer","pending_updates":[{"domain":"minecraft","badge":{"symbol":"M","label":"Minecraft"},"count":\(count),"items":\(items)}]}'
            """
        }
        let good = #"[{"id":"b","text":"Creeper nearby"},{"id":"a","text":"Iron smelted"}]"#
        let script = """
        #!/bin/sh
        read -r key
        echo '{"state":"ready","device":"\(String(repeating: "a", count: 64))"}'
        while IFS= read -r command; do
            printf '%s\\n' "$command" >> '\(trace.path)'
            case "$command" in
                *'"127.0.0.1:6"'*)
                    echo '{"state":"connected","conversation_version":6}'
                    \(update(1, items: good))
                    \(update(2, count: 1, items: good))
                    \(update(3, items: #"[{"id":"a","text":"x"},{"id":"a","text":"y"}]"#))
                    \(update(4, items: #"[{"id":"a","text":" "}]"#))
                    \(update(5, items: #"[{"id":"a b","text":"x"}]"#))
                    \(update(6, items: "[]"))
                    echo '{"type":"presence_update","revision":7,"active_app":"computer"}'
                    ;;
                *'"127.0.0.1:5"'*)
                    echo '{"state":"connected","conversation_version":5}'
                    \(update(8, items: good))
                    echo '{"type":"presence_update","revision":9,"active_app":"computer"}'
                    ;;
                *dismiss_domain_updates*) echo '{"type":"presence_update","revision":10,"active_app":"computer"}' ;;
            esac
        done
        """
        try Data(script.utf8).write(to: helper)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: helper.path)
        let link = ProcessHubLink(executable: helper)
        defer { link.stop() }
        let ready = expectation(description: "ready")
        let v6 = expectation(description: "v6"), v5 = expectation(description: "v5"), dismissed = expectation(description: "dismissed")
        var pending: [UInt64: [HubPendingDomainUpdate]] = [:]
        link.onConversation = { event in
            guard case .presenceUpdate(let revision, _, _, let updates) = event else { return }
            pending[revision] = updates
            switch revision {
            case 7: v6.fulfill()
            case 9: v5.fulfill()
            case 10: dismissed.fulfill()
            default: break
            }
        }
        try link.start(key: Data(repeating: 4, count: 32)) { if case .ready = $0 { ready.fulfill() } }
        await fulfillment(of: [ready], timeout: 5)
        try link.connect(HubPairing(name: "v6", hub: String(repeating: "b", count: 64), addresses: ["127.0.0.1:6"]))
        await fulfillment(of: [v6], timeout: 5)
        XCTAssertEqual(pending.keys.sorted(), [1, 7], "malformed items fail closed")
        XCTAssertEqual(pending[1]?.first?.items, [.init(id: "b", text: "Creeper nearby"), .init(id: "a", text: "Iron smelted")])
        try link.dismissDomainUpdates(domain: "minecraft", ids: ["b"])
        await fulfillment(of: [dismissed], timeout: 5)
        XCTAssertThrowsError(try link.dismissDomainUpdates(domain: "minecraft", ids: []))
        XCTAssertThrowsError(try link.dismissDomainUpdates(domain: "minecraft", ids: ["a", "a"]))
        XCTAssertThrowsError(try link.dismissDomainUpdates(domain: "computer", ids: ["a"]))

        try link.connect(HubPairing(name: "v5", hub: String(repeating: "b", count: 64), addresses: ["127.0.0.1:5"]))
        await fulfillment(of: [v5], timeout: 5)
        XCTAssertNil(pending[8], "items were not negotiated")
        XCTAssertThrowsError(try link.dismissDomainUpdates(domain: "minecraft", ids: ["a"]))
        let sent = try String(contentsOf: trace, encoding: .utf8).split(separator: "\n").filter { $0.contains("dismiss") }
        XCTAssertEqual(sent, [#"{"domain":"minecraft","ids":["b"],"type":"dismiss_domain_updates"}"#])
    }

    @MainActor func testReplyModeReplaysPerHelperAndV5CaptionOpensATurn() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let helper = directory.appendingPathComponent("helper"), trace = directory.appendingPathComponent("trace")
        let script = """
        #!/bin/sh
        read -r key
        echo '{"state":"ready","device":"\(String(repeating: "a", count: 64))"}'
        while IFS= read -r command; do
            printf '%s\\n' "$command" >> '\(trace.path)'
            case "$command" in
                *'"127.0.0.1:5"'*)
                    echo '{"state":"connected","conversation_version":5}'
                    echo '{"type":"speech_caption","turn_id":"p","chunk":0,"text":"Hello"}'
                    echo '{"type":"speech_audio","turn_id":"p","chunk":0,"seq":0,"pcm":"AAAAQA==","final_audio":true,"final_chunk":true}'
                    ;;
                *'"127.0.0.1:4"'*)
                    echo '{"state":"connected","conversation_version":4}'
                    echo '{"type":"speech_caption","turn_id":"q","chunk":0,"text":"Unnegotiated"}'
                    ;;
            esac
        done
        """
        try Data(script.utf8).write(to: helper)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: helper.path)
        let link = ProcessHubLink(executable: helper)
        defer { link.stop() }
        XCTAssertThrowsError(try link.replyModeChanged(audio: false), "kept for the helper that starts next")
        var events: [String] = []
        for version in [5, 4] {
            let ready = expectation(description: "ready \(version)"), done = expectation(description: "done \(version)")
            link.onConversation = { event in
                switch event {
                case .caption(let turn, let text, let chunk): events.append("caption \(turn) \(chunk) \(text)")
                case .audio(let turn, _, _, _, _, _): events.append("audio \(turn)"); done.fulfill()
                case .failed(let turn): events.append("failed \(turn)"); done.fulfill()
                default: break
                }
            }
            try link.start(key: Data(repeating: 3, count: 32)) { if case .ready = $0 { ready.fulfill() } }
            await fulfillment(of: [ready], timeout: 3)
            try link.connect(HubPairing(name: "fixture", hub: String(repeating: "b", count: 64), addresses: ["127.0.0.1:\(version)"]))
            await fulfillment(of: [done], timeout: 3)
            link.onConversation = nil
            link.stop()
        }
        XCTAssertEqual(events, ["caption p 0 Hello", "audio p", "failed q"])
        let commands = try String(contentsOf: trace, encoding: .utf8).split(separator: "\n").map {
            try JSONSerialization.jsonObject(with: Data($0.utf8)) as! [String: Any]
        }
        XCTAssertEqual(commands.count, 4)
        for index in [0, 2] where commands.count == 4 {
            XCTAssertEqual(commands[index]["type"] as? String, "reply_mode")
            XCTAssertEqual(commands[index]["audio"] as? Bool, false)
        }
    }

    @MainActor func testUpdateArrivingDuringAnotherTurnIsRejectedOnTheWire() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let helper = directory.appendingPathComponent("helper")
        let script = """
        #!/bin/sh
        read -r key
        echo '{"state":"ready","device":"\(String(repeating: "a", count: 64))"}'
        read -r pairing
        echo '{"state":"connected","conversation_version":5}'
        echo '{"type":"speech_reply","turn_id":"active","text":"one","chunk":0,"final_chunk":false}'
        echo '{"type":"speech_reply","turn_id":"update","text":"unseen","chunk":0,"final_chunk":true}'
        read -r cancel
        case "$cancel" in
            *conversation_cancel*update*|*update*conversation_cancel*)
                echo '{"type":"speech_reply","turn_id":"active","text":"two","chunk":1,"final_chunk":true}' ;;
        esac
        read -r done
        """
        try Data(script.utf8).write(to: helper)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: helper.path)
        let link = ProcessHubLink(executable: helper)
        defer { link.stop() }
        let ready = expectation(description: "ready"), done = expectation(description: "active turn continued")
        var texts: [String] = []
        link.onConversation = { event in
            guard case .speech(_, let text, _, let final) = event else { return }
            texts.append(text)
            if final { done.fulfill() }
        }
        try link.start(key: Data(repeating: 3, count: 32)) { if case .ready = $0 { ready.fulfill() } }
        await fulfillment(of: [ready], timeout: 3)
        try link.connect(HubPairing(name: "fixture", hub: String(repeating: "b", count: 64), addresses: ["127.0.0.1:1"]))
        await fulfillment(of: [done], timeout: 3)
        XCTAssertEqual(texts, ["one", "two"])
    }
}
