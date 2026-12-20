import Foundation
import XCTest
import CogletSurface

final class NarratorDiaryTests: XCTestCase {
    typealias Diary = NarratorDiary

    // Frozen from sdk/memory/src/diary.rs at f6463fff via an independent Rust executable.
    // Includes 2^53+1, u64::MAX, non-normalized UTF-8, quote, slash and backslash.
    private let rustJSONL = #"{"index":0,"run_id":"r1","coglet":"builder","at_ms":0,"text":"I finished run r1 in builder: opened PR 12; waited on CI.","digest":"e1c64a7c0bab7980"}"# + "\n" +
        #"{"index":1,"run_id":"é/\"\\","coglet":"工","at_ms":9007199254740993,"text":"I failed in run é/\"\\ in 工: café; é / 🦀.","digest":"a20b221ce3f373b4"}"# + "\n" +
        #"{"index":2,"run_id":"last","coglet":"c","at_ms":18446744073709551615,"text":"I was cancelled during run last in c: nothing notable.","digest":"a88c1ee2b38475fa"}"# + "\n"
    private let rustInjection = #"{"first":1,"count":2,"head_digest":"a88c1ee2b38475fa","text_digest":"12068e59f6482840"}"#
    private let rustEmpty = #"{"first":0,"count":0,"head_digest":"","text_digest":"a8c7f832281a39c5"}"#
    private let rustText = "- [#1 t=9007199254740993] I failed in run é/\"\\ in 工: café; e\u{301} / 🦀.\n" +
        "- [#2 t=18446744073709551615] I was cancelled during run last in c: nothing notable.\n"

    private func run(_ id: String = "next", _ time: UInt64 = 5, _ facts: [String] = ["x"],
                     coglet: String = "c") -> Diary.RunCompletion {
        .init(runID: id, coglet: coglet, outcome: .completed, atMS: time, facts: facts)
    }
    private func vectors() throws -> Diary {
        var diary = Diary()
        try diary.recordRun(.init(runID: "r1", coglet: "builder", outcome: .completed,
            atMS: 0, facts: ["opened PR 12", "waited on CI"]))
        try diary.recordRun(.init(runID: "é/\"\\", coglet: "工", outcome: .failed,
            atMS: 9_007_199_254_740_993, facts: ["café", "e\u{301} / 🦀"]))
        try diary.recordRun(.init(runID: "last", coglet: "c", outcome: .cancelled,
            atMS: .max, facts: []))
        return diary
    }

    func testRustVectors() throws {
        let diary = try vectors()
        XCTAssertEqual(diary.encode(), Data(rustJSONL.utf8))
        XCTAssertEqual(try Diary.parse(Data(rustJSONL.utf8)).encode(), Data(rustJSONL.utf8))
        XCTAssertEqual(diary.entries.map(\.digest), ["e1c64a7c0bab7980", "a20b221ce3f373b4", "a88c1ee2b38475fa"])
        let selected = diary.injectRecent(2)
        XCTAssertEqual(Data(selected.text.utf8), Data(rustText.utf8))
        XCTAssertEqual(selected.injection.encode(), Data(rustInjection.utf8))
        XCTAssertEqual(try Diary.Injection.parse(Data(rustInjection.utf8)).encode(), Data(rustInjection.utf8))
        XCTAssertEqual(Diary().injectRecent(50).injection.encode(), Data(rustEmpty.utf8))
        XCTAssertEqual(try Diary.narrate(.init(runID: "r", coglet: "c", outcome: .failed,
            atMS: 0, facts: [])), "I failed in run r in c: nothing notable.")
    }

    func testAtomicRefusals() throws {
        var diary = Diary()
        try diary.recordRun(run("first"))
        let snapshot = diary.encode()
        let invalid = [
            run("first", 6), run("back", 4), run(""), run("\n"), run(String(repeating: "é", count: 65)),
            run(coglet: ""), run(coglet: "a\u{85}"), run(coglet: String(repeating: "🦀", count: 33)),
            run("bad", 5, [""]), run("bad", 5, ["line\nbreak"]), run("bad", 5, ["\u{7f}"]),
            run("bad", 5, [String(repeating: "é", count: 129)]),
            run("bad", 5, Array(repeating: "x", count: 17)),
            run("bad", 5, Array(repeating: String(repeating: "a", count: 256), count: 8))
        ]
        for value in invalid {
            XCTAssertThrowsError(try diary.recordRun(value))
            XCTAssertEqual(diary.encode(), snapshot)
        }
        // Assignment of a parse result also remains atomic on every refusal.
        let canonical = Data(rustJSONL.utf8)
        let corrupt: [Data] = [
            canonical.dropLast(), Data([0xff, 10]), Data("\n".utf8),
            Data(rustJSONL.replacingOccurrences(of: "opened", with: "closed").utf8),
            Data(rustJSONL.replacingOccurrences(of: "\"index\":0", with: "\"index\":00").utf8),
            Data(rustJSONL.replacingOccurrences(of: "\"at_ms\":0", with: "\"at_ms\":-0").utf8),
            Data(rustJSONL.replacingOccurrences(of: "\"at_ms\":0", with: "\"at_ms\":0.0").utf8),
            Data(rustJSONL.replacingOccurrences(of: "\"at_ms\":0", with: "\"at_ms\":true").utf8),
            Data(rustJSONL.replacingOccurrences(of: "18446744073709551615", with: "18446744073709551616").utf8),
            Data(rustJSONL.replacingOccurrences(of: "{\"index\":0", with: "{\"extra\":0,\"index\":0").utf8),
            Data(rustJSONL.replacingOccurrences(of: "{\"index\":0", with: "{\"index\":0,\"index\":0").utf8),
            Data(rustJSONL.replacingOccurrences(of: "café", with: "caf\\u00e9").utf8),
            Data(rustJSONL.replacingOccurrences(of: ":0,", with: ": 0,").utf8),
            Data(rustJSONL.replacingOccurrences(of: "\n", with: "\r\n").utf8),
            Data((String(repeating: "x", count: Diary.maxLineBytes + 1) + "\n").utf8),
            Data(repeating: 32, count: Diary.maxJSONLBytes + 1)
        ]
        for bytes in corrupt {
            XCTAssertThrowsError(try { diary = try Diary.parse(bytes) }())
            XCTAssertEqual(diary.encode(), snapshot)
        }
        // Byte-exact identifiers, not Swift's canonical-equivalence String equality.
        try diary.recordRun(run("é"))
        try diary.recordRun(run("e\u{301}"))
        XCTAssertEqual(diary.entries.count, 3)
        XCTAssertEqual(try Diary.parse(diary.encode()).entries.count, 3)
    }

