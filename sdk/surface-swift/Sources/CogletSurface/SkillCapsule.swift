import Foundation
#if canImport(CryptoKit)
import CryptoKit
#endif

/// An immutable offline trial of an annotated FactoryRuntime recording. Content
/// digests identify data only; the caller owns archive authenticity and custody.
/// This is not a signed artifact, grant, Candidate, or installable policy.
/// There are no dispatch, provider, filesystem, or admission callbacks.
public struct SkillCapsule {
    public enum Failure: Error { case invalidData }
    public struct Action: Equatable {
        public let op: String
        public let args: Data
    }
    public struct Residual: Equatable {
        public let op: String
        public let instructions: String
        public let sourceSkill: String
        public let region: Int
        public let reason: String
        public let params: Data
        public let state: Data
    }
    /// Independent canonical JSON snapshots, without Foundation Any conversion.
    /// A refused region preserves its entry snapshot and emits no action.
    public struct Result: Equatable {
        public let status: String
        public let state: Data
        public let stateHash: String
        public let actions: [Action]
        public let residual: Residual?
    }
    public let traceDigest: String
    private let trace: CJ
    private let regions: [CJ]

    /// Compiles successful recorded JSON with sourceSkill, parameters, bindings,
    /// steps [{region,recorded:{args,before,after}}], and residual. Unknown fields,
    /// ungrounded/discontinuous traces and unused slots are refused.
    /// Limits: 65536 bytes per input/expanded value, JSON depth 128, expressions
    /// depth 16, paths 1...16, parameters 1...32, regions 2...64, guards/writes
    /// 1...32, and residual instructions 1...4000 UTF-16 units.
    public static func compile(recorded: Data) throws -> SkillCapsule {
        let t = try CJ.decode(recorded)
        try t.keys(["sourceSkill", "parameters", "bindings", "steps", "residual"])
        try require(t["sourceSkill"].text.matches("^sha256:[0-9a-f]{64}$"))
        try parameters(t["parameters"], t["bindings"])
        let steps = try t["steps"].arrayValue()
        try require((2...64).contains(steps.count))
        let residual = t["residual"]
        try residual.keys(["op", "instructions"])
        try require(residual["op"].isText("llm.complete"))
        let instructions = try residual["instructions"].stringValue()
        try require(!instructions.isCapsuleBlank && instructions.utf16.count <= 4000)
        var used = Set<Data>()
        var regions: [CJ] = []
        var previous: CJ?
        for step in steps {
            try step.keys(["region", "recorded"])
            let r = step["region"], observed = step["recorded"]
            try validateRegion(r, t["parameters"], &used)
            try observed.keys(["args", "before", "after"])
            _ = try observed["before"].objectValue()
            if let previous { try require(previous.same(observed["before"])) }
            let (next, args, reason) = advance(r, t["bindings"], observed["before"])
            try require(reason == nil && next.same(observed["after"]) && args.same(observed["args"]))
            previous = observed["after"]
            regions.append(r)
        }
        try require(used == Set(try t["parameters"].objectValue().keys))
        return SkillCapsule(traceDigest: t.digest, trace: t, regions: regions)
    }

    /// Pure bounded replay. Actions and residual handoffs are data only. Invalid
    /// input throws; guard/binding refusal returns the last committed snapshot.
    public func replay(params: Data, initialState: Data) throws -> Result {
        let p = try CJ.decode(params)
        try Self.parameters(trace["parameters"], p)
        var state = try CJ.decode(initialState)
        _ = try state.objectValue()
        var actions: [Action] = []
        var residual: Residual?
        for (i, r) in regions.enumerated() {
            let (next, args, reason) = Self.advance(r, p, state)
            if let reason {
                residual = Residual(op: "llm.complete", instructions: trace["residual"]["instructions"].text,
                                    sourceSkill: trace["sourceSkill"].text, region: i, reason: reason,
                                    params: p.data, state: state.data)
                break
            }
            state = next
            actions.append(Action(op: r["op"].text, args: args.data))
        }
        return Result(status: residual == nil ? "completed" : "residual", state: state.data,
                      stateHash: state.digest, actions: actions, residual: residual)
    }

