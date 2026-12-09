import Foundation
import XCTest
@testable import SoftmaxRuntime

final class RuntimeBrowserMediaTests: XCTestCase {
    func testClosedCommandsEncodeOnlyOriginalMediaVocabulary() throws {
        let cases: [(RuntimeBrowserMediaCommand, Set<String>, String)] = [
            (.setup(model: "m", instructions: "brief", voice: nil), ["kind", "model", "instructions"], "setup"),
            (.begin, ["kind"], "begin"), (.audio(pcm16: Data([1, 2])), ["kind", "pcm16"], "audio"),
            (.commit, ["kind"], "commit"), (.cancel, ["kind"], "cancel"),
            (.truncate(item: "item", playedMS: 42), ["kind", "item", "played_ms"], "truncate")
        ]
        for (command, fields, kind) in cases {
            let data = try JSONEncoder().encode(command)
            let value = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
            XCTAssertEqual(Set(value.keys), fields); XCTAssertEqual(value["kind"] as? String, kind)
        }
        for count in [0, 1, 9601, 9602] {
            XCTAssertThrowsError(try JSONEncoder().encode(RuntimeBrowserMediaCommand.audio(pcm16: Data(repeating: 0, count: count))))
        }
        XCTAssertNoThrow(try JSONEncoder().encode(RuntimeBrowserMediaCommand.audio(pcm16: Data(repeating: 0, count: 9600))))
    }
    func testOriginalChunksPreserveUnicodeAndIncompleteMessage() throws {
        var receiver = RuntimeBrowserMediaReceiver()
        XCTAssertNil(try receiver.consume(Data("null".utf8)))
        XCTAssertNil(try receiver.consume(Data("{\"text\":\"first 🐘\",\"more\":true}".utf8)))
        XCTAssertEqual(try receiver.consume(Data("{\"text\":\" second\",\"more\":false}".utf8)), "first 🐘 second")
        XCTAssertNil(try receiver.consume(Data("null".utf8)))
        XCTAssertEqual(try receiver.consume(Data("{\"text\":\"next\",\"more\":false}".utf8)), "next")
    }
    func testTruncatedOversizeAndMalformedOriginalChunksRefused() throws {
        var receiver = RuntimeBrowserMediaReceiver()
        XCTAssertNil(try receiver.consume(Data("{\"text\":\"first\",\"more\":true}".utf8)))
        XCTAssertThrowsError(try receiver.consume(Data("null".utf8)))
        for value in ["{}", "{\"text\":\"\",\"more\":false}", "{\"text\":\"x\",\"more\":1}"] {
            var fresh = RuntimeBrowserMediaReceiver()
            XCTAssertThrowsError(try fresh.consume(Data(value.utf8)))
        }
        var fresh = RuntimeBrowserMediaReceiver()
        let tooLarge = try JSONSerialization.data(withJSONObject: ["text": String(repeating: "a", count: 2049), "more": false])
        XCTAssertThrowsError(try fresh.consume(tooLarge))
        let chunk = try JSONSerialization.data(withJSONObject: ["text": String(repeating: "a", count: 2048), "more": true])
        for _ in 0..<512 { XCTAssertNil(try fresh.consume(chunk)) }
        XCTAssertThrowsError(try fresh.consume(chunk), "finite whole-message bound")
    }
    @MainActor func testUninstalledNativeMediaAndDecisionsDoNotBecomeAuthority() async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let host = RuntimeHost(directory: root)
        do { try await host.sendBrowserMedia(.begin, generation: host.generation); XCTFail("missing original owner") } catch {}
        do { _ = try await host.receiveBrowserMedia(generation: host.generation); XCTFail("missing original owner") } catch {}
        do { _ = try await host.pendingBrowserDecisions(generation: host.generation); XCTFail("missing original owner") } catch {}
        do { try await host.decideBrowser(.execution, request: String(repeating: "a", count: 32), allow: true, generation: host.generation); XCTFail("missing original owner") } catch {}
        XCTAssertEqual(host.state, .stopped)
        XCTAssertFalse(FileManager.default.fileExists(atPath: root.path))
    }
}
