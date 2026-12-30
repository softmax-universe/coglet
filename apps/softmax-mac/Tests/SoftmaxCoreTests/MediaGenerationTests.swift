import XCTest
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif
@testable import SoftmaxCore

@MainActor final class MediaGenerationTests: XCTestCase {
    /// Holds what was sent; answers with one canned reply.
    private final class Wire: @unchecked Sendable {
        private let lock = NSLock()
        private var requests: [URLRequest] = []
        var status = 200
        var body = Data()
        var sent: [URLRequest] { lock.lock(); defer { lock.unlock() }; return requests }
        func send(_ request: URLRequest) -> (status: Int, body: Data) {
            lock.lock(); defer { lock.unlock() }
            requests.append(request)
            return (status, body)
        }
    }

    private let mp4 = Data([0, 0, 0, 24] + Array("ftypmp42".utf8) + [0, 0, 0, 0])
    private let wav = Data(Array("RIFF".utf8) + [0, 0, 0, 0] + Array("WAVEfmt ".utf8))
    private let mp3 = Data(Array("ID3".utf8) + [UInt8](repeating: 0, count: 12))

    private func reply(_ type: String, _ data: Data) throws -> Data {
        try JSONSerialization.data(withJSONObject: ["status": "completed", "steps": [
            ["type": "thought"],
            ["type": "model_output", "content": [["type": type, "data": data.base64EncodedString()]]]
        ]])
    }

