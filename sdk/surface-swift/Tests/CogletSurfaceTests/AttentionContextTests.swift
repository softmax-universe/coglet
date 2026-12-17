import Foundation
import XCTest
import CogletSurface

final class AttentionContextTests: XCTestCase {
    typealias A = AttentionContext
    func f(_ text: String, _ tokens: UInt64? = nil) -> A.Fragment {
        A.Fragment(text, tokens: tokens ?? UInt64(text.utf8.count))
    }
    func context(recent: UInt64 = 24_000_000, bytes: Int = 512, tokens: UInt64 = 512,
                 count: Int = 24, notes: Int = 3, noteBytes: Int = 64, noteTokens: UInt64 = 64) throws -> A {
        try A(limits: .init(recentMicroseconds: recent, recentBytes: bytes, recentTokens: tokens,
                            recentMax: count, notesMax: notes, noteBytes: noteBytes, noteTokens: noteTokens),
              system: f("SYSTEM\n"), presence: f("PRESENCE\n"))
    }
    @discardableResult
    func begin(_ a: inout A, _ time: UInt64) throws -> A.Snapshot {
        guard case let .summarize(snapshot) = try a.apply(at: time, .begin) else {
            throw A.Refusal.noCompletedPrefix
        }
        return snapshot
    }
    func refused(_ a: inout A, at time: UInt64, _ input: A.Input, _ error: A.Refusal,
                 file: StaticString = #filePath, line: UInt = #line) {
        let before = a
        XCTAssertThrowsError(try a.apply(at: time, input), file: file, line: line) {
            XCTAssertEqual($0 as? A.Refusal, error, file: file, line: line)
        }
        XCTAssertEqual(a, before, "Refusal changed state", file: file, line: line)
    }

    // Executable caller usage: append -> capture -> delayed completion -> persist
    // oldest -> acknowledge the exact pair. No provider/scheduler/memory is called.
    func testRolloverRequiresAcknowledgment() throws {
        var a = try context(notes: 1)
        try a.apply(at: 1, .event(f("old\n"), completed: true))
        let first = try begin(&a, 1)
        try a.apply(at: 1, .note(generation: first.generation, fragment: f("NOTE 1\n")))
        let oldest = a.notes[0]
        try a.apply(at: 2, .event(f("raw\n"), completed: true))
        let second = try begin(&a, 2)
        guard case let .awaitingAcknowledgment(eviction) = try a.apply(
            at: 2, .note(generation: second.generation, fragment: f("NOTE 2\n"))) else {
            return XCTFail("Expected pending replacement")
        }
        XCTAssertEqual(eviction.oldest, oldest)
        XCTAssertEqual(a.prompt.text, "SYSTEM\nPRESENCE\nNOTE 1\nraw\n")
        for time in 3...500 {
            try a.apply(at: UInt64(time), .event(f("later\n"), completed: true))
            refused(&a, at: UInt64(time), .begin, .busy)
            XCTAssertEqual(a.notes, [oldest])
            XCTAssertEqual(a.eviction, eviction)
            XCTAssertLessThanOrEqual(a.recentSequences.count, 24)
        }
        refused(&a, at: 501, .acknowledge(evictedGeneration: 99, replacementGeneration: 2), .acknowledgmentMismatch)
        refused(&a, at: 501, .acknowledge(evictedGeneration: 1, replacementGeneration: 99), .acknowledgmentMismatch)
        refused(&a, at: 501, .note(generation: 2, fragment: f("duplicate")), .staleGeneration)
        // Caller has now persisted eviction.oldest successfully. No false/timeout
        // input is needed: withholding this input retains the unpersisted note.
        let newer = a.recentSequences
        try a.apply(at: 501, .acknowledge(evictedGeneration: eviction.oldest.generation,
                                         replacementGeneration: eviction.replacement.generation))
        XCTAssertEqual(a.notes, [eviction.replacement])
        XCTAssertEqual(a.recentSequences, newer)
        XCTAssertNil(a.eviction)
        refused(&a, at: 502, .acknowledge(evictedGeneration: 1, replacementGeneration: 2), .acknowledgmentMismatch)
    }

