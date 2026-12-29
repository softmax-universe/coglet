import XCTest
@testable import SoftmaxCore

@MainActor final class FakeFileSearch: FileSearching {
    var hits = FileSearchHits(paths: [])
    var fails = false
    var hangs = false
    private(set) var asked: [(name: String, folders: [URL])] = []

    func search(name: String, folders: [URL]) async throws -> FileSearchHits {
        asked.append((name, folders))
        if hangs { try await Task.sleep(for: .seconds(30)) }
        if fails { throw CocoaError(.fileReadUnknown) }
        return hits
    }
}

@MainActor final class FileFindTests: XCTestCase {
    private var base: URL!
    private var home: URL { base.appendingPathComponent("home") }

    override func setUpWithError() throws {
        base = FileManager.default.temporaryDirectory.appendingPathComponent("FileFindTests-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: home, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws { try FileManager.default.removeItem(at: base) }

    /// A file under the test folder, `seconds` after 1970. Returns its path.
    @discardableResult private func file(_ path: String, _ seconds: TimeInterval = 0) throws -> String {
        let url = base.appendingPathComponent(path)
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data("secret contents".utf8).write(to: url)
        try FileManager.default.setAttributes([.modificationDate: Date(timeIntervalSince1970: seconds)], ofItemAtPath: url.path)
        return url.path
    }

    private func core(_ searcher: FakeFileSearch, timeout: Duration = .seconds(5)) throws -> FileFindCore {
        FileFindCore(searcher: searcher, home: home, timeout: timeout,
                     timeZone: try XCTUnwrap(TimeZone(secondsFromGMT: 0)))
    }

    private func rows(_ answer: [String: Any]) -> [String] {
        (answer["files"] as? [[String: String]] ?? []).map { "\($0["untrusted_folder"] ?? "")|\($0["untrusted_name"] ?? "")" }
    }

    func testAsksOnlyTheFourFoldersAndAnswersNewestFirstWithoutContents() async throws {
        let searcher = FakeFileSearch()
        searcher.hits = FileSearchHits(paths: [
            try file("home/Desktop/invoice-a.pdf", 60), try file("home/Documents/Taxes/invoice-b.pdf", 180),
            try file("home/Downloads/invoice-c.pdf", 120), try file("home/Pictures/invoice-d.png", 0)
        ])
        let answer = try await core(searcher).find(["query": "  invoice "])
        XCTAssertEqual(searcher.asked.map(\.name), ["invoice"])
        XCTAssertEqual(searcher.asked.first?.folders.map(\.lastPathComponent), FileFindCore.folders)
        XCTAssertEqual(rows(answer), ["Documents/Taxes|invoice-b.pdf", "Downloads|invoice-c.pdf",
                                      "Desktop|invoice-a.pdf", "Pictures|invoice-d.png"])
        let first = try XCTUnwrap((answer["files"] as? [[String: String]])?.first)
        XCTAssertEqual(first.keys.sorted(), ["modified", "untrusted_folder", "untrusted_name"])
        XCTAssertEqual(first["modified"], "1970-01-01T00:03:00")
        XCTAssertEqual(answer["more"] as? Bool, false)
        XCTAssertNil(answer["not_searched"])
    }

    func testSkipsOutsideHiddenPackageInsidesFoldersAndLinksLeadingOut() async throws {
        let kept = try file("home/Downloads/report.txt", 10)
        var paths = [
            kept,
            try file("home/Movies/report.txt"), try file("home/report.txt"), try file("elsewhere/report.txt"),
            try file("home/Downloads/.report.txt"), try file("home/Documents/.secret/report.txt"),
            try file("home/Documents/Tool.app/Contents/report.txt"), try file("home/Desktop/report\nnow.txt"),
            home.appendingPathComponent("Downloads/../Movies/report.txt").path,
            home.appendingPathComponent("Downloads/gone-report.txt").path,
            home.appendingPathComponent("Documents").path
        ]
        let out = home.appendingPathComponent("Downloads/out-report.txt").path
        try FileManager.default.createSymbolicLink(atPath: out, withDestinationPath: base.appendingPathComponent("elsewhere/report.txt").path)
        let folder = home.appendingPathComponent("Downloads/linked").path
        try FileManager.default.createSymbolicLink(atPath: folder, withDestinationPath: base.appendingPathComponent("elsewhere").path)
        let inside = home.appendingPathComponent("Desktop/in-report.txt").path
        try FileManager.default.createSymbolicLink(atPath: inside, withDestinationPath: kept)
        paths += [out, folder + "/report.txt", inside]
        let searcher = FakeFileSearch()
        searcher.hits = FileSearchHits(paths: paths)
        let answer = try await core(searcher).find(["query": "report"])
        XCTAssertEqual(rows(answer), ["Downloads|report.txt"], "a link that stays inside is the file it leads to")
    }

    func testReturnsAtMostTwentyAndSaysThereAreMore() async throws {
        let searcher = FakeFileSearch()
        // Oldest first, to show that the order of the answer does not come from the searcher.
        searcher.hits = FileSearchHits(paths: try (0..<25).map { try file("home/Downloads/n\($0).txt", TimeInterval($0)) })
        let answer = try await core(searcher).find(["query": "n"])
        XCTAssertEqual(rows(answer), (5..<25).reversed().map { "Downloads|n\($0).txt" })
        XCTAssertEqual(answer["more"] as? Bool, true)
    }

    func testRefusesBadArgumentsBeforeSearching() async throws {
        let searcher = FakeFileSearch()
        let core = try core(searcher)
        let bad: [[String: Any]] = [
            [:], ["query": ""], ["query": " \n"], ["query": 5], ["query": "a", "folder": "/"],
            ["query": String(repeating: "a", count: 201)], ["query": String(repeating: "\u{754C}", count: 67)]
        ]
        for args in bad {
            do { _ = try await core.find(args); XCTFail("\(args)") } catch {}
        }
        XCTAssertTrue(searcher.asked.isEmpty)
        _ = try await core.find(["query": String(repeating: "a", count: 200)])
        XCTAssertEqual(searcher.asked.count, 1)
    }

    func testFailuresRefusalsAndASlowSearchAreData() async throws {
        let searcher = FakeFileSearch()
        searcher.fails = true
        let failed = try await core(searcher).find(["query": "a"])
        XCTAssertEqual(failed["error"] as? String, "Unavailable")
        searcher.fails = false
        searcher.hangs = true
        let slow = try await core(searcher, timeout: .milliseconds(50)).find(["query": "a"])
        XCTAssertEqual(slow["error"] as? String, "TimedOut")
        searcher.hangs = false
        searcher.hits = FileSearchHits(paths: [], closed: ["Documents"])
        let partly = try await core(searcher).find(["query": "a"])
        XCTAssertEqual(partly["not_searched"] as? [String], ["Documents"])
        searcher.hits = FileSearchHits(paths: [], closed: FileFindCore.folders)
        let closed = try await core(searcher).find(["query": "a"])
        XCTAssertEqual(closed["error"] as? String, "NotAllowed")
    }

    func testIsOffUntilThePersonTurnsItOn() {
        XCTAssertFalse(FileFindCore.descriptor.enabledByDefault)
    }
}
