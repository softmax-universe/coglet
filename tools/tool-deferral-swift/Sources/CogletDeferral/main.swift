import Foundation
import CogletSurface

// Bounded JSON syntax adapter only; deferral and accounting live in the SDK.
private enum Refusal: Error { case input, output }
private indirect enum Value {
    case object([String: Value]), array([Value]), string(String), uint(UInt64), bool(Bool), null
    func fields(_ keys: Set<String>) throws -> [String: Value] {
        guard case let .object(o) = self, Set(o.keys) == keys else { throw Refusal.input }
        return o
    }
    func array(_ maximum: Int) throws -> [Value] {
        guard case let .array(a) = self, a.count <= maximum else { throw Refusal.input }; return a
    }
    var optionalString: String? { get throws {
        if case .null = self { return nil }; return try string
    } }
    var optionalCount: Int? { get throws {
        if case .null = self { return nil }
        guard let n = Int(exactly: try uint), n <= ToolCatalogProjector.maximumSuppliedTokens else { throw Refusal.input }
        return n
    } }
    var uint: UInt64 { get throws {
        guard case let .uint(n) = self else { throw Refusal.input }; return n
    } }
    var string: String { get throws {
        guard case let .string(s) = self else { throw Refusal.input }; return s
    } }
    var bool: Bool { get throws {
        guard case let .bool(b) = self else { throw Refusal.input }; return b
    } }
}
private struct Parser {
    let bytes: [UInt8]
    var i = 0
    var nodes = 0
    mutating func space() {
        while i < bytes.count && [9, 10, 13, 32].contains(bytes[i]) { i += 1 }
    }
    mutating func take(_ b: UInt8) throws {
        space()
        guard i < bytes.count, bytes[i] == b else { throw Refusal.input }
        i += 1
    }
    mutating func string() throws -> String {
        space()
        let start = i
        try take(34)
        while i < bytes.count {
            let b = bytes[i]; i += 1
            if b == 34 {
                return try JSONDecoder().decode(String.self, from: Data(bytes[start..<i]))
            }
            if b == 92 {
                guard i < bytes.count else { throw Refusal.input }
                i += 1 // JSONDecoder validates escapes and surrogate pairs below.
            }
        }
        throw Refusal.input
    }
    mutating func value(_ depth: Int = 0) throws -> Value {
        nodes += 1
        guard depth <= 8, nodes <= 40_000 else { throw Refusal.input }
        space()
        guard i < bytes.count else { throw Refusal.input }
        switch bytes[i] {
        case 123:
            i += 1; space()
            var o: [String: Value] = [:]
            if i < bytes.count, bytes[i] == 125 { i += 1; return .object(o) }
            while true {
                guard o.count < 16 else { throw Refusal.input }
                let key = try string()
                guard o[key] == nil else { throw Refusal.input }
                try take(58)
                o[key] = try value(depth + 1)
                space()
                if i < bytes.count, bytes[i] == 125 { i += 1; return .object(o) }
                try take(44)
            }
        case 91:
            i += 1; space()
            var a: [Value] = []
            if i < bytes.count, bytes[i] == 93 { i += 1; return .array(a) }
            while true {
                guard a.count < 4_096 else { throw Refusal.input }
                a.append(try value(depth + 1))
                space()
                if i < bytes.count, bytes[i] == 93 { i += 1; return .array(a) }
                try take(44)
            }
        case 34: return .string(try string())
        case 116, 102:
            let yes = bytes[i] == 116
            let literal = Array((yes ? "true" : "false").utf8)
            guard i + literal.count <= bytes.count,
                  Array(bytes[i..<(i + literal.count)]) == literal else { throw Refusal.input }
            i += literal.count
            return .bool(yes)
        case 110:
            guard i + 4 <= bytes.count, Array(bytes[i..<(i + 4)]) == Array("null".utf8) else { throw Refusal.input }
            i += 4; return .null
        case 48...57:
            let start = i
            while i < bytes.count, (48...57).contains(bytes[i]) { i += 1 }
            guard i - start == 1 || bytes[start] != 48,
                  let n = UInt64(String(decoding: bytes[start..<i], as: UTF8.self))
            else { throw Refusal.input }
            return .uint(n)
        default: throw Refusal.input
        }
    }
    mutating func document() throws -> Value {
        guard String(bytes: bytes, encoding: .utf8) != nil else { throw Refusal.input }
        let v = try value(); space()
        guard i == bytes.count else { throw Refusal.input }
        return v
    }
}

