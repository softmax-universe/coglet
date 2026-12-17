import XCTest
import CogletTypes
import CogletSurface

final class SpeechActTests: XCTestCase {
    private func envelope(_ payload: [CBORMapEntry] = []) -> SpeechAct.Envelope {
        .init(performative: .request, correlationID: String(repeating: "ab", count: 16),
              sender: "coglet:" + String(repeating: "01", count: 32),
              recipient: "coglet:" + String(repeating: "fe", count: 32), payload: payload)
    }

    // An independent profile writer bypasses envelope validation for refusal tests.
    private func record(_ e: SpeechAct.Envelope) -> [CBORMapEntry] {
        [CBORMapEntry("sender", .text(e.sender)), CBORMapEntry("payload", .map(e.payload)),
         CBORMapEntry("recipient", .text(e.recipient)),
         CBORMapEntry("performative", .text(e.performative.rawValue)),
         CBORMapEntry("correlation_id", .text(e.correlationID))]
    }
    private func raw(_ e: SpeechAct.Envelope) throws -> [UInt8] {
        try CBORCodec.encodeProfile(.map(record(e)))
    }
    private func check(_ e: SpeechAct.Envelope, valid: Bool,
                       file: StaticString = #filePath, line: UInt = #line) throws {
        let bytes = try raw(e)
        if valid {
            XCTAssertEqual(try SpeechAct.encode(e), bytes, file: file, line: line)
            XCTAssertEqual(try SpeechAct.encode(SpeechAct.decode(bytes)), bytes, file: file, line: line)
        } else {
            XCTAssertThrowsError(try SpeechAct.encode(e), file: file, line: line)
            XCTAssertThrowsError(try SpeechAct.decode(bytes), file: file, line: line)
        }
    }
    private func hex(_ bytes: [UInt8]) -> String {
        bytes.map { String(format: "%02x", $0) }.joined()
    }
    private func unhex(_ text: String) -> [UInt8] {
        let chars = Array(text)
        return stride(from: 0, to: chars.count, by: 2).map {
            UInt8(String(chars[$0...($0 + 1)]), radix: 16)!
        }
    }

    func testEveryPerformativeExactCaseRoundTripAndStandaloneCaller() throws {
        let names = ["REQUEST", "AGREE", "REFUSE", "INFORM", "PROPOSE", "ACCEPT", "REJECT",
                     "COUNTER_PROPOSE", "QUERY", "SUBSCRIBE", "PUBLISH"]
        XCTAssertEqual(SpeechAct.Performative.allCases.map(\.rawValue), names)
        for performative in SpeechAct.Performative.allCases {
            var e = envelope([CBORMapEntry("method", .text("example.call")), CBORMapEntry("args", .map([]))])
            e.performative = performative
            let bytes = try SpeechAct.encode(e)
            XCTAssertEqual(try SpeechAct.decode(bytes).performative, performative)
            XCTAssertEqual(try CBORCodec.decodeProfile(bytes)["performative"], .text(performative.rawValue))
            try check(e, valid: true)
            // Being valid L8 data does not register a Surface wire message.
            XCTAssertThrowsError(try SurfaceWire.decode(bytes, from: .runtime))
        }
    }