    private func folder() throws -> URL {
<<<<<<< 2ee4bc046b7c1df3e88ccfdfe424c889b323f5db
        // MediaStore refuses group-writable ancestors. Darwin's /private/var/folders
        // tree is unsuitable for that contract; use the app's private home ancestry.
=======
        // MediaStore validates every ancestor; Darwin's per-user temp tree
        // includes writable non-sticky directories. Use private home ancestry.
>>>>>>> 8538df8baa7a7040ee70a2bdeaffacff8704b340
        #if canImport(Darwin)
        let parent = FileManager.default.homeDirectoryForCurrentUser
        #else
        let parent = FileManager.default.temporaryDirectory
        #endif
        let url = parent.appendingPathComponent("media-tests-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true,
<<<<<<< 2ee4bc046b7c1df3e88ccfdfe424c889b323f5db
                                               attributes: [.posixPermissions: 0o700])
=======
                                                attributes: [.posixPermissions: 0o700])
>>>>>>> 8538df8baa7a7040ee70a2bdeaffacff8704b340
        addTeardownBlock { try? FileManager.default.removeItem(at: url) }
        return url
    }

    private func core(_ wire: Wire, _ surfaces: URL, key: String? = "test-key") -> MediaGenerationCore {
        MediaGenerationCore(key: { key }, send: { wire.send($0) }, store: MediaStore(surfaces: surfaces), duration: { _ in 4 })
    }

    private func body(_ request: URLRequest) throws -> [String: Any] {
        try XCTUnwrap(JSONSerialization.jsonObject(with: try XCTUnwrap(request.httpBody)) as? [String: Any])
    }

    func testVideoIsSavedWhereDisplayShowAdmitsItAndTheKeyStaysInTheHeader() async throws {
        let wire = Wire(), surfaces = try folder()
        wire.body = try reply("video", mp4)
        let result = try await core(wire, surfaces).generateVideo(["prompt": "a paper boat", "duration_seconds": 4])
        let url = try XCTUnwrap(URL(string: try XCTUnwrap(result["url"] as? String)))
        XCTAssertEqual(url.pathExtension, "mp4")
        XCTAssertEqual(try Data(contentsOf: url), mp4)
        guard case .success = DisplayURLPolicy(allowedFolders: [surfaces]).validate(url) else {
            return XCTFail("display.show would refuse the clip")
        }
        let request = try XCTUnwrap(wire.sent.first)
        XCTAssertEqual(request.url?.host, "generativelanguage.googleapis.com")
        XCTAssertNil(request.url?.query)
        XCTAssertEqual(request.value(forHTTPHeaderField: "x-goog-api-key"), "test-key")
        let sent = try body(request)
        XCTAssertEqual(sent["store"] as? Bool, false)
        XCTAssertEqual((sent["response_format"] as? [String: Any])?["duration"] as? String, "4s")
        XCTAssertFalse(String(describing: result).contains("test-key"))
    }

    func testSpeechAndMusicKeepTheirOwnFileTypes() async throws {
        let wire = Wire(), surfaces = try folder()
        for (args, data, suffix) in [(["kind": "speech", "prompt": "Good morning"], wav, "wav"),
                                     (["kind": "music", "prompt": "Soft rain"], mp3, "mp3")] {
            wire.body = try reply("audio", data)
            let result = try await core(wire, surfaces).generateAudio(args)
            XCTAssertTrue((result["url"] as? String)?.hasSuffix(".\(suffix)") == true, suffix)
        }
        XCTAssertEqual(try wire.sent.map { try body($0)["model"] as? String },
                       [MediaGenerationCore.speechModel, MediaGenerationCore.musicModel])
    }

    func testBadArgumentsAreRefusedBeforeAnythingIsSent() async throws {
        let wire = Wire(), surfaces = try folder()
        let media = core(wire, surfaces)
        let long = String(repeating: "a", count: MediaGenerationCore.maxSpeechBytes + 1)
        let videos: [[String: Any]] = [[:], ["prompt": "x", "duration_seconds": 9], ["prompt": "x", "duration_seconds": "5"],
                                       ["prompt": "x", "aspect_ratio": "1:1"], ["prompt": "x", "model": "other"],
                                       ["prompt": "x", "image_url": "https://example.com/a.png"],
                                       ["prompt": "x", "image_url": "file:///etc/hosts"]]
        for args in videos {
            do { _ = try await media.generateVideo(args); XCTFail("\(args)") } catch {}
        }
        let audios: [[String: Any]] = [["prompt": "x"], ["kind": "video", "prompt": "x"], ["kind": "speech", "prompt": long],
                                       ["kind": "speech", "prompt": "x", "voice": "Nobody"],
                                       ["kind": "music", "prompt": "x", "voice": "Kore"]]
        for args in audios {
            do { _ = try await media.generateAudio(args); XCTFail("\(args)") } catch {}
        }
        XCTAssertTrue(wire.sent.isEmpty)
    }

    func testAReferencePictureFromTheSurfacesFolderGoesWithThePrompt() async throws {
        let wire = Wire(), surfaces = try folder()
        let picture = surfaces.appendingPathComponent("boat.png")
        try Data([0x89, 0x50, 0x4E, 0x47, 1, 2]).write(to: picture)
        wire.body = try reply("video", mp4)
        _ = try await core(wire, surfaces).generateVideo(["prompt": "it sails", "image_url": picture.absoluteString])
        let input = try XCTUnwrap(try body(try XCTUnwrap(wire.sent.first))["input"] as? [[String: Any]])
        XCTAssertEqual(input.first?["mime_type"] as? String, "image/png")
    }

    func testNoKeyARefusalAndAWrongFileKeepNothing() async throws {
        let wire = Wire(), surfaces = try folder()
        let none = try await core(wire, surfaces, key: nil).generateVideo(["prompt": "x"])
        XCTAssertEqual(none["error"] as? String, "Unavailable")
        XCTAssertTrue(wire.sent.isEmpty)
        wire.status = 403
        let refused = try await core(wire, surfaces).generateVideo(["prompt": "x"])
        XCTAssertEqual(refused["error"] as? String, "Unavailable")
        wire.status = 200
        wire.body = try reply("video", Data("<html>not a video</html>".utf8))
        let wrong = try await core(wire, surfaces).generateVideo(["prompt": "x"])
        XCTAssertEqual(wrong["error"] as? String, "Unavailable")
        XCTAssertFalse(FileManager.default.fileExists(atPath: surfaces.appendingPathComponent("media").path))
    }

    private func save(_ store: MediaStore, _ data: Data) throws -> URL {
        let url = try store.stage(data, suffix: "mp4")
        store.commit(url)
        return url
    }

    func testRejectedOrCancelledCandidateDoesNotEvictRetainedClips() async throws {
        let wire = Wire(), surfaces = try folder()
        let store = MediaStore(surfaces: surfaces)
        let retained = try (0..<20).map { _ in try save(store, mp4) }
        wire.body = try reply("video", mp4)
        for invalid in [nil, .nan, 0, 90] as [Double?] {
            let media = MediaGenerationCore(key: { "fixture" }, send: { wire.send($0) },
                                            store: store, duration: { _ in invalid })
            let result = try await media.generateVideo(["prompt": "a boat"])
            XCTAssertEqual(result["error"] as? String, "Unavailable")
            XCTAssertEqual(Set(try FileManager.default.contentsOfDirectory(atPath: store.folder.path)),
                           Set(retained.map(\.lastPathComponent)))
            for url in retained { XCTAssertEqual(try Data(contentsOf: url), mp4) }
        }
        let media = MediaGenerationCore(key: { "fixture" }, send: { wire.send($0) }, store: store,
                                        duration: { _ in
                                            withUnsafeCurrentTask { $0?.cancel() }
                                            return 4
                                        })
        let task = Task { @MainActor in
            let result = try await media.generateVideo(["prompt": "a boat"])
            return result["error"] as? String
        }
        let error = try await task.value
        XCTAssertEqual(error, "Unavailable")
        XCTAssertEqual(Set(try FileManager.default.contentsOfDirectory(atPath: store.folder.path)),
                       Set(retained.map(\.lastPathComponent)))
        for url in retained { XCTAssertEqual(try Data(contentsOf: url), mp4) }

        // A successful replacement still enforces the cap after validation.
        let result = try await core(wire, surfaces).generateVideo(["prompt": "a boat"])
        let url = try XCTUnwrap(URL(string: try XCTUnwrap(result["url"] as? String)))
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: store.folder.path).count, 20)
        XCTAssertEqual(try Data(contentsOf: url), mp4)
    }

    func testTurnFenceDiscardsHeldClipOnTurnChangeOrExpiration() async throws {
        for expires in [false, true] {
            let wire = Wire(), surfaces = try folder(), store = MediaStore(surfaces: surfaces)
            let retained = try (0..<20).map { _ in try save(store, mp4) }
            wire.body = try reply("video", mp4)
            let held = HeldDuration()
            var turn: String? = "live"
            let media = MediaGenerationCore(key: { "fixture" }, send: { wire.send($0) },
                store: store, duration: { _ in await held.wait() })
            let task = Task { @MainActor in
                await MediaTurnCall.run(turn: "live", deadline: Date().addingTimeInterval(expires ? 0.1 : 10),
                    currentTurn: { turn }) {
                    _ = try? await media.generateVideo(["prompt": "a boat"])
                    return true
                }
            }
            while !held.started { try await Task.sleep(for: .milliseconds(1)) }
            if expires { try await Task.sleep(for: .milliseconds(150)) } else { turn = nil }
            held.release()
            let result = await task.value
            XCTAssertNil(result)
            XCTAssertEqual(Set(try FileManager.default.contentsOfDirectory(atPath: store.folder.path)),
                           Set(retained.map(\.lastPathComponent)))
            for url in retained { XCTAssertEqual(try Data(contentsOf: url), mp4) }
        }
    }

    func testTurnFenceRefusesMissingOrExpiredBindingBeforeStarting() async {
        var calls = 0
        for (turn, deadline) in [(nil, Date().addingTimeInterval(10)),
                                 ("live", nil), ("old", Date().addingTimeInterval(10)),
                                 ("live", Date().addingTimeInterval(-1))] as [(String?, Date?)] {
            let result = await MediaTurnCall.run(turn: turn, deadline: deadline, currentTurn: { "live" }) {
                calls += 1
                return true
            }
            XCTAssertNil(result)
        }
        XCTAssertEqual(calls, 0)
        let result = await MediaTurnCall.run(turn: "live", deadline: Date().addingTimeInterval(10),
            currentTurn: { "live" }) { true }
        XCTAssertEqual(result, true)
    }

    @MainActor private final class HeldDuration {
        var started = false
        var continuation: CheckedContinuation<Double?, Never>?
        func wait() async -> Double? {
            started = true
            return await withCheckedContinuation { continuation = $0 }
        }
        func release() { continuation?.resume(returning: 4); continuation = nil }
    }

    func testOldAndSurplusClipsAreRemovedAndOtherFilesStay() throws {
        let surfaces = try folder()
        let start = Date(timeIntervalSince1970: 1_800_000_000)
        func store(_ offset: TimeInterval) -> MediaStore {
            MediaStore(surfaces: surfaces, maxFiles: 2, maxAge: 100, now: { start.addingTimeInterval(offset) })
        }
        let first = try save(store(0), mp4)
        let own = first.deletingLastPathComponent().appendingPathComponent("mine.mp4")
        try mp4.write(to: own)
        let second = try save(store(10), mp4)
        let third = try save(store(20), mp4)
        func exists(_ url: URL) -> Bool { FileManager.default.fileExists(atPath: url.path) }
        XCTAssertEqual([first, second, third, own].map(exists), [false, true, true, true])
        let later = try save(store(500), mp4)
        XCTAssertEqual([second, third, later, own].map(exists), [false, false, true, true])
    }

    func testAnOverlongClipIsNotKept() async throws {
        let wire = Wire(), surfaces = try folder()
        wire.body = try reply("video", mp4)
        let media = MediaGenerationCore(key: { "fixture" }, send: { wire.send($0) },
                                        store: MediaStore(surfaces: surfaces), duration: { _ in 90 })
        let result = try await media.generateVideo(["prompt": "a boat"])
        XCTAssertEqual(result["error"] as? String, "Unavailable")
        XCTAssertTrue(try FileManager.default.contentsOfDirectory(atPath: surfaces.appendingPathComponent("media").path).isEmpty)
    }

