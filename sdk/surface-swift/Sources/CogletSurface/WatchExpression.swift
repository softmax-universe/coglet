import Foundation

/// An integer-only JSON value. Object fields and strings use UTF-8 identity, not
/// Swift's canonically-equivalent String equality. Positive integers are unsigned.
public indirect enum WatchValue: Sendable, Equatable {
    case null, bool(Bool), integer(Int64), unsigned(UInt64), string(String)
    case array([WatchValue]), object([WatchField])

    public static func == (lhs: Self, rhs: Self) -> Bool {
        switch (lhs, rhs) {
        case (.null, .null): return true
        case let (.bool(a), .bool(b)): return a == b
        case let (.integer(a), .integer(b)): return a == b
        case let (.unsigned(a), .unsigned(b)): return a == b
        case let (.integer(a), .unsigned(b)), let (.unsigned(b), .integer(a)):
            return a >= 0 && UInt64(a) == b
        case let (.string(a), .string(b)): return a.utf8.elementsEqual(b.utf8)
        case let (.array(a), .array(b)): return a == b
        case let (.object(a), .object(b)):
            guard a.count == b.count else { return false }
            var indexed: [Data: WatchValue] = [:]
            for field in b { indexed[Data(field.name.utf8)] = field.value }
            return a.allSatisfy { indexed[Data($0.name.utf8)] == $0.value }
        default: return false
        }
    }
}

public struct WatchField: Sendable, Equatable {
    public let name: String
    public let value: WatchValue
    public init(_ name: String, _ value: WatchValue) { self.name = name; self.value = value }
    public static func == (lhs: Self, rhs: Self) -> Bool {
        lhs.name.utf8.elementsEqual(rhs.name.utf8) && lhs.value == rhs.value
    }
}

public enum WatchExpressionError: Error, Equatable, Sendable {
    case invalid, inputLimit, depthLimit, nodeLimit, outputLimit, exhausted
    case missingKernel(String)
}

/// A per-call, local budget. Kernels must charge BEFORE doing their work.
/// It is never shared with caller state, including on refusal.
public struct WatchBudget: Sendable {
    public private(set) var used = 0
    public let limit: Int
    public init(limit: Int) { self.limit = max(0, min(limit, WatchExpression.maxOperations)) }
    public mutating func charge(_ amount: Int) throws {
        guard amount >= 0, amount <= limit - used else { throw WatchExpressionError.exhausted }
        used += amount
    }
}

/// Explicitly trusted deterministic, read-only functions only. No host, runtime,
/// clock, network, grants, or registrations are supplied by the evaluator.
/// A kernel must not retain/mutate external state and must meter before work.
public typealias WatchKernel = @Sendable ([WatchValue], inout WatchBudget) throws -> WatchValue

/// Caller-owned read-only evaluation of the frozen fast-loop JSON AST.
///
/// Example (no runtime attachment):
/// ```swift
/// let expression = try WatchExpression(json: Data(#"{"op":"Changed","expr":{"op":"Read","pointer":"/n"}}"#.utf8))
/// let result = try expression.evaluate(current: Data(#"{"n":2}"#.utf8),
///                                      previous: Data(#"{"n":1}"#.utf8))
/// assert(result.value == .bool(true))
/// ```
/// All limits are fixed ceilings. JSON input bytes are bounded independently for
/// the expression, current snapshot and previous snapshot. JSON/container depth
/// and AST depth are zero-based (root = 0); each permits depth 64. Nodes count all
/// JSON values per document, including AST metadata. Operation charging matches
/// Rust Expr::evaluate: expression visits, recursive value copies, UTF-8 strings,
/// object keys, pointers, names and Filter's output container. Parsing is bounded
/// separately, not charged as evaluation work. Output bytes bound EVERY
/// intermediate value as well as the final result (compact JSON, UTF-8, keys in
/// byte order). Limits cannot be raised by callers or kernels. A refusal returns
/// no result and cannot modify the immutable expression or supplied snapshots.
public struct WatchExpression: Sendable {
    public static let maxInputBytes = 1_048_576
    public static let maxDepth = 64
    public static let maxNodes = 16_384
    public static let maxOutputBytes = 65_536
    public static let maxOperations = 100_000
    private let root: Node