    private static func parameters(_ schema: CJ, _ params: CJ) throws {
        let s = try schema.objectValue(), p = try params.objectValue()
        try require((1...32).contains(s.count) && Set(s.keys) == Set(p.keys))
        for (k, type) in s {
            try name(String(decoding: k, as: UTF8.self))
            guard let v = p[k] else { throw Failure.invalidData }
            switch (type.text, v) {
            case ("string", .string), ("boolean", .bool): break
            case ("integer", .number(_, let safe)): try require(safe)
            default: throw Failure.invalidData
            }
        }
    }
    private static func name(_ s: String) throws {
        try require(s.matches("^[a-zA-Z][a-zA-Z0-9_]{0,63}$") && !["constructor", "prototype", "__proto__"].contains(s))
    }
    private static func path(_ v: CJ) throws -> [Data] {
        let a = try v.arrayValue()
        try require((1...16).contains(a.count))
        return try a.map { let s = try $0.stringValue(); try name(s); return Data(s.utf8) }
    }
    private static func expression(_ e: CJ, _ schema: CJ, _ used: inout Set<Data>, _ depth: Int = 0) throws {
        let o = try e.objectValue()
        try require(o.count == 1 && depth <= 16)
        guard let (k, v) = o.first else { throw Failure.invalidData }
        switch String(decoding: k, as: UTF8.self) {
        case "param":
            let s = try v.stringValue(); try name(s)
            let key = Data(s.utf8)
            try require(try schema.objectValue()[key] != nil); used.insert(key)
        case "state": _ = try path(v)
        case "literal": try v.bounded()
        case "record":
            for (k, x) in try v.objectValue() {
                try name(String(decoding: k, as: UTF8.self)); try expression(x, schema, &used, depth + 1)
            }
        default: throw Failure.invalidData
        }
    }
    private static func validateRegion(_ r: CJ, _ schema: CJ, _ used: inout Set<Data>) throws {
        try r.keys(["op", "args", "pre", "post", "writes"])
        let op = try r["op"].stringValue()
        try require(op.matches("^[a-z][a-z0-9_]*\\.[a-z][a-z0-9_]*$") && !["manage.", "factory.", "llm."].contains(where: op.hasPrefix))
        try expression(r["args"], schema, &used)
        for field in ["pre", "post", "writes"] {
            let list = try r[field].arrayValue(), value = field == "writes" ? "value" : "equals"
            try require((1...32).contains(list.count))
            for g in list {
                try g.keys(["path", value]); _ = try path(g["path"])
                try expression(g[value], schema, &used)
            }
        }
    }
    private static func read(_ state: CJ, _ path: [Data]) throws -> CJ {
        var v = state
        for k in path {
            guard let x = try v.objectValue()[k] else { throw Failure.invalidData }; v = x
        }
        return v
    }
    private static func write(_ state: CJ, _ path: ArraySlice<Data>, _ value: CJ) throws -> CJ {
        var o = try state.objectValue()
        guard let k = path.first else { throw Failure.invalidData }
        if path.count == 1 { o[k] = value }
        else {
            guard let child = o[k] else { throw Failure.invalidData }
            o[k] = try write(child, path.dropFirst(), value)
        }
        return .object(o)
    }
    private static func evaluate(_ e: CJ, _ params: CJ, _ state: CJ) throws -> CJ {
        let o = try e.objectValue()
        let v: CJ
        if let p = o[Data("param".utf8)] {
            guard let bound = try params.objectValue()[Data(p.text.utf8)] else { throw Failure.invalidData }; v = bound
        } else if let p = o[Data("state".utf8)] { v = try read(state, path(p)) }
        else if let literal = o[Data("literal".utf8)] { v = literal }
        else {
            var record: [Data: CJ] = [:]
            for (k, x) in try e["record"].objectValue() { record[k] = try evaluate(x, params, state) }
            v = .object(record)
        }
        try v.bounded(); return v
    }
    private static func matches(_ list: CJ, _ p: CJ, _ state: CJ) -> Bool {
        do {
            for g in try list.arrayValue() {
                let a = try read(state, path(g["path"])), b = try evaluate(g["equals"], p, state)
                if !a.same(b) { return false }
            }
            return true
        } catch { return false }
    }
    private static func advance(_ r: CJ, _ p: CJ, _ state: CJ) -> (CJ, CJ, String?) {
        if !matches(r["pre"], p, state) { return (state, .null, "precondition") }
        do {
            var next = state
            for w in try r["writes"].arrayValue() {
                // Every RHS reads the entry snapshot; only the tentative LHS changes.
                next = try write(next, path(w["path"])[...], evaluate(w["value"], p, state))
            }
            try next.bounded()
            if !matches(r["post"], p, next) { return (state, .null, "postcondition") }
            return (next, try evaluate(r["args"], p, state), nil)
        } catch { return (state, .null, "state binding") }
    }
}

