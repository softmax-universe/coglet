import XCTest
import CogletSurface

final class RunCompactionTests: XCTestCase {
    private func batch(_ id: String, _ cost: UInt32 = 1, seq: UInt64 = 0) -> RunCompactionBatch {
        RunCompactionBatch(runID: id, seq: seq, cost: cost)
    }

    func testNeverSplitAndInputUnchanged() throws {
        let input = [batch("a", 3), batch("a", 4), batch("b", 2), batch("b", 3), batch("c", 1)]
        let before = input.map { (Array($0.runID.utf8), $0.seq, $0.cost) }
        for kept in 1...5 {
            for budget in 0...15 {
                let cut = try RunCompaction.selectCut(input, runsKept: UInt(kept), budget: UInt64(budget))
                XCTAssertTrue([0, 2, 4].contains(cut))
                XCTAssertEqual(input[cut...].last?.runID, "c")
                XCTAssertLessThanOrEqual(Set(input[cut...].map(\.runID)).count, kept)
            }
        }
        for (index, original) in before.enumerated() {
            XCTAssertEqual(Array(input[index].runID.utf8), original.0)
            XCTAssertEqual(input[index].seq, original.1)
            XCTAssertEqual(input[index].cost, original.2)
        }
    }

    func testNewestOversizedAndNoSkippingOlderRuns() throws {
        let input = [batch("a", 0), batch("b", 9), batch("c", 5), batch("c", 6)]
        XCTAssertEqual(try RunCompaction.selectCut(input, runsKept: 3, budget: 0), 2)
        XCTAssertEqual(try RunCompaction.selectCut(input, runsKept: 3, budget: 11), 2)
        XCTAssertEqual(try RunCompaction.selectCut(input, runsKept: 3, budget: 20), 0)
        XCTAssertEqual(try RunCompaction.selectCut([batch("only", .max), batch("only", .max)],
                                                 runsKept: 1, budget: 0), 0)
    }

    func testExactBudgetAndRunLimits() throws {
        let input = [batch("a", 3), batch("a", 4), batch("b", 2), batch("b", 3), batch("c", 1)]
        XCTAssertEqual(try RunCompaction.selectCut(input, runsKept: 3, budget: 13), 0)
        XCTAssertEqual(try RunCompaction.selectCut(input, runsKept: 3, budget: 12), 2)
        XCTAssertEqual(try RunCompaction.selectCut(input, runsKept: 2, budget: 6), 2)
        XCTAssertEqual(try RunCompaction.selectCut(input, runsKept: 2, budget: 5), 4)
        XCTAssertEqual(try RunCompaction.selectCut(input, runsKept: 1, budget: .max), 4)
        XCTAssertEqual(try RunCompaction.selectCut(input, runsKept: .max, budget: .max), 0)
        XCTAssertEqual(try RunCompaction.selectCut([batch("a", 0), batch("b", 0)],
                                                 runsKept: 2, budget: 0), 0)
    }

    func testEmptyAndInvalidPolicy() throws {
        XCTAssertEqual(try RunCompaction.selectCut([], runsKept: 1, budget: 0), 0)
        XCTAssertThrowsError(try RunCompaction.selectCut([], runsKept: 0, budget: .max)) {
            XCTAssertEqual($0 as? RunCompactionError, .invalidRunsKept)
        }
        XCTAssertThrowsError(try RunCompaction.selectCut([batch("ok")], runsKept: 0, budget: 0)) {
            XCTAssertEqual($0 as? RunCompactionError, .invalidRunsKept)
        }
    }

    func testBatchAndArithmeticBounds() throws {
        let input = (0..<8192).map { batch("r\($0)", .max, seq: .max) }
        XCTAssertEqual(try RunCompaction.selectCut(input, runsKept: .max, budget: .max), 0)
        let total = UInt64(UInt32.max) * 8192
        XCTAssertEqual(try RunCompaction.selectCut(input, runsKept: 8192, budget: total), 0)
        XCTAssertEqual(try RunCompaction.selectCut(input, runsKept: 8192, budget: total - 1), 1)
        XCTAssertThrowsError(try RunCompaction.selectCut(input + [batch("extra")], runsKept: 1, budget: 0)) {
            XCTAssertEqual($0 as? RunCompactionError, .tooManyBatches)
        }
        // seq is opaque, not an ordering constraint (Rust does not read it).
        XCTAssertEqual(try RunCompaction.selectCut([batch("a", seq: .max), batch("a", seq: 0),
                                                   batch("a", seq: 0)], runsKept: 1, budget: 0), 0)
    }