    public struct Result: Sendable {
        public let value: WatchValue
        public let json: Data
        public let operations: Int
    }

    public init(json: Data) throws {
        var parser = Parser(json, preserveMembers: true)
        root = try Node.parse(parser.parse(), depth: 0)
    }

    public func evaluate(current: Data, previous: Data? = nil,
                         kernels: [String: WatchKernel] = [:],
                         operations: Int = WatchExpression.maxOperations) throws -> Result {
        var parser = Parser(current)
        let observation = try parser.parse()
        let old: WatchValue?
        if let previous {
            var parser = Parser(previous)
            old = try parser.parse()
        } else { old = nil }
        var budget = WatchBudget(limit: operations)
        let value = try root.eval(observation, old, .null, kernels, &budget, 0)
        return try Result(value: value, json: encoded(value), operations: budget.used)
    }
}

private indirect enum Node: Sendable {
    case literal(WatchValue), read(String), item(String)
    case not(Node), all([Node]), any([Node]), equal(Node, Node), less(Node, Node)
    case count(Node), some(Node, Node), filter(Node, Node), minBy(Node, Node)
    case changed(Node), call(String, [Node])

    static func parse(_ value: WatchValue, depth: Int) throws -> Node {
        guard depth <= WatchExpression.maxDepth else { throw WatchExpressionError.depthLimit }
        guard case let .object(fields) = value,
              case let .string(op)? = fields.lookup("op") else { throw WatchExpressionError.invalid }
        func require(_ keys: [String]) throws {
            guard fields.count == keys.count + 1,
                  keys.allSatisfy({ fields.lookup($0) != nil }) else { throw WatchExpressionError.invalid }
        }
        func child(_ key: String) throws -> Node {
            guard let v = fields.lookup(key) else { throw WatchExpressionError.invalid }
            return try parse(v, depth: depth + 1)
        }
        func text(_ key: String) throws -> String {
            guard case let .string(v)? = fields.lookup(key) else { throw WatchExpressionError.invalid }
            return v
        }
        func children(_ key: String) throws -> [Node] {
            guard case let .array(a)? = fields.lookup(key) else { throw WatchExpressionError.invalid }
            return try a.map { try parse($0, depth: depth + 1) }
        }
        // Match op bytes, so canonically equivalent Unicode never expands grammar.
        switch Array(op.utf8) {
        case Array("Literal".utf8):
            try require(["value"]); return .literal(normalize(fields.lookup("value")!))
        case Array("Read".utf8): try require(["pointer"]); return try .read(text("pointer"))
        case Array("Item".utf8): try require(["pointer"]); return try .item(text("pointer"))
        case Array("Not".utf8): try require(["expr"]); return try .not(child("expr"))
        case Array("Changed".utf8): try require(["expr"]); return try .changed(child("expr"))
        case Array("Count".utf8): try require(["list"]); return try .count(child("list"))
        case Array("All".utf8): try require(["exprs"]); return try .all(children("exprs"))
        case Array("Any".utf8): try require(["exprs"]); return try .any(children("exprs"))
        case Array("Eq".utf8): try require(["left", "right"]); return try .equal(child("left"), child("right"))
        case Array("Lt".utf8): try require(["left", "right"]); return try .less(child("left"), child("right"))
        case Array("Some".utf8): try require(["list", "predicate"]); return try .some(child("list"), child("predicate"))
        case Array("Filter".utf8): try require(["list", "predicate"]); return try .filter(child("list"), child("predicate"))
        case Array("MinBy".utf8): try require(["list", "key"]); return try .minBy(child("list"), child("key"))
        case Array("Call".utf8): try require(["name", "args"]); return try .call(text("name"), children("args"))
        default: throw WatchExpressionError.invalid
        }
    }

    func eval(_ obs: WatchValue, _ prev: WatchValue?, _ item: WatchValue,
              _ kernels: [String: WatchKernel], _ budget: inout WatchBudget, _ depth: Int) throws -> WatchValue {
        guard depth <= WatchExpression.maxDepth else { throw WatchExpressionError.depthLimit }
        try budget.charge(1)
        func eval(_ node: Node, _ budget: inout WatchBudget) throws -> WatchValue {
            try node.eval(obs, prev, item, kernels, &budget, depth + 1)
        }
        let result: WatchValue
        switch self {
        case let .literal(v): result = try copy(v, &budget)
        case let .read(pointer), let .item(pointer):
            try budget.charge(pointer.utf8.count)
            let source: WatchValue
            if case .read = self { source = obs } else { source = item }
            result = try copy(source.at(pointer), &budget)
        case let .not(e): result = try .bool(!truth(eval(e, &budget)))
        case let .all(es), let .any(es):
            let all: Bool
            if case .all = self { all = true } else { all = false }
            var answer = all
            for e in es {
                let b = try truth(eval(e, &budget))
                if b != all { answer = b; break }
            }
            result = .bool(answer)
        case let .equal(a, b): result = try .bool(eval(a, &budget) == eval(b, &budget))
        case let .less(a, b): result = try .bool(integer(eval(a, &budget)) < integer(eval(b, &budget)))
        case let .count(list): result = try .unsigned(UInt64(array(eval(list, &budget)).count))
        case let .some(list, predicate), let .filter(list, predicate), let .minBy(list, predicate):
            let values = try array(eval(list, &budget))
            var out: [WatchValue] = [], yes = false
            var best: (Int64, WatchValue)?
            if case .filter = self { try budget.charge(1) }
            for value in values {
                let v = try predicate.eval(obs, prev, value, kernels, &budget, depth + 1)
                switch self {
                case .minBy:
                    let n = try integer(v)
                    if best == nil || n < best!.0 { best = (n, value) }
                case .some:
                    if try truth(v) { yes = true }
                default:
                    if try truth(v) { out.append(try copy(value, &budget)) }
                }
                if yes { break }
            }
            switch self {
            case .some: result = .bool(yes)
            case .minBy: result = try copy(best?.1 ?? .null, &budget)
            default: result = .array(out)
            }
        case let .changed(e):
            if let prev {
                result = try .bool(eval(e, &budget) != e.eval(prev, nil, item, kernels, &budget, depth + 1))
            } else { result = .bool(false) }
        case let .call(name, args):
            try budget.charge(name.utf8.count)
            let values = try args.map { try eval($0, &budget) }
            guard let kernel = kernels.first(where: { $0.key.utf8.elementsEqual(name.utf8) })?.value else {
                throw WatchExpressionError.missingKernel(name)
            }
            result = try copy(kernel(values, &budget), &budget)
        }
        _ = try encoded(result) // bound intermediate outputs, including kernel returns
        return result
    }
}