private func require(_ condition: Bool) throws {
    if !condition { throw SkillCapsule.Failure.invalidData }
}
private extension String {
    // Match JavaScript trim rather than Foundation's broader whitespace set.
    var isCapsuleBlank: Bool {
        unicodeScalars.allSatisfy {
            switch $0.value {
            case 0x09...0x0D, 0x20, 0xA0, 0x1680, 0x2000...0x200A,
                 0x2028, 0x2029, 0x202F, 0x205F, 0x3000, 0xFEFF: return true
            default: return false
            }
        }
    }
    func matches(_ pattern: String) -> Bool {
        guard let match = range(of: pattern, options: .regularExpression) else { return false }
        return match == startIndex..<endIndex
    }
}

// Keys are decoded UTF-8 bytes: Swift String hashing/equality would collapse
// canonically equivalent but byte-distinct JSON property names and values.
private indirect enum CJ {
    case null, bool(Bool), number(Double, Bool), string(String), array([CJ]), object([Data: CJ])
    subscript(_ k: String) -> CJ { if case .object(let o) = self { return o[Data(k.utf8)] ?? .null }; return .null }
    var text: String { if case .string(let s) = self { return s }; return "" }
    func stringValue() throws -> String { guard case .string(let s) = self else { throw SkillCapsule.Failure.invalidData }; return s }
    func objectValue() throws -> [Data: CJ] { guard case .object(let o) = self else { throw SkillCapsule.Failure.invalidData }; return o }
    func arrayValue() throws -> [CJ] { guard case .array(let a) = self else { throw SkillCapsule.Failure.invalidData }; return a }
    func isText(_ s: String) -> Bool { if case .string(let v) = self { return v.utf8.elementsEqual(s.utf8) }; return false }
    func keys(_ keys: [String]) throws { try require(Set(try objectValue().keys) == Set(keys.map { Data($0.utf8) })) }
    func same(_ other: CJ) -> Bool { data == other.data }
    var data: Data { Data(canonical.utf8) }
    var digest: String {
#if canImport(CryptoKit)
        return "sha256:" + SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
#else
        // Reuse the SDK's dependency-free SHA-256 on non-Apple test hosts.
        return "sha256:" + catalogDigest(Array(data))
#endif
    }
    func bounded(_ depth: Int = 0) throws {
        try require(depth <= 128)
        switch self {
        case .array(let a): for v in a { try v.checkDepth(depth + 1) }
        case .object(let o): for v in o.values { try v.checkDepth(depth + 1) }
        default: break
        }
        try require(data.count <= 65536)
    }
    private func checkDepth(_ depth: Int) throws {
        try require(depth <= 128)
        switch self {
        case .array(let a): for v in a { try v.checkDepth(depth + 1) }
        case .object(let o): for v in o.values { try v.checkDepth(depth + 1) }
        default: break
        }
    }
    var canonical: String {
        switch self {
        case .null: return "null"
        case .bool(let b): return b ? "true" : "false"
        case .number(let n, _): return Self.numberText(n)
        case .string(let s): return Self.quote(s)
        case .array(let a): return "[" + a.map(\.canonical).joined(separator: ",") + "]"
        case .object(let o):
            let keys = o.keys.sorted {
                String(decoding: $0, as: UTF8.self).utf16.lexicographicallyPrecedes(String(decoding: $1, as: UTF8.self).utf16)
            }
            return "{" + keys.map { Self.quote(String(decoding: $0, as: UTF8.self)) + ":" + o[$0]!.canonical }.joined(separator: ",") + "}"
        }
    }
    static func quote(_ s: String) -> String {
        var out = "\""
        for u in s.unicodeScalars {
            switch u.value {
            case 34: out += "\\\""
            case 92: out += "\\\\"
            case 8: out += "\\b"
            case 9: out += "\\t"
            case 10: out += "\\n"
            case 12: out += "\\f"
            case 13: out += "\\r"
            case 0..<32: out += String(format: "\\u%04x", u.value)
            default: out.unicodeScalars.append(u)
            }
        }
        return out + "\""
    }
    // Swift's shortest round-trip significand, laid out using ECMAScript's
    // fixed/exponential thresholds and exponent spelling (including negative zero).
    static func numberText(_ n: Double) -> String {
        if n == 0 { return "0" }
        let sign = n < 0 ? "-" : ""
        let parts = String(abs(n)).lowercased().split(separator: "e")
        let mantissa = String(parts[0]), exponent = parts.count == 2 ? Int(parts[1])! : 0
        let dot = mantissa.firstIndex(of: ".") ?? mantissa.endIndex
        var decimal = mantissa.distance(from: mantissa.startIndex, to: dot) + exponent
        var digits = mantissa.filter { $0 != "." }
        while digits.first == "0" { digits.removeFirst(); decimal -= 1 }
        while digits.last == "0" { digits.removeLast() }
        if decimal > 0 && decimal <= 21 {
            if digits.count <= decimal { return sign + digits + String(repeating: "0", count: decimal - digits.count) }
            let i = digits.index(digits.startIndex, offsetBy: decimal)
            return sign + digits[..<i] + "." + digits[i...]
        }
        if decimal <= 0 && decimal > -6 { return sign + "0." + String(repeating: "0", count: -decimal) + digits }
        let rest = digits.dropFirst()
        return sign + String(digits.first!) + (rest.isEmpty ? "" : "." + rest) + "e" + (decimal > 0 ? "+" : "") + String(decimal - 1)
    }
    static func decode(_ data: Data) throws -> CJ {
        try require(data.count <= 65536 && String(data: data, encoding: .utf8) != nil)
        var reader = CapsuleJSON(bytes: Array(data))
        let v = try reader.value(0)
        reader.space(); try require(reader.i == reader.bytes.count)
        try v.bounded(); return v
    }
}