    func testInvalidIDsEvenInDiscardedPrefix() throws {
        let invalid = ["", String(repeating: "a", count: 129), String(repeating: "é", count: 65),
                       "a\u{0}b", "\n", "\u{1f}", "\u{7f}", "\u{80}", "\u{9f}"]
        for id in invalid {
            XCTAssertThrowsError(try RunCompaction.selectCut([batch(id), batch("new")],
                                                              runsKept: 1, budget: 0)) {
                XCTAssertEqual($0 as? RunCompactionError, .invalidRunID)
            }
        }
        // Rust char::is_control is Cc, not all invisible/format characters.
        for id in [String(repeating: "a", count: 128), String(repeating: "é", count: 64),
                   " ", "\u{a0}", "\u{200d}", "\u{2028}"] {
            XCTAssertEqual(try RunCompaction.selectCut([batch(id)], runsKept: 1, budget: 0), 0)
        }
    }

    func testInterleavedAndByteExactUnicodeIDs() throws {
        for ids in [["a", "b", "a"], ["a", "a", "b", "c", "b"]] {
            XCTAssertThrowsError(try RunCompaction.selectCut(ids.map { batch($0) }, runsKept: 1, budget: 0)) {
                XCTAssertEqual($0 as? RunCompactionError, .interleavedRunID)
            }
        }
        // Swift String equality coalesces these; Rust str equality does not.
        let composed = "\u{e9}"
        let decomposed = "e\u{301}"
        XCTAssertEqual(try RunCompaction.selectCut([batch(composed), batch(decomposed)],
                                                 runsKept: 1, budget: .max), 1)
        XCTAssertThrowsError(try RunCompaction.selectCut([batch(composed), batch(decomposed), batch(composed)],
                                                          runsKept: 3, budget: .max)) {
            XCTAssertEqual($0 as? RunCompactionError, .interleavedRunID)
        }
    }

    func testRustReferenceParity() throws {
        // Frozen output of sdk/memory/src/diary.rs select_cut for the matrix below.
        // Rows: runsKept 1...4. Columns: budgets 0,1,5,6,8,9,10,UInt64.max.
        let expected = [
            [5, 5, 5, 5, 5, 5, 5, 5],
            [5, 5, 3, 3, 3, 3, 3, 3],
            [5, 5, 3, 3, 1, 1, 1, 1],
            [5, 5, 3, 3, 1, 0, 0, 0]
        ]
        let input = [batch("a", 1), batch("b", 2), batch("b", 3),
                     batch("c", 1), batch("c", 2), batch("d", 0)]
        let budgets: [UInt64] = [0, 1, 5, 6, 8, 9, 10, .max]
        for kept in 1...4 {
            for (column, budget) in budgets.enumerated() {
                XCTAssertEqual(try RunCompaction.selectCut(input, runsKept: UInt(kept), budget: budget),
                               expected[kept - 1][column])
            }
        }
    }

    func testExhaustiveSmallSuffixOracle() throws {
        // Independent forward search: oldest suffix satisfying both limits wins.
        for a in 0...3 {
            for b in 0...3 {
                for c in 0...3 {
                    let costs = [UInt64(a), UInt64(b), UInt64(c)]
                    let input = [batch("a", UInt32(a)), batch("a", 0),
                                 batch("b", UInt32(b)), batch("c", UInt32(c)), batch("c", 0)]
                    for kept in 1...4 {
                        for budget in UInt64(0)...10 {
                            let run = (0..<3).first {
                                3 - $0 <= kept && costs[$0...].reduce(0, +) <= budget
                            } ?? 2
                            XCTAssertEqual(try RunCompaction.selectCut(input, runsKept: UInt(kept), budget: budget),
                                           [0, 2, 3][run])
                        }
                    }
                }
            }
        }
    }
}
