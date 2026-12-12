import XCTest
@testable import SoftmaxRuntime

@MainActor final class AcceptanceTranscriptInboxTests: XCTestCase {
    private func directory() throws -> URL {
        let d = FileManager.default.temporaryDirectory.appendingPathComponent("acc-" + UUID().uuidString)
        try FileManager.default.createDirectory(at: d, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        addTeardownBlock { try? FileManager.default.removeItem(at: d) }
        return d
    }
    private func write(_ text: String, _ d: URL, mode: Int = 0o600) throws {
        let u = d.appendingPathComponent(AcceptanceTranscriptFile.name)
        try? FileManager.default.removeItem(at: u)
        try Data(text.utf8).write(to: u)
        try FileManager.default.setAttributes([.posixPermissions: mode], ofItemAtPath: u.path)
    }
    func testOnlyCompleteValidLinesAreDeliveredOnceAndPreexistingLinesAreNotReplayed() async throws {
        let d = try directory()
        try write("acceptance old\n", d)
        var seen: [String] = []
        let inbox = AcceptanceTranscriptInbox(directory: d, ready: { true }, submit: { seen.append($0) })
        inbox.prime()
        try write("acceptance old\nacceptance one\nnot a phrase\n acceptance two\nacceptance part", d)
        await inbox.drain(); await inbox.drain()
        XCTAssertEqual(seen, ["acceptance one"])
        try write("acceptance old\nacceptance one\nnot a phrase\n acceptance two\nacceptance part ial\n", d)
        await inbox.drain()
        XCTAssertEqual(seen, ["acceptance one", "acceptance part ial"])
    }
    private func append(_ text: String, _ d: URL) throws {
        let h = try FileHandle(forWritingTo: d.appendingPathComponent(AcceptanceTranscriptFile.name))
        defer { try? h.close() }
        try h.seekToEnd(); try h.write(contentsOf: Data(text.utf8))
    }
    func testPreexistingPartialLineIsDiscardedThroughFirstAppendedNewline() async throws {
        let d = try directory(); try write("old ", d)
        var seen: [String] = []
        let inbox = AcceptanceTranscriptInbox(directory: d, ready: { true }, submit: { seen.append($0) })
        inbox.prime()
        try append("acceptance go", d); await inbox.drain()
        XCTAssertEqual(seen, [])
        try append("\nacceptance fresh\n", d); await inbox.drain(); await inbox.drain()
        XCTAssertEqual(seen, ["acceptance fresh"])
    }
    func testUnsafeBaselineRemainsRefusedAfterPermissionRepair() async throws {
        let d = try directory(); try write("acceptance old\n", d, mode: 0o644)
        var seen: [String] = []
        let inbox = AcceptanceTranscriptInbox(directory: d, ready: { true }, submit: { seen.append($0) })
        inbox.prime()
        try FileManager.default.setAttributes([.posixPermissions: 0o600],
            ofItemAtPath: d.appendingPathComponent(AcceptanceTranscriptFile.name).path)
        await inbox.drain(); try append("acceptance fresh\n", d); await inbox.drain()
        XCTAssertEqual(seen, [])
    }
    func testUnsafeInputAfterStartupRemainsRefusedAfterPermissionRepair() async throws {
        let d = try directory()
        var seen: [String] = []
        let inbox = AcceptanceTranscriptInbox(directory: d, ready: { true }, submit: { seen.append($0) })
        inbox.prime()
        try write("acceptance unsafe\n", d, mode: 0o644)
        await inbox.drain()
        try FileManager.default.setAttributes([.posixPermissions: 0o600],
            ofItemAtPath: d.appendingPathComponent(AcceptanceTranscriptFile.name).path)
        await inbox.drain(); try append("acceptance fresh\n", d); await inbox.drain()
        XCTAssertEqual(seen, [])
    }
    func testFIFOWithoutWriterIsRefusedWithoutBlocking() throws {
        let d = try directory()
        XCTAssertEqual(mkfifo(d.appendingPathComponent(AcceptanceTranscriptFile.name).path, 0o600), 0)
        let started = ProcessInfo.processInfo.systemUptime
        XCTAssertThrowsError(try AcceptanceTranscriptFile.baseline(directory: d))
        XCTAssertLessThan(ProcessInfo.processInfo.systemUptime - started, 1)
    }
    func testSizeBoundaryAndPrivateDirectory() throws {
        let d = try directory()
        try write(String(repeating: "x", count: AcceptanceTranscriptFile.maxBytes), d)
        XCTAssertEqual(try AcceptanceTranscriptFile.baseline(directory: d).offset, AcceptanceTranscriptFile.maxBytes)
        try append("x", d)
        XCTAssertThrowsError(try AcceptanceTranscriptFile.baseline(directory: d))
        try write("acceptance a\n", d)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: d.path)
        XCTAssertThrowsError(try AcceptanceTranscriptFile.baseline(directory: d))
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: d.path)
        let link = d.appendingPathComponent("directory-link")
        try FileManager.default.createSymbolicLink(at: link, withDestinationURL: d)
        XCTAssertThrowsError(try AcceptanceTranscriptFile.baseline(directory: link))
    }
    func testNotReadyDefersWithoutConsuming() async throws {
        let d = try directory()
        var ready = false; var seen: [String] = []
        let inbox = AcceptanceTranscriptInbox(directory: d, ready: { ready }, submit: { seen.append($0) })
        inbox.prime()
        try write("acceptance go\n", d)
        await inbox.drain(); XCTAssertEqual(seen, [])
        ready = true; await inbox.drain(); XCTAssertEqual(seen, ["acceptance go"])
    }
    func testUnsafeFilesAreRefused() throws {
        let d = try directory()
        try write("acceptance a\n", d, mode: 0o644)
        XCTAssertThrowsError(try AcceptanceTranscriptFile.lines(directory: d, after: 0))
        try FileManager.default.removeItem(at: d.appendingPathComponent(AcceptanceTranscriptFile.name))
        let target = d.appendingPathComponent("target"); try Data("acceptance a\n".utf8).write(to: target)
        try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: target.path)
        try FileManager.default.createSymbolicLink(at: d.appendingPathComponent(AcceptanceTranscriptFile.name), withDestinationURL: target)
        XCTAssertThrowsError(try AcceptanceTranscriptFile.lines(directory: d, after: 0))
        XCTAssertThrowsError(try AcceptanceTranscriptFile.baseline(directory: d))
    }
}