<<<<<<< 2ee4bc046b7c1df3e88ccfdfe424c889b323f5db
    func testPrivateFixtureAllowsSavingButWritableAncestorsAreStillRefused() throws {
=======
    func testPrivateFixtureSavesButWritableAncestorIsStillRefused() throws {
>>>>>>> 8538df8baa7a7040ee70a2bdeaffacff8704b340
        let surfaces = try folder()
        let store = MediaStore(surfaces: surfaces)
        let url = try store.stage(mp4, suffix: "mp4")
        XCTAssertEqual(try Data(contentsOf: url), mp4)
        try FileManager.default.setAttributes([.posixPermissions: 0o770], ofItemAtPath: surfaces.path)
        defer { try? FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: surfaces.path) }
        XCTAssertThrowsError(try store.stage(mp4, suffix: "mp4")) { error in
            guard case MediaStore.Failure.folder = error else { return XCTFail("\(error)") }
        }
        XCTAssertEqual(try Data(contentsOf: url), mp4)
    }

    func testSymlinksCannotRedirectSavingOrReferencePictures() throws {
        let surfaces = try folder(), outside = try folder()
        try FileManager.default.createSymbolicLink(at: surfaces.appendingPathComponent("media"), withDestinationURL: outside)
        XCTAssertThrowsError(try MediaStore(surfaces: surfaces).stage(mp4, suffix: "mp4"))
        let picture = outside.appendingPathComponent("boat.png")
        try Data([0x89, 0x50, 0x4E, 0x47]).write(to: picture)
        let link = surfaces.appendingPathComponent("boat.png")
        try FileManager.default.createSymbolicLink(at: link, withDestinationURL: picture)
        XCTAssertThrowsError(try MediaStore(surfaces: surfaces).referenceImage(link.absoluteString, limit: 1024))
    }

    func testABrokerWithAHeldChildIsBoundedAndTerminatesItsProcessGroup() async throws {
        // Cover both a waiting broker and an exited leader whose child holds stdout.
        for ending in ["wait", "exit 0"] {
            let directory = try folder(), broker = directory.appendingPathComponent("broker")
            let ticks = directory.appendingPathComponent("ticks")
            try """
            #!/bin/sh
            (i=0; while [ "$i" -lt 100 ]; do printf x >> "$TICKS"; /bin/sleep 0.02; i=$((i + 1)); done) &
            \(ending)
            """.write(to: broker, atomically: true, encoding: .utf8)
            try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: broker.path)
            let start = Date()
            let key = await GeminiKeyBroker(executable: broker.path, environment: ["TICKS": ticks.path], timeout: 0.2).key()
            XCTAssertNil(key)
            XCTAssertLessThan(Date().timeIntervalSince(start), 1.5)
            let stopped = try Data(contentsOf: ticks)
            XCTAssertFalse(stopped.isEmpty, "The forked child must actually have run")
            try await Task.sleep(for: .milliseconds(200))
            XCTAssertEqual(try Data(contentsOf: ticks), stopped, "No child may continue running after timeout")
        }
    }

    func testTheBrokerIsAskedForTheGeminiScopeAndOnlyACleanKeyIsUsed() async throws {
        let directory = try folder()
        let broker = directory.appendingPathComponent("token-broker")
        try "#!/bin/sh\n[ \"$1 $2 $3\" = 'exec --scope user/coglet-gemini-api-key' ] || exit 1\nshift 6\nGEMINI_API_KEY=fixture-key exec \"$@\"\n"
            .write(to: broker, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: broker.path)
        let key = await GeminiKeyBroker(executable: broker.path, environment: [:]).key()
        XCTAssertEqual(key, "fixture-key")
        let missing = await GeminiKeyBroker(executable: directory.path + "/none", environment: [:]).key()
        XCTAssertNil(missing)
        XCTAssertNil(GeminiKeyBroker.key(from: Data("two words".utf8)))
        XCTAssertNil(GeminiKeyBroker.key(from: Data()))
    }
}