private extension Array where Element == WatchField {
    func lookup(_ name: String) -> WatchValue? {
        first { $0.name.utf8.elementsEqual(name.utf8) }?.value
    }
}
// AST objects retain duplicate members for strict schema validation; ordinary
// literal JSON objects, like snapshots and serde_json::Value, use last-key wins.
private func normalize(_ v: WatchValue) -> WatchValue {
    switch v {
    case let .array(a): return .array(a.map(normalize))
    case let .object(fields):
        var out: [WatchField] = [], indices: [Data: Int] = [:]
        for f in fields {
            let key = Data(f.name.utf8), value = WatchField(f.name, normalize(f.value))
            if let i = indices[key] { out[i] = value }
            else { indices[key] = out.count; out.append(value) }
        }
        return .object(out)
    default: return v
    }
}
private func truth(_ v: WatchValue) throws -> Bool {
    guard case let .bool(b) = v else { throw WatchExpressionError.invalid }; return b
}
private func integer(_ v: WatchValue) throws -> Int64 {
    switch v {
    case let .integer(n): return n
    case let .unsigned(n):
        guard let n = Int64(exactly: n) else { throw WatchExpressionError.invalid }; return n
    default: throw WatchExpressionError.invalid
    }
}
private func array(_ v: WatchValue) throws -> [WatchValue] {
    guard case let .array(a) = v else { throw WatchExpressionError.invalid }; return a
}
private func copy(_ v: WatchValue, _ budget: inout WatchBudget, _ depth: Int = 0) throws -> WatchValue {
    guard depth <= WatchExpression.maxDepth else { throw WatchExpressionError.depthLimit }
    try budget.charge(1)
    switch v {
    case let .string(s): try budget.charge(s.utf8.count)
    case let .array(a): for value in a { _ = try copy(value, &budget, depth + 1) }
    case let .object(fields):
        // Stable byte order also makes refusal deterministic for trusted kernel values.
        var names = Set<Data>()
        for f in fields.sorted(by: { $0.name.utf8.lexicographicallyPrecedes($1.name.utf8) }) {
            guard names.insert(Data(f.name.utf8)).inserted else { throw WatchExpressionError.invalid }
            try budget.charge(f.name.utf8.count)
            _ = try copy(f.value, &budget, depth + 1)
        }
    default: break
    }
    return v
}
private extension WatchValue {
    func at(_ pointer: String) throws -> WatchValue {
        if pointer.isEmpty { return self }
        guard pointer.utf8.first == 47 else { throw WatchExpressionError.invalid }
        var value = self
        for part in pointer.utf8.dropFirst().split(separator: 47, omittingEmptySubsequences: false) {
            // Split bytes: a combining mark after '/' must not merge the delimiter
            // into a Swift grapheme cluster. Replace ~1 then ~0 like serde_json.
            let token = String(decoding: part, as: UTF8.self)
                .replacingOccurrences(of: "~1", with: "/").replacingOccurrences(of: "~0", with: "~")
            switch value {
            case let .object(fields):
                guard let next = fields.lookup(token) else { throw WatchExpressionError.invalid }; value = next
            case let .array(a):
                guard !token.isEmpty, token == "0" || token.first != "0",
                      token.utf8.allSatisfy({ $0 >= 48 && $0 <= 57 }),
                      let n = Int(token), n < a.count else { throw WatchExpressionError.invalid }
                value = a[n]
            default: throw WatchExpressionError.invalid
            }
        }
        return value
    }
}

