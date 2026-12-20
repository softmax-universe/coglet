import Foundation
import XCTest
@testable import CogletTypes

// Debug fixtures use JSON, not the wire. Decode integer tokens directly into
// UInt64/Int64 rather than NSNumber/Double (which loses uint64 precision).
private indirect enum FixtureValue: Decodable {
    case value(CBORValue), array([FixtureValue]), map([Swift.String: FixtureValue]), outsideProfile
    init(from decoder: Decoder) throws {
        let c = try decoder.singleValueContainer()
        if c.decodeNil() { self = .value(.null) }
        else if let b = try? c.decode(Swift.Bool.self) { self = .value(.boolean(b)) }
        else if let n = try? c.decode(Swift.UInt64.self) { self = .value(.unsigned(n)) }
        else if let n = try? c.decode(Swift.Int64.self) { self = .value(.negative(n)) }
        else if let s = try? c.decode(Swift.String.self) { self = .value(.text(s)) }
        else if let a = try? c.decode([FixtureValue].self) { self = .array(a) }
        else if let m = try? c.decode([Swift.String: FixtureValue].self) { self = .map(m) }
        else { _ = try c.decode(Decimal.self); self = .outsideProfile }
    }
    func wireValue() throws -> CBORValue {
        switch self {
        case .value(let v): return v
        case .array(let a): return .array(try a.map { try $0.wireValue() })
        case .map(let m): return .map(try m.map { .init($0.key, try $0.value.wireValue()) })
        case .outsideProfile: throw CBORFailure.invalid("JSON number outside profile")
        }
    }
}
private struct Fixture: Decodable {
    let name: Swift.String
    let type: Swift.String?
    let valid: Swift.Bool?
    let semantic: Swift.Bool?
    let value: FixtureValue?
    let cbor_hex: Swift.String?

    private enum CodingKeys: Swift.String, CodingKey {
        case name, type, valid, semantic, value, cbor_hex
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        name = try c.decode(Swift.String.self, forKey: .name)
        type = try c.decodeIfPresent(Swift.String.self, forKey: .type)
        valid = try c.decodeIfPresent(Swift.Bool.self, forKey: .valid)
        semantic = try c.decodeIfPresent(Swift.Bool.self, forKey: .semantic)
        value = c.contains(.value) ? try c.decode(FixtureValue.self, forKey: .value) : nil
        cbor_hex = try c.decodeIfPresent(Swift.String.self, forKey: .cbor_hex)
    }
}

private func isVectorFile(_ file: URL) throws -> Swift.Bool {
    let marker = URL(fileURLWithPath: file.path + ".format")
    guard FileManager.default.fileExists(atPath: marker.path) else { return false }
    let format = try Swift.String(contentsOf: marker, encoding: .utf8)
    guard format == "semantic-vectors-v1" || format == "semantic-vectors-v1\n" else {
        throw CBORFailure.invalid("unknown fixture marker: " + marker.path)
    }
    return true
}

// Consume the sole registry; do not infer generation support from fixture shape.
private func fixtureContracts(_ root: URL) throws -> [String: String] {
    let fm = FileManager.default
    let data = try Data(contentsOf: root.appendingPathComponent("codegen/contracts.json"))
    guard let entries = try JSONSerialization.jsonObject(with: data) as? [String: Any], !entries.isEmpty else {
        throw CBORFailure.invalid("empty contract registry")
    }
    var contracts: [String: String] = [:]
    for (family, entry) in entries {
        let mode: String
        var targets = ["rust", "swift", "go", "python"]
        if let text = entry as? String { mode = text }
        else if let object = entry as? [String: Any], Set(object.keys) == ["mode", "targets"],
                let text = object["mode"] as? String, let list = object["targets"] as? [String],
                !list.isEmpty, Set(list).count == list.count, list.allSatisfy({ targets.contains($0) }) {
            mode = text
            targets = list
        } else { throw CBORFailure.invalid("invalid contract targets") }
        guard ["generated", "draft-validated"].contains(mode) else {
            throw CBORFailure.invalid("unknown contract classification")
        }
        contracts[family] = mode == "generated" && !targets.contains("swift") ? "target-excluded" : mode
    }
    let fixtureRoot = root.appendingPathComponent("spec/fixtures")
    let children = try fm.contentsOfDirectory(at: fixtureRoot, includingPropertiesForKeys: [.isDirectoryKey])
    let families = try children.filter { try $0.resourceValues(forKeys: [.isDirectoryKey]).isDirectory == true }
    var schemas: [String] = []
    for path in ["spec", "spec/messages"] {
        schemas += try fm.contentsOfDirectory(at: root.appendingPathComponent(path), includingPropertiesForKeys: nil)
            .filter { $0.pathExtension == "cddl" }.map { $0.deletingPathExtension().lastPathComponent }
    }
    guard Set(families.map(\.lastPathComponent)) == Set(contracts.keys),
          Set(schemas) == Set(contracts.keys), Set(schemas).count == schemas.count,
          !children.contains(where: { $0.pathExtension == "json" }) else {
        throw CBORFailure.invalid("unclassified or stale schema/fixture family")
    }
    for family in families {
        let entries = fm.enumerator(at: family, includingPropertiesForKeys: nil)
        guard entries?.contains(where: { ($0 as? URL)?.pathExtension == "json" }) == true else {
            throw CBORFailure.invalid("empty fixture family")
        }
    }
    return contracts
}