    func testRustGoldenAndFullPrecisionIntegers() throws {
        let e = envelope()
        // crates/coglet-proto/tests/speech_act_envelope.rs canonical golden.
        let golden = "a56673656e6465727847636f676c65743a" + hex(Array(String(repeating: "01", count: 32).utf8))
            + "677061796c6f6164a069726563697069656e747847636f676c65743a" + hex(Array(String(repeating: "fe", count: 32).utf8))
            + "6c706572666f726d617469766567524551554553546e636f7272656c6174696f6e5f696478206162616261626162616261626162616261626162616261626162616261626162"
        XCTAssertEqual(hex(try SpeechAct.encode(e)), golden)
        XCTAssertEqual(try SpeechAct.encode(SpeechAct.decode(unhex(golden))), unhex(golden))
        let payload = [CBORMapEntry("positive", .unsigned(UInt64.max)),
                       CBORMapEntry("negative", .negative(Int64.min)),
                       CBORMapEntry("nested", .array([.boolean(true), .boolean(false), .null,
                           .map([CBORMapEntry("z", .unsigned(0)), CBORMapEntry("aa", .unsigned(1))])]))]
        let bytes = try SpeechAct.encode(envelope(payload))
        // Explicit full-precision Rust/profile payload bytes, not Double/JSON bridging.
        let payloadHex = "a3666e657374656484f5f4f6a2617a0062616101686e656761746976653b7fffffffffffffff68706f7369746976651bffffffffffffffff"
        let expected = golden.replacingOccurrences(of: "677061796c6f6164a0", with: "677061796c6f6164" + payloadHex)
        XCTAssertEqual(hex(bytes), expected)
        let decoded = try SpeechAct.decode(unhex(expected))
        XCTAssertEqual(decoded.payload.first { $0.key == "positive" }?.value, .unsigned(UInt64.max))
        XCTAssertEqual(decoded.payload.first { $0.key == "negative" }?.value, .negative(Int64.min))
        XCTAssertEqual(try SpeechAct.encode(decoded), bytes)
    }

    func testClosedSchemaAndUnknownPerformatives() throws {
        let base = record(envelope())
        for field in base {
            XCTAssertThrowsError(try SpeechAct.decode(CBORCodec.encodeProfile(.map(base.filter { $0.key != field.key }))))
            let wrong = base.map { $0.key == field.key ? CBORMapEntry($0.key, .unsigned(42)) : $0 }
            XCTAssertThrowsError(try SpeechAct.decode(CBORCodec.encodeProfile(.map(wrong))))
        }
        XCTAssertThrowsError(try SpeechAct.decode(CBORCodec.encodeProfile(.map(base + [CBORMapEntry("extra", .null)]))))
        let replaced = base.map { $0.key == "sender" ? CBORMapEntry("extra", $0.value) : $0 }
        XCTAssertThrowsError(try SpeechAct.decode(CBORCodec.encodeProfile(.map(replaced))))
        for name in ["request", "UNKNOWN", "", "COUNTER-PROPOSE", "INFORM ", "İNFORM"] {
            let entries = base.map { $0.key == "performative" ? CBORMapEntry($0.key, .text(name)) : $0 }
            XCTAssertThrowsError(try SpeechAct.decode(CBORCodec.encodeProfile(.map(entries)))) {
                XCTAssertEqual($0 as? SpeechAct.Failure, .unknownPerformative)
            }
        }
        for value: CBORValue in [.null, .array([]), .unsigned(0)] {
            XCTAssertThrowsError(try SpeechAct.decode(CBORCodec.encodeProfile(value)))
        }
    }

    func testIdentityGrammarOnBothPaths() throws {
        for bad in ["", "coglet:x", String(repeating: "A", count: 32), String(repeating: "0", count: 33),
                    "hub:" + String(repeating: "0", count: 64),
                    "coglet:" + String(repeating: "A", count: 64),
                    "coglet:" + String(repeating: "0", count: 63) + "g",
                    String(repeating: "é", count: 32), String(repeating: "0", count: 31) + "\n"] {
            var e = envelope(); e.sender = bad; try check(e, valid: false)
            e = envelope(); e.recipient = bad; try check(e, valid: false)
            e = envelope(); e.correlationID = bad; try check(e, valid: false)
        }
        try check(envelope(), valid: true)
    }

