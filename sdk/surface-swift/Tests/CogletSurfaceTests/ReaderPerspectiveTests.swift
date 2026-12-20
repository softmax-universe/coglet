import XCTest
import CogletSurface

final class ReaderPerspectiveTests: XCTestCase {
    private let names = [ReaderPerspectiveName(id: "ann", displayName: "Annie")]

    private func bytes(_ actual: String, _ expected: String,
                       file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertEqual(Array(actual.utf8), Array(expected.utf8), file: file, line: line)
    }

    func testTwoReadersOwnPerson() throws {
        let text = "{ann} met {bob}. {bob} thanked {ann}."
        bytes(try ReaderPerspective.render(text: text, reader: "ann", names: names),
              "You met bob. bob thanked you.")
        bytes(try ReaderPerspective.render(text: text, reader: "bob", names: names),
              "Annie met you. You thanked Annie.")
    }

    func testLocalNamesAndUnknownIDFallback() throws {
        bytes(try ReaderPerspective.render(text: "{ann} {unknown} {ANN}", reader: "r", names: names),
              "Annie unknown ANN")
        bytes(try ReaderPerspective.render(text: "{ann}", reader: "r",
              names: [.init(id: "ann", displayName: "Friend")]), "Friend")
        bytes(try ReaderPerspective.render(text: "{ann}", reader: "r"), "ann")
    }

    func testSentenceBoundaryCapitalization() throws {
        bytes(try ReaderPerspective.render(text: "{r}. {r}! {r}? {r}, {r}\n{r}.  {r}\t{r}", reader: "r"),
              "You. You! You? You, you\nyou.  you\tyou")
        // Boundaries are those of the rendered prefix, including supplied names.
        bytes(try ReaderPerspective.render(text: "{a}{r}", reader: "r",
              names: [.init(id: "a", displayName: "Done. ")]), "Done. You")
    }

    func testQuotedReferencesByteIdentical() throws {
        let quoted = "\"{ann} e\u{301} \\ {bob}\""
        bytes(try ReaderPerspective.render(text: quoted, reader: "ann", names: names), quoted)
    }

