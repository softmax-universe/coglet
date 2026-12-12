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
        XCTAssertEqual(AcceptanceTranscriptFile.size(directory: d), 0)
    }
}