// A dedicated strict reader retains numeric-token safety before binary64
// rounding, rejects duplicate decoded keys, and never normalizes Unicode.
private struct CapsuleJSON {
    let bytes: [UInt8]
    var i = 0
    mutating func space() { while i < bytes.count && [9, 10, 13, 32].contains(bytes[i]) { i += 1 } }
    mutating func take(_ b: UInt8) -> Bool {
        if i < bytes.count && bytes[i] == b { i += 1; return true }; return false
    }
    mutating func expect(_ b: UInt8) throws { try require(take(b)) }
    mutating func value(_ depth: Int) throws -> CJ {
        space(); try require(depth <= 128 && i < bytes.count)
        switch bytes[i] {
        case 34: return .string(try string())
        case 123:
            i += 1; space(); var o: [Data: CJ] = [:]
            if take(125) { return .object(o) }
            repeat {
                space(); let k = Data(try string().utf8)
                try require(o[k] == nil); space(); try expect(58)
                o[k] = try value(depth + 1); space()
                if take(125) { return .object(o) }; try expect(44)
            } while true
        case 91:
            i += 1; space(); var a: [CJ] = []
            if take(93) { return .array(a) }
            repeat {
                a.append(try value(depth + 1)); space()
                if take(93) { return .array(a) }; try expect(44)
            } while true
        case 110: try word("null"); return .null
        case 116: try word("true"); return .bool(true)
        case 102: try word("false"); return .bool(false)
        default: return try number()
        }
    }
    mutating func word(_ s: String) throws { for b in s.utf8 { try expect(b) } }
    mutating func string() throws -> String {
        try expect(34); var out: [UInt8] = []
        while i < bytes.count {
            let b = bytes[i]; i += 1
            if b == 34 {
                guard let s = String(bytes: out, encoding: .utf8) else { throw SkillCapsule.Failure.invalidData }; return s
            }
            try require(b >= 32)
            if b != 92 { out.append(b); continue }
            try require(i < bytes.count); let escape = bytes[i]; i += 1
            switch escape {
            case 34, 47, 92: out.append(escape)
            case 98: out.append(8)
            case 102: out.append(12)
            case 110: out.append(10)
            case 114: out.append(13)
            case 116: out.append(9)
            case 117:
                var u = try hex()
                if (0xD800...0xDBFF).contains(u) {
                    try expect(92); try expect(117); let low = try hex()
                    try require((0xDC00...0xDFFF).contains(low))
                    u = 0x10000 + (u - 0xD800) * 1024 + low - 0xDC00
                } else { try require(!(0xDC00...0xDFFF).contains(u)) }
                guard let scalar = UnicodeScalar(u) else { throw SkillCapsule.Failure.invalidData }
                out.append(contentsOf: String(scalar).utf8)
            default: throw SkillCapsule.Failure.invalidData
            }
        }
        throw SkillCapsule.Failure.invalidData
    }
    mutating func hex() throws -> UInt32 {
        var n: UInt32 = 0
        for _ in 0..<4 {
            try require(i < bytes.count); let b = bytes[i]; i += 1
            let v: UInt8
            switch b { case 48...57: v = b - 48; case 65...70: v = b - 55; case 97...102: v = b - 87; default: throw SkillCapsule.Failure.invalidData }
            n = n * 16 + UInt32(v)
        }
        return n
    }
    mutating func number() throws -> CJ {
        let start = i
        _ = take(45)
        try require(i < bytes.count)
        if !take(48) {
            try require(i < bytes.count && (49...57).contains(bytes[i])); i += 1
            while i < bytes.count && (48...57).contains(bytes[i]) { i += 1 }
        }
        if take(46) { try digits() }
        if take(101) || take(69) { if !take(43) { _ = take(45) }; try digits() }
        let token = String(decoding: bytes[start..<i], as: UTF8.self)
        guard let n = Double(token), n.isFinite else { throw SkillCapsule.Failure.invalidData }
        return .number(n, Self.safeInteger(token))
    }
    mutating func digits() throws {
        let start = i
        while i < bytes.count && (48...57).contains(bytes[i]) { i += 1 }
        try require(i > start)
    }
    static func safeInteger(_ token: String) -> Bool {
        let parts = token.lowercased().split(separator: "e")
        let m = parts[0].filter { $0 != "-" }
        var digits = m.filter { $0 != "." }
        if digits.allSatisfy({ $0 == "0" }) { return true }
        let fraction = m.split(separator: ".", omittingEmptySubsequences: false)
        let places = fraction.count == 2 ? fraction[1].count : 0
        guard let exponent = parts.count == 2 ? Int(parts[1]) : 0 else { return false }
        // Clamp before arithmetic; very large exponents cannot be safe integers.
        guard exponent >= -65536 && exponent <= 65536 else { return false }
        var scale = exponent - places
        while digits.first == "0" { digits.removeFirst() }
        while digits.last == "0" { digits.removeLast(); scale += 1 }
        if scale < 0 || digits.count + scale > 16 { return false }
        digits += String(repeating: "0", count: scale)
        return digits.count < 16 || digits <= "9007199254740991"
    }
}