    func testBoundsAndSelection() throws {
        var diary = Diary()
        let id = String(repeating: "é", count: 64)
        try diary.recordRun(run(id, 0, [String(repeating: "🦀", count: 64)]))
        // Exactly 2048 narrated UTF-8 bytes, then one byte over.
        let overhead = try Diary.narrate(run("edge", 0, ["x"])).utf8.count - 1
        let count = 2048 - overhead - 7 * 2 // seven '; ' separators
        let facts = (0..<8).map { i in String(repeating: "x", count: count / 8 + (i < count % 8 ? 1 : 0)) }
        XCTAssertEqual(try Diary.narrate(run("edge", 0, facts)).utf8.count, 2048)
        try diary.recordRun(run("edge", 0, facts))
        var tooLong = facts
        tooLong[0] += "x"
        let snapshot = diary.encode()
        XCTAssertThrowsError(try diary.recordRun(run("edge", 0, tooLong)))
        XCTAssertEqual(diary.encode(), snapshot)
        for i in 2..<Diary.maxEntries { try diary.recordRun(run("r\(i)", UInt64(i), [])) }
        let full = diary.encode()
        XCTAssertThrowsError(try diary.recordRun(run("overflow", .max)))
        XCTAssertEqual(diary.encode(), full)
        XCTAssertEqual(try Diary.parse(full).encode(), full)
        XCTAssertThrowsError(try Diary.parse(full + Data("{}\n".utf8)))
        XCTAssertEqual(diary.recent(Int.max).count, 50)
        XCTAssertEqual(diary.recent(2).map(\.index), [4094, 4095])
        XCTAssertTrue(diary.recent(Int.min).isEmpty)
        XCTAssertTrue(diary.recent(0).isEmpty)
    }

    func testFrozenReplay() throws {
        var diary = try vectors()
        let recorded = try Diary.Injection.parse(Data(rustInjection.utf8))
        let original = diary.encode()
        try diary.recordRun(run("later", .max, ["later work"]))
        XCTAssertEqual(Data(try diary.replay(recorded).utf8), Data(rustText.utf8))
        XCTAssertEqual(Data(try Diary.parse(original).replay(recorded).utf8), Data(rustText.utf8))
        XCTAssertThrowsError(try Diary().replay(recorded))
        var modified = Diary()
        try modified.recordRun(run("r1", 0, ["different"]))
        try modified.recordRun(run("r2", 1))
        try modified.recordRun(run("r3", 2))
        XCTAssertThrowsError(try modified.replay(recorded))
        for bad in [
            Diary.Injection(first: .max, count: 1, headDigest: recorded.headDigest, textDigest: recorded.textDigest),
            .init(first: 1, count: .max, headDigest: recorded.headDigest, textDigest: recorded.textDigest),
            .init(first: 1, count: 2, headDigest: "0000000000000000", textDigest: recorded.textDigest),
            .init(first: 1, count: 2, headDigest: recorded.headDigest, textDigest: "0000000000000000")
        ] { XCTAssertThrowsError(try diary.replay(bad)) }
        let empty = try Diary.Injection.parse(Data(rustEmpty.utf8))
        XCTAssertEqual(try diary.replay(empty), "")
        let shiftedEmpty = rustEmpty.replacingOccurrences(of: "\"first\":0", with: "\"first\":1")
        XCTAssertThrowsError(try Diary.Injection.parse(Data(shiftedEmpty.utf8)))
        XCTAssertThrowsError(try diary.replay(.init(first: 1, count: 0,
            headDigest: "", textDigest: empty.textDigest)))
        for bad in [rustInjection + "\n", rustInjection + " ",
                    rustInjection.replacingOccurrences(of: "\"count\":2", with: "\"count\":2e0"),
                    rustInjection.replacingOccurrences(of: "\"first\":1", with: "\"first\":18446744073709551616"),
                    rustInjection.replacingOccurrences(of: "12068e59f6482840", with: "UPPERCASE") ] {
            XCTAssertThrowsError(try Diary.Injection.parse(Data(bad.utf8)))
        }
        XCTAssertEqual(recorded.encode(), Data(rustInjection.utf8))
    }
}