private func window(_ value: Value) throws -> ToolCatalogWindow {
    let o = try value.fields(["start", "end"])
    guard let start = Int64(exactly: try o["start"]!.uint),
          let end = Int64(exactly: try o["end"]!.uint) else { throw Refusal.input }
    return try ToolCatalogWindow(start: start, end: end)
}
private func nullable(_ value: Int?) -> Any { value.map { $0 as Any } ?? NSNull() }
private func nullable(_ value: String?) -> Any { value.map { $0 as Any } ?? NSNull() }
private func report(_ input: Data) throws -> Data {
    var parser = Parser(bytes: Array(input))
    let root = try parser.document().fields(["catalog", "revision", "window", "history", "requestedIDs"])
    let c = try root["catalog"]!.fields(["revision", "tokenCountBasis", "tools"])
    let tools = try c["tools"]!.array(ToolCatalogProjector.maximumTools).map { value in
        let t = try value.fields(["id", "schemaBase64", "suppliedSchemaTokens", "suppliedNameTokens"])
        let encoded = try t["schemaBase64"]!.string
        guard encoded.utf8.count <= 87_384, let bytes = Data(base64Encoded: encoded),
              bytes.base64EncodedString() == encoded else { throw Refusal.input }
        return try ToolCatalogSchema(id: t["id"]!.string, schemaBytes: Array(bytes),
            suppliedSchemaTokens: t["suppliedSchemaTokens"]!.optionalCount,
            suppliedNameTokens: t["suppliedNameTokens"]!.optionalCount)
    }
    let catalog = try ToolCatalogProjector(revision: c["revision"]!.uint, tools: tools,
                                           tokenCountBasis: c["tokenCountBasis"]!.optionalString)
    let history: ToolCatalogHistory?
    if case .null = root["history"]! { history = nil }
    else {
        let h = try root["history"]!.fields(["revision", "coverage", "complete", "invocations"])
        let events = try h["invocations"]!.array(ToolCatalogProjector.maximumInvocations).map { value in
            let e = try value.fields(["id", "toolID", "time"])
            guard let time = Int64(exactly: try e["time"]!.uint) else { throw Refusal.input }
            return try ToolCatalogInvocation(id: e["id"]!.string, toolID: e["toolID"]!.string, time: time)
        }
        history = try ToolCatalogHistory(revision: h["revision"]!.uint, coverage: window(h["coverage"]!),
                                         complete: h["complete"]!.bool, invocations: events)
    }
    let requested = try root["requestedIDs"]!.array(ToolCatalogProjector.maximumTools).map { try $0.string }
    let result = try ToolDeferral.project(catalog: catalog, revision: root["revision"]!.uint,
        window: window(root["window"]!), history: history, requestedIDs: requested)
    let projection = result.projection
    let entries: [[String: Any]] = projection.entries.map { entry in
        let mode: String
        let schema: Any
        switch entry.presentation {
        case .namesOnly: mode = "namesOnly"; schema = NSNull()
        case let .fullSchema(bytes): mode = "fullSchema"; schema = Data(bytes).base64EncodedString()
        }
        return ["id": entry.id, "presentation": mode, "schemaBase64": schema,
                "invocationCount": nullable(entry.invocationCount),
                "suppliedPresentedTokens": nullable(entry.suppliedPresentedTokens)]
    }
    let ledger = result.ledger
    let rows: [[String: Any]] = ledger.tools.map { row in
        ["toolID": row.toolID, "deferred": row.deferred, "invocationCount": nullable(row.invocationCount),
         "suppliedFullSchemaTokens": nullable(row.suppliedFullSchemaTokens),
         "suppliedPresentedTokens": nullable(row.suppliedPresentedTokens),
         "suppliedTokenOverheadSaved": nullable(row.suppliedTokenOverheadSaved)]
    }
    let output: [String: Any] = [
        "projection": ["revision": projection.revision,
            "window": ["start": projection.window.start, "end": projection.window.end],
            "historyEligible": projection.historyEligible, "entries": entries,
            "accounting": ["tokenCountBasis": nullable(projection.accounting.tokenCountBasis),
                "accountingBasis": projection.accounting.accountingBasis,
                "measuredProviderSavings": NSNull(),
                "suppliedFullSchemaTokens": nullable(projection.accounting.suppliedFullSchemaTokens),
                "suppliedPresentedTokens": nullable(projection.accounting.suppliedPresentedTokens)]],
        "ledger": ["revision": ledger.revision, "windowStartInclusive": ledger.windowStartInclusive,
            "windowEndExclusive": ledger.windowEndExclusive, "historyEligible": ledger.historyEligible,
            "tokenCountBasis": nullable(ledger.tokenCountBasis), "tools": rows,
            "suppliedTokenOverheadSaved": nullable(ledger.suppliedTokenOverheadSaved),
            "accountingBasis": ledger.accountingBasis, "measuredProviderSavings": NSNull()]
    ]
    // Preflight the encoded size before allocating encoded output. Count escaping
    // conservatively (six bytes per UTF-8 byte) and bound all container overhead.
    func bound(_ v: Any) -> Int {
        if let s = v as? String { return 2 + s.utf8.count * 6 }
        if let a = v as? [Any] { return 2 + a.reduce(0) { $0 + 1 + bound($1) } }
        if let o = v as? [String: Any] { return 2 + o.reduce(0) { $0 + bound($1.key) + 2 + bound($1.value) } }
        return 32
    }
    guard bound(output) <= 16 * 1024 * 1024 else { throw Refusal.output }
    var data = try JSONSerialization.data(withJSONObject: output, options: [.sortedKeys, .withoutEscapingSlashes])
    data.append(10)
    return data
}

// Atomic publication: no success bytes until the whole document has passed.
do {
    guard CommandLine.arguments.count == 1 else { throw Refusal.input }
    var input = Data()
    let maximum = 4 * 1024 * 1024
    var lineBytes = 0
    while let chunk = try FileHandle.standardInput.read(upToCount: min(65536, maximum + 1 - input.count)), !chunk.isEmpty {
        guard chunk.count <= maximum - input.count else { throw Refusal.input }
        for byte in chunk {
            if byte == 10 { lineBytes = 0 } else { lineBytes += 1 }
            guard lineBytes <= 131_072 else { throw Refusal.input }
        }
        input.append(chunk)
    }
    FileHandle.standardOutput.write(try report(input))
} catch {
    FileHandle.standardError.write(Data("tool-deferral: refused\n".utf8))
    exit(1)
}