    func testLateNotePreservesNewEvents() throws {
        var a = try context()
        try a.apply(at: 1, .event(f("old\n"), completed: true))
        try a.apply(at: 2, .event(f("partial\n"), completed: false))
        try a.apply(at: 2, .event(f("not a prefix\n"), completed: true))
        let snapshot = try begin(&a, 2)
        XCTAssertEqual(snapshot.first, 1)
        XCTAssertEqual(snapshot.through, 1)
        XCTAssertEqual(snapshot.prompt.text, "old\n")
        refused(&a, at: 3, .begin, .busy)
        refused(&a, at: 3, .note(generation: 99, fragment: f("stale")), .staleGeneration)
        try a.apply(at: 3, .event(f("later\n"), completed: true))
        try a.apply(at: 4, .note(generation: snapshot.generation, fragment: f("NOTE 1\n")))
        XCTAssertEqual(a.recentSequences, [2, 3, 4])
        XCTAssertEqual(a.prompt.text, "SYSTEM\nPRESENCE\nNOTE 1\npartial\nnot a prefix\nlater\n")
        refused(&a, at: 5, .note(generation: snapshot.generation, fragment: f("duplicate")), .staleGeneration)
        refused(&a, at: 5, .begin, .noCompletedPrefix)
        // A flight can outlive all of its captured events; no newer event is reset.
        var expired = try context(recent: 10)
        try expired.apply(at: 0, .event(f("old"), completed: true))
        let old = try begin(&expired, 0)
        try expired.apply(at: 11, .event(f("new"), completed: true))
        try expired.apply(at: 12, .note(generation: old.generation, fragment: f("summary")))
        XCTAssertEqual(expired.recentSequences, [2])
    }

    func testLimitsRefuseAtomically() throws {
        var a = try context(recent: 10, bytes: 4, tokens: 4, count: 2, noteBytes: 4, noteTokens: 4)
        refused(&a, at: 100, .event(f("", 1), completed: true), .invalidFragment)
        refused(&a, at: 100, .event(f("x", 0), completed: true), .invalidFragment)
        refused(&a, at: 100, .event(f("x", 8193), completed: true), .invalidFragment)
        refused(&a, at: 100, .event(f(String(repeating: "x", count: 8193)), completed: true), .invalidFragment)
        try a.apply(at: 1, .event(f("éé", 4), completed: true))
        refused(&a, at: 100, .event(f("ééx", 4), completed: true), .capacity)
        refused(&a, at: 100, .event(f("x", 5), completed: true), .capacity)
        XCTAssertEqual(a.now, 1)
        XCTAssertEqual(a.recentSequences, [1])
        try a.apply(at: 11, .prompt) // exact inclusive TTL
        XCTAssertEqual(a.recentSequences, [1])
        refused(&a, at: 10, .prompt, .backwardsTime)
        try a.apply(at: 12, .prompt)
        XCTAssertTrue(a.recentSequences.isEmpty)
        refused(&a, at: 13, .begin, .noCompletedPrefix)
        try a.apply(at: 12, .event(f("x", 1), completed: true))
        let snapshot = try begin(&a, 12)
        refused(&a, at: 100, .note(generation: snapshot.generation, fragment: f("ééx", 4)), .capacity)
        refused(&a, at: 100, .note(generation: snapshot.generation, fragment: f("x", 5)), .capacity)
        try a.apply(at: 12, .note(generation: snapshot.generation, fragment: f("éé", 4)))
        XCTAssertEqual(a.prompt.tokens, 20)
        // Each independent sliding constraint evicts oldest, not the whole window.
        for (bytes, tokens, count) in [(4, UInt64(100), 10), (100, 4, 10), (100, 100, 2)] {
            var b = try context(bytes: bytes, tokens: tokens, count: count)
            for t in 1...3 { try b.apply(at: UInt64(t), .event(f("é", 2), completed: true)) }
            XCTAssertEqual(b.recentSequences, [2, 3])
        }
        let valid = A.Limits(recentMicroseconds: 1, recentBytes: 1, recentTokens: 1,
                             recentMax: 1, notesMax: 1, noteBytes: 1, noteTokens: 1)
        XCTAssertNoThrow(try A(limits: valid, system: f(String(repeating: "x", count: 8192), 8192), presence: f("p")))
        for limits in [
            A.Limits(recentMicroseconds: 0, recentBytes: 1, recentTokens: 1, recentMax: 1, notesMax: 1, noteBytes: 1, noteTokens: 1),
            A.Limits(recentMicroseconds: 3_600_000_001, recentBytes: 32769, recentTokens: 32769, recentMax: 257, notesMax: 33, noteBytes: 2049, noteTokens: 2049),
            A.Limits(recentMicroseconds: 1, recentBytes: -1, recentTokens: 0, recentMax: 0, notesMax: 0, noteBytes: 0, noteTokens: 0)
        ] { XCTAssertThrowsError(try A(limits: limits, system: f("s"), presence: f("p"))) }
        XCTAssertThrowsError(try A(limits: valid, system: f("", 1), presence: f("p")))
        try a.apply(at: UInt64.max, .prompt)
        XCTAssertTrue(a.recentSequences.isEmpty)
    }