    func testOddEvenBackslashQuotes() throws {
        for count in 0...6 {
            let slash = String(repeating: "\\", count: count)
            let text = "x " + slash + "\"{ann}"
            let expected = "x " + slash + "\"" + (count.isMultiple(of: 2) ? "{ann}" : "Annie")
            bytes(try ReaderPerspective.render(text: text, reader: "r", names: names), expected)
            let inside = "\"x " + slash + "\"{ann}"
            let insideExpected = "\"x " + slash + "\"" + (count.isMultiple(of: 2) ? "Annie" : "{ann}")
            bytes(try ReaderPerspective.render(text: inside, reader: "r", names: names), insideExpected)
        }
        bytes(try ReaderPerspective.render(text: #"\{ann}\"{ann}\" {ann}"#, reader: "r", names: names),
              #"\Annie\"Annie\" Annie"#)
    }

    func testResumeAfterClosingQuote() throws {
        bytes(try ReaderPerspective.render(text: #"{ann} said "x \"{ann}\" y {ann}" then {ann}."#,
              reader: "ann", names: names), #"You said "x \"{ann}\" y {ann}" then you."#)
    }

    func testUnterminatedQuotesLiteral() throws {
        bytes(try ReaderPerspective.render(text: #"{ann} "open \"{ann}\" {ann}"#, reader: "r", names: names),
              #"Annie "open \"{ann}\" {ann}"#)
    }

    func testMalformedReferences() throws {
        for literal in ["{}", "{ann", "{a\"nn}", "}", "{", "{\"ann}"] {
            bytes(try ReaderPerspective.render(text: literal, reader: "r", names: names), literal)
        }
        // Like the reference renderer, scanning resumes at an inner valid opener.
        bytes(try ReaderPerspective.render(text: "{{ann}}", reader: "r", names: names), "{Annie}")
    }

    func testReplacementNamesNotReparsed() throws {
        bytes(try ReaderPerspective.render(text: "{ann} {r}", reader: "r",
              names: [.init(id: "ann", displayName: #""{r}"\"#)]), #""{r}"\ you"#)
        bytes(try ReaderPerspective.render(text: "{ann}", reader: "r",
              names: [.init(id: "ann", displayName: "<b>&")]), "<b>&")
    }

    func testCanonicallyEquivalentIDsDistinct() throws {
        let composed = "\u{e9}"
        let decomposed = "e\u{301}"
        XCTAssertEqual(composed, decomposed) // Swift String equality is not identity here.
        let bindings = [ReaderPerspectiveName(id: composed, displayName: "C"),
                        ReaderPerspectiveName(id: decomposed, displayName: "D")]
        bytes(try ReaderPerspective.render(text: "{\(composed)} {\(decomposed)}", reader: "r", names: bindings), "C D")
        bytes(try ReaderPerspective.render(text: "{\(composed)} {\(decomposed)}", reader: composed, names: bindings), "You D")
        bytes(try ReaderPerspective.render(text: "{\(decomposed)}", reader: "r"), decomposed)
        XCTAssertNotEqual(bindings[0], ReaderPerspectiveName(id: decomposed, displayName: "C"))
    }

    private func refuses(_ error: ReaderPerspectiveError, text: String = "", reader: String = "r",
                         names: [ReaderPerspectiveName] = [], file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertThrowsError(try ReaderPerspective.render(text: text, reader: reader, names: names), file: file, line: line) {
            XCTAssertEqual($0 as? ReaderPerspectiveError, error, file: file, line: line)
        }
    }

    func testDuplicateBindingsRejected() {
        refuses(.duplicateID, names: [.init(id: "a", displayName: "A"), .init(id: "a", displayName: "B")])
        refuses(.duplicateID, names: [.init(id: "a", displayName: "A"), .init(id: "a", displayName: "A")])
    }

    func testInclusiveBounds() throws {
        let id = String(repeating: "é", count: 64)
        let name = String(repeating: "é", count: 128)
        bytes(try ReaderPerspective.render(text: "{\(id)}", reader: id), "You")
        bytes(try ReaderPerspective.render(text: "{\(id)}", reader: "r", names: [.init(id: id, displayName: name)]), name)
        let bindings = (0..<256).map { ReaderPerspectiveName(id: String($0), displayName: "") }
        bytes(try ReaderPerspective.render(text: "{0}", reader: "r", names: bindings), "")
        let text = String(repeating: "é", count: 8192)
        bytes(try ReaderPerspective.render(text: text, reader: "r"), text)
        let expanded = String(repeating: "{a}", count: 256)
        bytes(try ReaderPerspective.render(text: expanded, reader: "r", names: [.init(id: "a", displayName: name)]),
              String(repeating: name, count: 256)) // Exactly 65536 bytes.
        refuses(.outputTooLarge, text: expanded + "x", names: [.init(id: "a", displayName: name)])
        refuses(.inputTooLarge, text: text + "x")
        refuses(.tooManyBindings, names: bindings + [.init(id: "extra", displayName: "")])
        refuses(.invalidReader, reader: "")
        refuses(.invalidReader, reader: id + "x")
        refuses(.invalidID, names: [.init(id: "", displayName: "")])
        refuses(.invalidID, names: [.init(id: id + "x", displayName: "")])
        refuses(.nameTooLarge, names: [.init(id: "a", displayName: name + "x")])
        refuses(.invalidID, text: "{" + id + "x}")
        // A long literal in a quoted span is not a reference ID.
        let literal = "\"{" + id + "x}\""
        bytes(try ReaderPerspective.render(text: literal, reader: "r"), literal)
    }

    func testDeterministicRepeat() throws {
        let text = #"{ann} saw {bob}. {bob} said "{ann}" then {ann} left."#
        let expected = try ReaderPerspective.render(text: text, reader: "bob", names: names)
        for _ in 0..<100 {
            bytes(try ReaderPerspective.render(text: text, reader: "bob", names: names), expected)
        }
    }
}