    func testTextKeyValueAndDepthBoundariesBothPaths() throws {
        try check(envelope([CBORMapEntry(String(repeating: "k", count: SpeechAct.maxKeyBytes),
                                       .text(String(repeating: "t", count: SpeechAct.maxTextBytes)))]), valid: true)
        try check(envelope([CBORMapEntry("k", .text(String(repeating: "t", count: SpeechAct.maxTextBytes + 1)))]), valid: false)
        try check(envelope([CBORMapEntry(String(repeating: "k", count: SpeechAct.maxKeyBytes + 1), .null)]), valid: false)
        // Limits count UTF-8 bytes, not Swift characters (including nested maps).
        try check(envelope([CBORMapEntry("a", .map([CBORMapEntry(String(repeating: "é", count: 64),
                       .text(String(repeating: "é", count: 4096)))]))]), valid: true)
        try check(envelope([CBORMapEntry("a", .map([CBORMapEntry(String(repeating: "é", count: 65), .null)]))]), valid: false)
        try check(envelope([CBORMapEntry("a", .text(String(repeating: "é", count: 4097)))]), valid: false)
        for extra in 0...1 {
            try check(envelope([CBORMapEntry("a", .array(Array(repeating: .null,
                count: SpeechAct.maxPayloadValues - 2 + extra)))]), valid: extra == 0)
            // Root-map members also count, keys do not.
            let entries = (0..<(SpeechAct.maxPayloadValues - 1 + extra)).map { CBORMapEntry("k\($0)", .null) }
            try check(envelope(entries), valid: extra == 0)
        }
        for useMaps in [false, true] {
            var value = CBORValue.null
            for _ in 1..<SpeechAct.maxPayloadDepth {
                value = useMaps ? .map([CBORMapEntry("n", value)]) : .array([value])
            }
            try check(envelope([CBORMapEntry("a", value)]), valid: true)
            try check(envelope([CBORMapEntry("a", .array([value]))]), valid: false)
        }
    }

    func testCompleteEncodedSizeBoundaryAndCallerPreflight() throws {
        var entries = (0..<7).map { CBORMapEntry(String($0), .text(String(repeating: "x", count: SpeechAct.maxTextBytes))) }
        entries.append(CBORMapEntry("last", .text(String(repeating: "x", count: 1000))))
        let current = try raw(envelope(entries)).count
        let fill = 1000 + SpeechAct.maxEnvelopeBytes - current
        entries[7].value = .text(String(repeating: "x", count: fill))
        XCTAssertEqual(try SpeechAct.encode(envelope(entries)).count, SpeechAct.maxEnvelopeBytes)
        try check(envelope(entries), valid: true)
        entries[7].value = .text(String(repeating: "x", count: fill + 1))
        try check(envelope(entries), valid: false)
        XCTAssertThrowsError(try SpeechAct.decode(Array(repeating: 0, count: SpeechAct.maxEnvelopeBytes + 1))) {
            XCTAssertEqual($0 as? SpeechAct.Failure, .bounds)
        }
        // Preflight must stop before encoding a huge caller tree.
        XCTAssertThrowsError(try SpeechAct.encode(envelope([CBORMapEntry("a", .array(Array(repeating: .null, count: 100_000)))])))
        var deep = CBORValue.null
        for _ in 0..<100 { deep = .array([deep]) }
        XCTAssertThrowsError(try SpeechAct.encode(envelope([CBORMapEntry("a", deep)])))
        XCTAssertThrowsError(try SpeechAct.encode(envelope([CBORMapEntry("a", .negative(0))])))
        XCTAssertThrowsError(try SpeechAct.encode(envelope([CBORMapEntry("a", .negative(1))])))
    }

    func testExactUTF8KeysAndDuplicateCallerKeys() throws {
        // Canonically equivalent keys remain different on the wire.
        let payload = [CBORMapEntry("é", .unsigned(1)), CBORMapEntry("e\u{301}", .unsigned(2))]
        try check(envelope(payload), valid: true)
        for duplicate in [payload + [payload[0]], [CBORMapEntry("n", .map([payload[0], payload[0]]))]] {
            XCTAssertThrowsError(try SpeechAct.encode(envelope(duplicate)))
        }
        // Encoder sorts caller entries; decoded map order need not equal input order.
        try check(envelope([CBORMapEntry("zz", .null), CBORMapEntry("a", .null)]), valid: true)
    }