// A small bounded integer-only JSON reader, independent of Foundation number
// coercions (which can round UInt64 or accept 1.0 as an integer). String decoding
// alone uses JSONDecoder after the byte scanner bounds the token.
private struct Parser {
    let data: Data
    let preserveMembers: Bool
    var bytes: [UInt8] = []
    var i = 0, nodes = 0
    init(_ data: Data, preserveMembers: Bool = false) {
        self.data = data; self.preserveMembers = preserveMembers
    }
    mutating func parse() throws -> WatchValue {
        guard data.count <= WatchExpression.maxInputBytes else { throw WatchExpressionError.inputLimit }
        bytes = Array(data)
        let v = try value(0)
        space()
        guard i == bytes.count else { throw WatchExpressionError.invalid }
        return v
    }
    mutating func space() { while i < bytes.count && [9, 10, 13, 32].contains(bytes[i]) { i += 1 } }
    mutating func take(_ byte: UInt8) -> Bool {
        space()
        if i < bytes.count && bytes[i] == byte { i += 1; return true }; return false
    }
    mutating func string() throws -> String {
        space()
        let start = i
        guard i < bytes.count, bytes[i] == 34 else { throw WatchExpressionError.invalid }
        i += 1
        while i < bytes.count {
            let b = bytes[i]; i += 1
            if b == 34 {
                guard let s = try? JSONDecoder().decode(String.self, from: Data(bytes[start..<i])) else {
                    throw WatchExpressionError.invalid
                }
                return s
            }
            if b == 92 { i += 1 }
        }
        throw WatchExpressionError.invalid
    }
    mutating func value(_ depth: Int) throws -> WatchValue {
        guard depth <= WatchExpression.maxDepth else { throw WatchExpressionError.depthLimit }
        nodes += 1
        guard nodes <= WatchExpression.maxNodes else { throw WatchExpressionError.nodeLimit }
        space()
        guard i < bytes.count else { throw WatchExpressionError.invalid }
        switch bytes[i] {
        case 34: return try .string(string())
        case 91:
            i += 1; var values: [WatchValue] = []
            if take(93) { return .array(values) }
            repeat { values.append(try value(depth + 1)) } while take(44)
            guard take(93) else { throw WatchExpressionError.invalid }; return .array(values)
        case 123:
            i += 1; var fields: [WatchField] = [], indices: [Data: Int] = [:]
            if take(125) { return .object(fields) }
            repeat {
                let key = try string()
                guard take(58) else { throw WatchExpressionError.invalid }
                let v = try value(depth + 1), identity = Data(key.utf8)
                if let index = indices[identity], !preserveMembers { fields[index] = WatchField(key, v) }
                else { indices[identity] = fields.count; fields.append(WatchField(key, v)) }
            } while take(44)
            guard take(125) else { throw WatchExpressionError.invalid }; return .object(fields)
        case 110: try word("null"); return .null
        case 116: try word("true"); return .bool(true)
        case 102: try word("false"); return .bool(false)
        default:
            let start = i
            if bytes[i] == 45 { i += 1 }
            let digits = i
            while i < bytes.count && bytes[i] >= 48 && bytes[i] <= 57 { i += 1 }
            guard i > digits, i - digits == 1 || bytes[digits] != 48 else { throw WatchExpressionError.invalid }
            let token = String(decoding: bytes[start..<i], as: UTF8.self)
            if token.first == "-", let n = Int64(token) { return n == 0 ? .unsigned(0) : .integer(n) }
            if let n = UInt64(token) { return .unsigned(n) }
            throw WatchExpressionError.invalid
        }
    }
    mutating func word(_ word: String) throws {
        let token = Array(word.utf8)
        guard bytes.count - i >= token.count, bytes[i..<i + token.count].elementsEqual(token) else {
            throw WatchExpressionError.invalid
        }
        i += token.count
    }
}

