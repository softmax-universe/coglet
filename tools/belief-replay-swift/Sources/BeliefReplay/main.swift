import Foundation
import CogletSurface

// Local presentation envelope, not a Surface protocol or persistence format.
private let maxInputBytes = 2 * 1024 * 1024
private let maxTransactions = 128
private let maxQueries = 128
private enum InputFailure: Error { case malformed, limit, usage, io }
private struct Input: Decodable {
    let version: Int
    let initial: Snapshot
    let transactions: [BeliefLedger.Batch]
    let queries: [Query]
}
private struct Snapshot: Codable {
    let version: UInt32
    let batches: [BeliefLedger.Batch]
}
private struct Query: Decodable {
    let entity: String?
    let predicate: String
    let at: UInt64
}
private struct Refusal: Encodable {
    let kind: String
    var detail: String? = nil
}
private struct TransactionReport: Encodable {
    let index: Int
    let status: String
    let refusal: Refusal?
    let snapshot: Snapshot
}
private struct ResolutionReport: Encodable {
    let index: Int
    let kind: String
    let observations: [BeliefLedger.Observation]
    let candidates: [String]
}
private struct Report: Encodable {
    let version = 1
    let transactions: [TransactionReport]
    let resolutions: [ResolutionReport]
    let snapshot: Snapshot
}
private struct ErrorReport: Encodable { let error: Refusal }

private func encode<T: Encodable>(_ value: T) throws -> Data {
    let encoder = JSONEncoder()
    encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
    return try encoder.encode(value)
}
private func snapshot(_ ledger: BeliefLedger) throws -> Snapshot {
    try JSONDecoder().decode(Snapshot.self, from: ledger.snapshot())
}
private func refusal(_ error: Error) -> Refusal {
    guard let error = error as? BeliefLedger.Failure else { return Refusal(kind: "internal") }
    switch error {
    case .limit: return Refusal(kind: "limit")
    case .invalid(let detail): return Refusal(kind: "invalid", detail: detail)
    case .duplicate: return Refusal(kind: "duplicate")
    case .missingEndpoint: return Refusal(kind: "missing_endpoint")
    case .cycle: return Refusal(kind: "cycle")
    case .cashOutRequired(let id): return Refusal(kind: "cash_out_required", detail: id)
    case .cashOutFailed(let id): return Refusal(kind: "cash_out_failed", detail: id)
    case .snapshot: return Refusal(kind: "snapshot")
    }
}

// Strict vocabulary checks are only input framing. Graph/transaction rules remain
// exclusively in the public SDK. No partial input is ever applied.
private func validateShape(_ value: Any) throws {
    func object(_ value: Any, _ keys: Set<String>, optional: Set<String> = []) throws -> [String: Any] {
        guard let obj = value as? [String: Any], keys.isSubset(of: Set(obj.keys)),
              Set(obj.keys).isSubset(of: keys.union(optional)) else { throw InputFailure.malformed }
        return obj
    }
    func array(_ value: Any?, max: Int) throws -> [Any] {
        guard let values = value as? [Any] else { throw InputFailure.malformed }
        guard values.count <= max else { throw InputFailure.limit }
        return values
    }
    func batch(_ value: Any) throws {
        let b = try object(value, ["observations", "edges", "cash_out"])
        for item in try array(b["observations"], max: BeliefLedger.maxRecords) {
            let o = try object(item, ["id", "entity", "predicate", "value", "source", "observed_at"], optional: ["verified"])
            if let v = o["verified"], !(v is NSNull) { _ = try object(v, ["check", "expected"]) }
        }
        for item in try array(b["edges"], max: BeliefLedger.maxEdges) {
            _ = try object(item, ["from", "to", "relation", "effective_at"])
        }
        for item in try array(b["cash_out"], max: BeliefLedger.maxResults) {
            _ = try object(item, ["claim", "check", "result"])
        }
    }
    let root = try object(value, ["version", "initial", "transactions", "queries"])
    let initial = try object(root["initial"] as Any, ["version", "batches"])
    for b in try array(initial["batches"], max: BeliefLedger.maxRecords + BeliefLedger.maxEdges) { try batch(b) }
    for b in try array(root["transactions"], max: maxTransactions) { try batch(b) }
    for q in try array(root["queries"], max: maxQueries) {
        let query = try object(q, ["entity", "predicate", "at"])
        guard let predicate = query["predicate"] as? String,
              !predicate.isEmpty, predicate.utf8.count <= BeliefLedger.maxIDBytes else { throw InputFailure.malformed }
        if let entity = query["entity"], !(entity is NSNull) {
            guard let s = entity as? String, s.utf8.count <= BeliefLedger.maxIDBytes else { throw InputFailure.malformed }
        }
    }
}