    func testDecodePreflightsDeclaredPayloadAllocations() throws {
        let bytes = try SpeechAct.encode(envelope())
        let marker = unhex("677061796c6f6164a0")
        let index = bytes.indices.first { i in
            i + marker.count <= bytes.count && Array(bytes[i..<(i + marker.count)]) == marker
        }!
        func replacingPayload(_ payload: [UInt8]) -> [UInt8] {
            Array(bytes[..<(index + marker.count - 1)]) + payload
                + Array(bytes[(index + marker.count)...])
        }
        // A text/key declaration over the limit is refused before allocating or
        // even attempting UTF-8 conversion, despite the incomplete value body.
        for payload in ["a16161792001", "a17881"] {
            XCTAssertThrowsError(try SpeechAct.decode(replacingPayload(unhex(payload)))) {
                XCTAssertEqual($0 as? SpeechAct.Failure, .bounds)
            }
        }
        // Complete short values keep the byte cap below 65536 but exceed count.
        let wide = [UInt8](repeating: 0xf6, count: 1023)
        XCTAssertThrowsError(try SpeechAct.decode(replacingPayload(unhex("a161619903ff") + wide))) {
            XCTAssertEqual($0 as? SpeechAct.Failure, .bounds)
        }
        let deep = [UInt8](repeating: 0x81, count: 16) + [0xf6]
        XCTAssertThrowsError(try SpeechAct.decode(replacingPayload(unhex("a16161") + deep))) {
            XCTAssertEqual($0 as? SpeechAct.Failure, .bounds)
        }
        // Hostile 64-bit declared lengths cannot overflow an Int or allocate.
        for payload in ["a161617bffffffffffffffff", "a161619bffffffffffffffff",
                        "a16161bbffffffffffffffff"] {
            XCTAssertThrowsError(try SpeechAct.decode(replacingPayload(unhex(payload))))
        }
    }

    func testBooleanAndIntegerVariantsAreNeverCoerced() throws {
        let e = envelope([CBORMapEntry("bool", .boolean(true)),
                          CBORMapEntry("one", .unsigned(1)), CBORMapEntry("zero", .unsigned(0))])
        let decoded = try SpeechAct.decode(SpeechAct.encode(e))
        XCTAssertEqual(decoded.payload.first { $0.key == "bool" }?.value, .boolean(true))
        XCTAssertEqual(decoded.payload.first { $0.key == "one" }?.value, .unsigned(1))
        XCTAssertNotEqual(CBORValue.boolean(true), .unsigned(1))
        for field in record(e) {
            let wrong = record(e).map { $0.key == field.key ? CBORMapEntry($0.key, .boolean(true)) : $0 }
            XCTAssertThrowsError(try SpeechAct.decode(CBORCodec.encodeProfile(.map(wrong))))
        }
    }

    func testMalformedCBORRefusedWithoutNormalization() throws {
        let bytes = try SpeechAct.encode(envelope())
        for size in 0..<bytes.count { XCTAssertThrowsError(try SpeechAct.decode(Array(bytes.prefix(size)))) }
        var variants: [[UInt8]] = [bytes + [0], [0xb8, 5] + bytes.dropFirst()]
        // Empty envelope's first field is sender; last field is correlation_id.
        let sender = Array(bytes[1..<81])
        let remainder = Array(bytes[81...])
        variants.append([0xa6] + Array(bytes.dropFirst()) + sender) // duplicate
        variants.append([0xa5] + remainder + sender) // unsorted
        for malformed in ["bfFF", "7fff", "61ff", "a10000", "9bffffffffffffffff",
                          "4101", "f93c00", "c0f6", "f7", "3800"] {
            variants.append(unhex(malformed))
        }
        // Embed profile-forbidden bytes/float/tag in a valid envelope payload.
        let marker = unhex("677061796c6f6164a0")
        let index = bytes.indices.first { i in
            i + marker.count <= bytes.count && Array(bytes[i..<(i + marker.count)]) == marker
        }!
        for bad in ["4101", "f93c00", "c0f6", "a2616100616101", "a262616100617a00", "1817"] {
            let payload = unhex("a163626164" + bad)
            variants.append(Array(bytes[..<(index + marker.count - 1)]) + payload
                + Array(bytes[(index + marker.count)...]))
        }
        for bad in variants {
            XCTAssertThrowsError(try SpeechAct.decode(bad)) {
                XCTAssertEqual($0 as? SpeechAct.Failure, .invalidCBOR)
            }
        }
    }
}