private func encoded(_ value: WatchValue) throws -> Data {
    var out = Data(), nodes = 0
    func append(_ bytes: Data) throws {
        guard bytes.count <= WatchExpression.maxOutputBytes - out.count else { throw WatchExpressionError.outputLimit }
        out.append(bytes)
    }
    func text(_ s: String) throws { try append(Data(s.utf8)) }
    func quote(_ s: String) throws {
        // JSONEncoder's string spelling is stable; no floating-point encoding.
        let encoder = JSONEncoder(); encoder.outputFormatting = [.withoutEscapingSlashes]
        try append(encoder.encode(s))
    }
    func emit(_ v: WatchValue, _ depth: Int) throws {
        guard depth <= WatchExpression.maxDepth else { throw WatchExpressionError.depthLimit }
        nodes += 1
        guard nodes <= WatchExpression.maxNodes else { throw WatchExpressionError.nodeLimit }
        switch v {
        case .null: try text("null")
        case let .bool(b): try text(b ? "true" : "false")
        case let .integer(n): try text(String(n))
        case let .unsigned(n): try text(String(n))
        case let .string(s): try quote(s)
        case let .array(a):
            try text("[")
            for (i, v) in a.enumerated() { if i > 0 { try text(",") }; try emit(v, depth + 1) }
            try text("]")
        case let .object(fields):
            try text("{")
            for (i, f) in fields.sorted(by: { $0.name.utf8.lexicographicallyPrecedes($1.name.utf8) }).enumerated() {
                if i > 0 { try text(",") }; try quote(f.name); try text(":"); try emit(f.value, depth + 1)
            }
            try text("}")
        }
    }
    try emit(value, 0)
    return out
}