// Foundation collapses duplicate members. Reject them before decoding, including
// escaped duplicate names. This scanner only frames JSON; Foundation validates
// scalar syntax/types. Depth bounds also apply before any recursive decode.
private struct Members {
    let bytes: [UInt8]
    var pos = 0
    mutating func space() { while pos < bytes.count && [9, 10, 13, 32].contains(bytes[pos]) { pos += 1 } }
    mutating func take(_ byte: UInt8) -> Bool {
        space()
        guard pos < bytes.count, bytes[pos] == byte else { return false }
        pos += 1; return true
    }
    mutating func string() throws -> String {
        space(); let start = pos
        guard take(34) else { throw InputFailure.malformed }
        while pos < bytes.count {
            let b = bytes[pos]; pos += 1
            if b == 34 { return try JSONDecoder().decode(String.self, from: Data(bytes[start..<pos])) }
            if b == 92 { pos += 1 }
        }
        throw InputFailure.malformed
    }
    mutating func value(_ depth: Int = 0) throws {
        guard depth <= 12 else { throw InputFailure.malformed }
        space()
        guard pos < bytes.count else { throw InputFailure.malformed }
        if take(123) {
            var names = Set<[UInt8]>()
            if take(125) { return }
            repeat {
                let name = try string()
                guard names.insert(Array(name.utf8)).inserted, take(58) else { throw InputFailure.malformed }
                try value(depth + 1)
                if take(125) { return }
                guard take(44) else { throw InputFailure.malformed }
            } while true
        }
        if take(91) {
            if take(93) { return }
            repeat {
                try value(depth + 1)
                if take(93) { return }
                guard take(44) else { throw InputFailure.malformed }
            } while true
        }
        if bytes[pos] == 34 { _ = try string(); return }
        if bytes[pos...].starts(with: [110, 117, 108, 108]) { pos += 4; return }
        let start = pos
        while pos < bytes.count, (48...57).contains(bytes[pos]) { pos += 1 }
        // Preserve the SDK snapshot's unsigned-integer token contract before
        // Codable can normalize 1.0 or 1e0 to an integer during re-encoding.
        guard pos > start, pos - start == 1 || bytes[start] != 48,
              UInt64(String(decoding: bytes[start..<pos], as: UTF8.self)) != nil else {
            throw InputFailure.malformed
        }
    }
}

private func replay(_ data: Data) throws -> Report {
    var scanner = Members(bytes: Array(data))
    try scanner.value(); scanner.space()
    guard scanner.pos == scanner.bytes.count else { throw InputFailure.malformed }
    try validateShape(JSONSerialization.jsonObject(with: data))
    let input = try JSONDecoder().decode(Input.self, from: data)
    guard input.version == 1 else { throw InputFailure.malformed }
    // Reload replays and validates initial exported history via the existing API.
    var ledger = try BeliefLedger.reload(encode(input.initial))
    var transactions: [TransactionReport] = []
    for (index, batch) in input.transactions.enumerated() {
        let before = try ledger.snapshot()
        do {
            try ledger.append(batch)
            transactions.append(TransactionReport(index: index, status: "accepted", refusal: nil, snapshot: try snapshot(ledger)))
        } catch let error as BeliefLedger.Failure {
            // A regression in SDK atomicity must not silently produce a report.
            guard try ledger.snapshot() == before else { throw InputFailure.io }
            transactions.append(TransactionReport(index: index, status: "refused", refusal: refusal(error), snapshot: try snapshot(ledger)))
        }
    }
    let resolutions = input.queries.enumerated().map { index, q -> ResolutionReport in
        switch ledger.resolve(entity: q.entity, predicate: q.predicate, at: q.at) {
        case .belief(let observations):
            return ResolutionReport(index: index, kind: "belief", observations: observations, candidates: [])
        case .abstain(let reason):
            switch reason {
            case .identityRequired: return ResolutionReport(index: index, kind: "identity_required", observations: [], candidates: [])
            case .noEvidence: return ResolutionReport(index: index, kind: "no_evidence", observations: [], candidates: [])
            case .conflict(let ids): return ResolutionReport(index: index, kind: "conflict", observations: [], candidates: ids)
            }
        }
    }
    return Report(transactions: transactions, resolutions: resolutions, snapshot: try snapshot(ledger))
}

private func run() -> Int32 {
    do {
        guard CommandLine.arguments.count == 2 else { throw InputFailure.usage }
        let path = CommandLine.arguments[1]
        let handle: FileHandle
        if path == "-" { handle = .standardInput }
        else {
            do { handle = try FileHandle(forReadingFrom: URL(fileURLWithPath: path)) }
            catch { throw InputFailure.io }
        }
        defer { if path != "-" { try? handle.close() } }
        var data = Data()
        // Bounded reads work for files and pipes, including short reads.
        while let chunk = try handle.read(upToCount: min(65536, maxInputBytes + 1 - data.count)), !chunk.isEmpty {
            data.append(chunk)
            guard data.count <= maxInputBytes else { throw InputFailure.limit }
        }
        let report = try replay(data)
        FileHandle.standardOutput.write(try encode(report) + Data([10]))
        return 0
    } catch {
        let kind: String
        switch error {
        case InputFailure.limit: kind = "input_limit"
        case InputFailure.usage: kind = "usage"
        case InputFailure.io: kind = "io"
        case is BeliefLedger.Failure: kind = "initial_state_refused"
        default: kind = "malformed_input"
        }
        let report = ErrorReport(error: Refusal(kind: kind))
        if let bytes = try? encode(report) { FileHandle.standardOutput.write(bytes + Data([10])) }
        return 2
    }
}
exit(run())