final class CodecTests: XCTestCase {
    private func hex(_ text: Swift.String) throws -> [Swift.UInt8] {
        let chars = Array(text)
        guard chars.count % 2 == 0 else { throw CBORFailure.invalid("odd hex") }
        return try stride(from: 0, to: chars.count, by: 2).map {
            guard let byte = Swift.UInt8(Swift.String(chars[$0...$0 + 1]), radix: 16) else { throw CBORFailure.invalid("bad hex") }
            return byte
        }
    }

    func testFixtureValueDistinguishesNullFromMissing() throws {
        func decode(_ json: Swift.String) throws -> Fixture {
            try JSONDecoder().decode(Fixture.self, from: Data(json.utf8))
        }
        let explicitNull = try decode(#"{"name":"null","value":null}"#)
        let nullValue = try XCTUnwrap(explicitNull.value).wireValue()
        XCTAssertEqual(nullValue, .null)
        XCTAssertEqual(try CBORCodec.encodeProfile(nullValue), [0xf6])

        // The recursive runner's XCTUnwrap must still reject an absent value.
        let missing = try decode(#"{"name":"missing"}"#)
        XCTAssertNil(missing.value)

        let normal = try decode(#"{"name":"normal","value":42}"#)
        let normalValue = try XCTUnwrap(normal.value).wireValue()
        XCTAssertEqual(normalValue, .unsigned(42))
        XCTAssertEqual(try CBORCodec.encodeProfile(normalValue), [0x18, 0x2a])
    }

    func testRecursiveFixtures() throws {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
        let dir = root.appendingPathComponent("spec/fixtures")
        let contracts = try fixtureContracts(root)
        let enumerator = try XCTUnwrap(FileManager.default.enumerator(at: dir, includingPropertiesForKeys: nil))
        let files = enumerator.compactMap { $0 as? URL }.filter { $0.pathExtension == "json" }.sorted { $0.path < $1.path }
        XCTAssertFalse(files.isEmpty)
        var counts = [0, 0, 0]
        var vectorFiles = 0
        var semanticCases = 0
        var nongoldenShapes = 0
        var draftFiles = 0
        for file in files {
            let family = file.path.dropFirst(dir.path.count + 1).split(separator: "/").first.map(String.init) ?? ""
            guard let mode = contracts[family] else { throw CBORFailure.invalid("unclassified fixture") }
            // Even skipped protocol vectors/drafts must contain valid JSON and known metadata.
            _ = try JSONSerialization.jsonObject(with: Data(contentsOf: file), options: [.fragmentsAllowed])
            let vector = try isVectorFile(file)
            if mode == "draft-validated" || mode == "target-excluded" { draftFiles += 1; continue }
            if vector {
                vectorFiles += 1
                continue
            }
            let fixtures = try JSONDecoder().decode([Fixture].self, from: Data(contentsOf: file))
            XCTAssertFalse(fixtures.isEmpty, file.path)
            for f in fixtures {
                let label = file.lastPathComponent + ":" + f.name
                if let valid = f.valid {
                    let rule = try XCTUnwrap(f.type, label)
                    // Frozen adapter refusal of a guest-only selector is not a shape pass.
                    if rule.hasPrefix("s02-db-") || rule.hasPrefix("db-") || rule == "manifest" {
                        XCTAssertNil(GeneratedSchema.rules[rule])
                        XCTAssertThrowsError(try CBORCodec.encode(rule: rule, value: try XCTUnwrap(f.value).wireValue()))
                        continue
                    }
                    XCTAssertNotNil(GeneratedSchema.rules[rule], "unknown fixture rule: " + rule)
                    let json = try XCTUnwrap(f.value, label)
                    if valid || f.semantic == true {
                        let value = try json.wireValue()
                        let encoded = try CBORCodec.encode(rule: rule, value: value)
                        let golden = try f.cbor_hex.map(hex) ?? encoded
                        XCTAssertEqual(try CBORCodec.encode(rule: rule, value: value), golden, label)
                        let decoded = try CBORCodec.decode(rule: rule, bytes: golden)
                        XCTAssertEqual(try CBORCodec.encode(rule: rule, value: decoded), golden, label)
                        if f.semantic == true { semanticCases += 1 }
                        else if f.cbor_hex != nil { counts[0] += 1 }
                        else { nongoldenShapes += 1 }
                    } else {
                        XCTAssertThrowsError(try CBORCodec.encode(rule: rule, value: json.wireValue()), label)
                        // Semantic invalids representable in the profile must also
                        // be rejected at the decoder, not just by encode().
                        if let v = try? json.wireValue(), let raw = try? CBORCodec.encodeProfile(v) {
                            XCTAssertThrowsError(try CBORCodec.decode(rule: rule, bytes: raw), label)
                        }
                        counts[1] += 1
                    }
                } else {
                    guard f.type == nil, f.value == nil, let raw = f.cbor_hex else {
                        throw CBORFailure.invalid("unknown fixture format: " + label)
                    }
                    XCTAssertThrowsError(try CBORCodec.decodeProfile(hex(raw)), label)
                    counts[2] += 1
                }
            }
        }
        XCTAssertGreaterThanOrEqual(counts[0], 33)
        XCTAssertGreaterThanOrEqual(counts[1], 43)
        XCTAssertGreaterThanOrEqual(counts[2], 17)
        print("Swift fixtures: \(counts[0]) golden, \(counts[1]) semantic-invalid, \(counts[2]) wire-invalid; \(semanticCases) protocol-semantic cases, \(nongoldenShapes) nongolden shapes, \(vectorFiles) marked vector files skipped (protocol-owned), \(draftFiles) draft-family files excluded")
    }

    func testFixtureMetadataIsExplicit() throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("coglet-fixture-" + UUID().uuidString)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let file = dir.appendingPathComponent("vectors.json")
        let marker = dir.appendingPathComponent("vectors.json.format")
        try "not a codec case array".write(to: file, atomically: true, encoding: .utf8)
        XCTAssertFalse(try isVectorFile(file))
        for supported in ["semantic-vectors-v1", "semantic-vectors-v1\n"] {
            try supported.write(to: marker, atomically: true, encoding: .utf8)
            XCTAssertTrue(try isVectorFile(file))
        }
        for unsupported in ["", "semantic-vectors-v2", "semantic-vectors-v1\n\n", " semantic-vectors-v1"] {
            try unsupported.write(to: marker, atomically: true, encoding: .utf8)
            XCTAssertThrowsError(try isVectorFile(file))
        }
        // Protocol-semantic negatives must still have a valid wire shape.
        let shape = Data("{\"name\":\"temporal-negative\",\"type\":\"uint64\",\"valid\":false,\"semantic\":true,\"value\":0}".utf8)
        let fixture = try JSONDecoder().decode(Fixture.self, from: shape)
        XCTAssertEqual(fixture.semantic, true)
        let value = try XCTUnwrap(fixture.value).wireValue()
        XCTAssertEqual(try CBORCodec.encode(rule: "uint64", value: value), [0])
    }

    func testContractRegistryFailsClosed() throws {
        let fm = FileManager.default
        let root = fm.temporaryDirectory.appendingPathComponent("coglet-contracts-" + UUID().uuidString)
        defer { try? fm.removeItem(at: root) }
        for path in ["codegen", "spec/messages", "spec/fixtures/common/nested", "spec/fixtures/draft"] {
            try fm.createDirectory(at: root.appendingPathComponent(path), withIntermediateDirectories: true)
        }
        func write(_ path: String, _ text: String) throws {
            try Data(text.utf8).write(to: root.appendingPathComponent(path))
        }
        try write("spec/messages/common.cddl", "value = tstr")
        try write("spec/draft.cddl", "value = bool")
        try write("spec/fixtures/common/nested/cases.json", "[]")
        try write("spec/fixtures/draft/cases.json", "[]")
        let registry = "{\"common\":\"generated\",\"draft\":\"draft-validated\"}"
        try write("codegen/contracts.json", registry)
        XCTAssertEqual(try fixtureContracts(root), ["common": "generated", "draft": "draft-validated"])
        for bad in ["{}", "{\"common\":\"unknown\",\"draft\":\"draft-validated\"}", "{\"common\":\"generated\"}"] {
            try write("codegen/contracts.json", bad)
            XCTAssertThrowsError(try fixtureContracts(root))
        }
        try write("codegen/contracts.json", registry)
        try write("spec/fixtures/root.json", "[]")
        XCTAssertThrowsError(try fixtureContracts(root))
        try fm.removeItem(at: root.appendingPathComponent("spec/fixtures/root.json"))
        try write("spec/messages/unknown.cddl", "value = bool")
        XCTAssertThrowsError(try fixtureContracts(root))
        try fm.removeItem(at: root.appendingPathComponent("spec/messages/unknown.cddl"))
        try fm.removeItem(at: root.appendingPathComponent("spec/fixtures/draft/cases.json"))
        XCTAssertThrowsError(try fixtureContracts(root))
    }

    func testWireBoundsAndUnicodeIdentity() throws {
        for bad in ["", "1b", "3bffffffffffffffff", "7bffffffffffffffff", "9bffffffffffffffff", "bbffffffffffffffff", "f814", "61ff", "62c080", "63eda080", "a201000200"] {
            XCTAssertThrowsError(try CBORCodec.decodeProfile(hex(bad)), bad)
        }
        let distinct = CBORValue.map([.init("é", .unsigned(1)), .init("e\u{301}", .unsigned(2))])
        let raw = try CBORCodec.encodeProfile(distinct)
        let decoded = try CBORCodec.decodeProfile(raw)
        XCTAssertEqual(try decoded.requireMap().count, 2)
        XCTAssertEqual(try CBORCodec.encodeProfile(decoded), raw)
        XCTAssertThrowsError(try CBORCodec.encodeProfile(.map([.init("é", .null), .init("é", .null)])))
        XCTAssertEqual(try CBORCodec.decodeProfile(hex("1bffffffffffffffff")), .unsigned(.max))
        XCTAssertEqual(try CBORCodec.decodeProfile(hex("3b7fffffffffffffff")), .negative(.min))
        XCTAssertThrowsError(try CBORCodec.encodeProfile(.negative(0)))
        XCTAssertThrowsError(try CBORCodec.decodeProfile(hex("a261620062616100" + "00")))
        XCTAssertEqual(try CBORCodec.encodeProfile(.map([.init("aa", .null), .init("b", .null)])), try hex("a26162f6626161f6"))
    }

    func testDepthLimit() throws {
        var value = CBORValue.null
        for _ in 0..<64 { value = .array([value]) }
        let raw = try CBORCodec.encodeProfile(value)
        XCTAssertEqual(try CBORCodec.encodeProfile(CBORCodec.decodeProfile(raw)), raw)
        XCTAssertEqual(try CBORCodec.encode(rule: "profile-value", value: CBORCodec.decode(rule: "profile-value", bytes: raw)), raw)
        XCTAssertThrowsError(try CBORCodec.encodeProfile(.array([value])))
        XCTAssertThrowsError(try CBORCodec.decodeProfile([0x81] + raw))
        XCTAssertThrowsError(try CBORCodec.decodeProfile(Array(repeating: 0x81, count: 100_000) + [0xf6]))
    }

    func testSchemaBranchesAndValidation() throws {
        let id = CBORValue.text(Swift.String(repeating: "a", count: 32))
        let accepted = CBORValue.map([.init("id", id), .init("correlation_id", id), .init("accepted", .boolean(true))])
        let raw = try CBORCodec.encode(rule: "action-accept", value: accepted)
        XCTAssertEqual(try CBORCodec.encode(rule: "action-accept", value: CBORCodec.decode(rule: "action-accept", bytes: raw)), raw)
        let missingError = CBORValue.map([.init("id", id), .init("correlation_id", id), .init("accepted", .boolean(false))])
        XCTAssertThrowsError(try CBORCodec.encode(rule: "action-accept", value: missingError))
        XCTAssertFalse(GeneratedSchema.rules.keys.contains { $0.hasPrefix("database::") })
        XCTAssertThrowsError(try CBORCodec.encode(rule: "node-id", value: .text(Swift.String(repeating: "a", count: 64) + "\n")))
        XCTAssertThrowsError(try CBORCodec.encode(rule: "unknown", value: .null))
    }
}
