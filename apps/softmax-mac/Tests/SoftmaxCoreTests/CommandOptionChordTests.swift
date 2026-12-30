import XCTest
@testable import SoftmaxCore

final class CommandOptionChordTests: XCTestCase {
    private let command = CommandOptionChord.command
    private let option = CommandOptionChord.option

    func testEitherOrderSideAndReleaseOrderFiresOnlyOnce() {
        for cmd in [54, 55] {
            for opt in [58, 61] {
                for commandFirst in [true, false] {
                    for commandReleasedFirst in [true, false] {
                        var chord = CommandOptionChord()
                        let first = commandFirst ? cmd : opt
                        let second = commandFirst ? opt : cmd
                        XCTAssertEqual(chord.receive(code: first, flags: commandFirst ? command : option), .none)
                        XCTAssertEqual(chord.receive(code: second, flags: command | option | 0x78), .none)
                        XCTAssertTrue(chord.suppressesTalk)
                        XCTAssertEqual(chord.receive(code: commandReleasedFirst ? cmd : opt,
                            flags: commandReleasedFirst ? option : command), .type)
                        XCTAssertEqual(chord.receive(code: commandReleasedFirst ? opt : cmd, flags: 0), .none)
                        XCTAssertEqual(chord.receive(code: opt, flags: 0), .none)
                        XCTAssertFalse(chord.suppressesTalk)
                    }
                }
            }
        }
    }

    func testKeyAndClickCancelUntilFullRelease() {
        // All keyDowns and all three mouse-down kinds use interrupt in the adapter.
        for beforeOverlap in [true, false] {
            var chord = CommandOptionChord()
            _ = chord.receive(code: 55, flags: command)
            if beforeOverlap { chord.interrupt(flags: command) }
            _ = chord.receive(code: 61, flags: command | option)
            if !beforeOverlap { chord.interrupt(flags: command | option) }
            XCTAssertEqual(chord.receive(code: 55, flags: option), .none)
            XCTAssertTrue(chord.suppressesTalk)
            XCTAssertEqual(chord.receive(code: 61, flags: 0), .none)
            _ = chord.receive(code: 61, flags: option)
            _ = chord.receive(code: 55, flags: command | option)
            XCTAssertEqual(chord.receive(code: 61, flags: command), .type)
        }
    }

    func testExtraModifiersCancelEvenIfReleasedBeforeChord() {
        for (code, extra) in [(57, UInt64(1 << 16)), (56, 1 << 17), (59, 1 << 18), (63, 1 << 23)] {
            for beforeOverlap in [true, false] {
                var chord = CommandOptionChord()
                _ = chord.receive(code: 55, flags: command)
                if !beforeOverlap { _ = chord.receive(code: 61, flags: command | option) }
                _ = chord.receive(code: code, flags: command | extra | (beforeOverlap ? 0 : option))
                _ = chord.receive(code: code, flags: command | (beforeOverlap ? 0 : option))
                if beforeOverlap { _ = chord.receive(code: 61, flags: command | option) }
                XCTAssertEqual(chord.receive(code: 55, flags: option), .none)
                XCTAssertEqual(chord.receive(code: 61, flags: 0), .none)
            }
        }
    }

    func testNoChordFromSingleModifierOrAlreadyHeldPairAndReset() {
        var chord = CommandOptionChord()
        _ = chord.receive(code: 61, flags: option)
        XCTAssertEqual(chord.receive(code: 61, flags: 0), .none)
        _ = chord.receive(code: 55, flags: command | option)
        XCTAssertEqual(chord.receive(code: 55, flags: option), .none)
        _ = chord.receive(code: 61, flags: 0)
        _ = chord.receive(code: 55, flags: command)
        _ = chord.receive(code: 61, flags: command | option)
        chord.reset()
        XCTAssertEqual(chord.receive(code: 55, flags: option), .none)
    }
}