    func testCommonRustVectors() throws {
        let file = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Fixtures/attention-vectors.json")
        let rows = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: file)) as? [[String: Any]])
        var a = try context()
        for row in rows {
            let time = try XCTUnwrap(row["at"] as? UInt64)
            let input = try XCTUnwrap(row["input"] as? [String: Any])
            let expected = try XCTUnwrap(row["output"] as? [String: Any])
            let op = try XCTUnwrap(input["op"] as? String)
            func fragment() throws -> A.Fragment {
                let f = try XCTUnwrap(input["fragment"] as? [String: Any])
                return A.Fragment(try XCTUnwrap(f["text"] as? String), tokens: try XCTUnwrap(f["tokens"] as? UInt64))
            }
            let command: A.Input
            switch op {
            case "event": command = .event(try fragment(), completed: try XCTUnwrap(input["completed"] as? Bool))
            case "begin": command = .begin
            case "note": command = .note(generation: try XCTUnwrap(input["generation"] as? UInt64), fragment: try fragment())
            case "prompt": command = .prompt
            default: return XCTFail("Unknown common vector")
            }
            let out = try a.apply(at: time, command)
            switch out {
            case let .event(sequence):
                XCTAssertEqual(expected["kind"] as? String, "event")
                XCTAssertEqual(sequence, expected["seq"] as? UInt64)
            case let .summarize(snapshot):
                XCTAssertEqual(expected["kind"] as? String, "summarize")
                XCTAssertEqual(snapshot.generation, expected["generation"] as? UInt64)
                XCTAssertEqual(snapshot.first, expected["first"] as? UInt64)
                XCTAssertEqual(snapshot.through, expected["through"] as? UInt64)
                XCTAssertEqual(Array(snapshot.prompt.text.utf8), Array(try XCTUnwrap(expected["prompt"] as? String).utf8))
            case let .noted(generation):
                XCTAssertEqual(expected["kind"] as? String, "noted")
                XCTAssertEqual(generation, expected["generation"] as? UInt64)
            case let .prompt(prompt):
                XCTAssertEqual(expected["kind"] as? String, "prompt")
                XCTAssertEqual(Array(prompt.text.utf8), Array(try XCTUnwrap(expected["text"] as? String).utf8))
                XCTAssertEqual(prompt.tokens, expected["tokens"] as? UInt64)
            default: XCTFail("Unexpected common output")
            }
            XCTAssertEqual(Array(a.prompt.text.utf8), Array(try XCTUnwrap(row["prompt"] as? String).utf8))
            XCTAssertEqual(a.prompt.tokens, row["tokens"] as? UInt64)
            XCTAssertEqual(a.recentSequences, row["recent"] as? [UInt64])
            XCTAssertEqual(a.notes.map(\.generation), row["notes"] as? [UInt64])
        }
    }

    func testTwoHourReplayBoundedPrompts() throws {
        struct Recorded: Codable { let time: UInt64; let input: A.Input }
        var trace: [Recorded] = []
        var live = try context()
        var outputs: [A.Output] = []
        func send(_ time: UInt64, _ input: A.Input) throws {
            trace.append(Recorded(time: time, input: input))
            outputs.append(try live.apply(at: time, input))
        }
        for second in 0..<7200 {
            let now = UInt64(second) * 1_000_000
            try send(now, .event(f("voice event\n"), completed: true))
            if second % 12 == 0 {
                try send(now, .begin)
                guard case let .summarize(snapshot) = outputs.last else { return XCTFail("Missing snapshot") }
                for d in 1...3 { try send(now + UInt64(d), .event(f("during note\n"), completed: true)) }
                try send(now + 4, .note(generation: snapshot.generation, fragment: f("I kept the goal.\n")))
                if let eviction = live.eviction {
                    try send(now + 5, .acknowledge(evictedGeneration: eviction.oldest.generation,
                                                 replacementGeneration: eviction.replacement.generation))
                }
            }
            try send(now + 6, .prompt)
            XCTAssertTrue(live.prompt.text.hasPrefix("SYSTEM\nPRESENCE\n"))
            XCTAssertLessThanOrEqual(live.prompt.text.utf8.count, 16 + 3 * 64 + 512)
            XCTAssertLessThanOrEqual(live.prompt.tokens, 16 + 3 * 64 + 512)
            XCTAssertLessThanOrEqual(live.notes.count, 3)
            XCTAssertLessThanOrEqual(live.recentSequences.count, 24)
        }
        // Freeze supplied inputs, not reconstructed service answers or wall clocks.
        let frozen = try JSONEncoder().encode(trace)
        let decoded = try JSONDecoder().decode([Recorded].self, from: frozen)
        var replay = try context()
        let observed = try decoded.map { try replay.apply(at: $0.time, $0.input) }
        XCTAssertEqual(observed, outputs)
        XCTAssertEqual(replay, live)
    }
}
