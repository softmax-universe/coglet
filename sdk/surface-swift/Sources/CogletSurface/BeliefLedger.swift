import Foundation

/// Opt-in local history, unrelated to the Surface operation ledger. No I/O,
/// callbacks, inference, or external truth assertion. All strings use exact UTF-8.
public struct BeliefLedger: Sendable, Equatable {
    public static let maxRecords = 256
    public static let maxEdges = 512
    public static let maxIDBytes = 128
    public static let maxPayloadBytes = 4096
    public static let maxResultBytes = 1024
    public static let maxResults = 4096
    public static let maxSnapshotBytes = 1024 * 1024

    public enum Failure: Error, Equatable, Sendable {
        case limit, invalid(String), duplicate, missingEndpoint, cycle
        case cashOutRequired(String), cashOutFailed(String), snapshot
    }
    public struct Verification: Codable, Equatable, Sendable {
        public let check: String
        public let expected: String
        public init(check: String, expected: String) { self.check = check; self.expected = expected }
        public static func == (a: Self, b: Self) -> Bool {
            exact(a.check, b.check) && exact(a.expected, b.expected)
        }
    }
    public struct Observation: Codable, Equatable, Sendable {
        public let id: String
        public let entity: String
        public let predicate: String
        public let value: String
        public let source: String
        public let observedAt: UInt64
        public let verified: Verification?
        public init(id: String, entity: String, predicate: String, value: String,
                    source: String, observedAt: UInt64, verified: Verification? = nil) {
            self.id = id; self.entity = entity; self.predicate = predicate
            self.value = value; self.source = source; self.observedAt = observedAt; self.verified = verified
        }
        public static func == (a: Self, b: Self) -> Bool {
            exact(a.id, b.id) && exact(a.entity, b.entity) && exact(a.predicate, b.predicate)
                && exact(a.value, b.value) && exact(a.source, b.source)
                && a.observedAt == b.observedAt && a.verified == b.verified
        }
        enum CodingKeys: String, CodingKey { case id, entity, predicate, value, source, observedAt = "observed_at", verified }
    }
    public enum Relation: String, Codable, Sendable { case supersedes = "Supersedes", refutes = "Refutes", conflicts = "Conflicts" }
    public struct Edge: Codable, Equatable, Sendable {
        public let from: String
        public let to: String
        public let relation: Relation
        public let effectiveAt: UInt64
        public init(from: String, to: String, relation: Relation, effectiveAt: UInt64) {
            self.from = from; self.to = to; self.relation = relation; self.effectiveAt = effectiveAt
        }
        public static func == (a: Self, b: Self) -> Bool {
            exact(a.from, b.from) && exact(a.to, b.to) && a.relation == b.relation && a.effectiveAt == b.effectiveAt
        }
        enum CodingKeys: String, CodingKey { case from, to, relation, effectiveAt = "effective_at" }
    }
    public struct CashOut: Codable, Equatable, Sendable {
        public let claim: String
        public let check: String
        public let result: String
        public init(claim: String, check: String, result: String) {
            self.claim = claim; self.check = check; self.result = result
        }
        public static func == (a: Self, b: Self) -> Bool {
            exact(a.claim, b.claim) && exact(a.check, b.check) && exact(a.result, b.result)
        }
    }
    public struct Batch: Codable, Equatable, Sendable {
        public let observations: [Observation]
        public let edges: [Edge]
        public let cashOut: [CashOut]
        public init(observations: [Observation] = [], edges: [Edge] = [], cashOut: [CashOut] = []) {
            self.observations = observations; self.edges = edges; self.cashOut = cashOut
        }
        enum CodingKeys: String, CodingKey { case observations, edges, cashOut = "cash_out" }
    }
    public enum Abstain: Equatable, Sendable {
        case identityRequired, noEvidence, conflict([String])
        public static func == (a: Self, b: Self) -> Bool {
            switch (a, b) {
            case (.identityRequired, .identityRequired), (.noEvidence, .noEvidence): return true
            case let (.conflict(x), .conflict(y)): return x.map { Array($0.utf8) } == y.map { Array($0.utf8) }
            default: return false
            }
        }
    }
    public enum Resolution: Equatable, Sendable { case belief([Observation]), abstain(Abstain) }
    public struct Density: Equatable, Sendable {
        public let conflicting: Int
        public let active: Int
        public var per100: Double { active == 0 ? 0 : 100 * Double(conflicting) / Double(active) }
    }

    public private(set) var observations: [Observation] = []
    public private(set) var edges: [Edge] = []
    private var batches: [Batch] = []
    private var results = 0
    public init() {}

    /// Validate a value-owned candidate and commit once. New verified claims always
    /// need passing results. Existing claims are exempt only after explicit retirement
    /// in the full proposed history (including future-dated retirement).
    public mutating func append(_ batch: Batch) throws {
        guard !batch.observations.isEmpty || !batch.edges.isEmpty else { throw Failure.invalid("empty mutation") }
        guard batch.observations.count <= Self.maxRecords - observations.count,
              batch.edges.count <= Self.maxEdges - edges.count,
              batch.cashOut.count <= Self.maxResults - results else { throw Failure.limit }
        var next = self
        next.observations += batch.observations; next.edges += batch.edges
        try next.validateGraph()
        var supplied: [[UInt8]: CashOut] = [:]
        for result in batch.cashOut {
            guard bounded(result.claim, Self.maxIDBytes), bounded(result.check, Self.maxIDBytes),
                  bounded(result.result, Self.maxResultBytes) else { throw Failure.invalid("cash-out") }
            guard supplied.updateValue(result, forKey: key(result.claim)) == nil else { throw Failure.duplicate }
            guard let claim = next.observations.first(where: { exact($0.id, result.claim) }) else {
                throw Failure.invalid("cash-out claim")
            }
            guard let verified = claim.verified, exact(verified.check, result.check) else {
                throw Failure.invalid("cash-out check")
            }
        }
        for (index, claim) in next.observations.enumerated() {
            guard let verification = claim.verified else { continue }
            if index >= observations.count || (!retired(claim.id, at: .max) && !next.retired(claim.id, at: .max)) {
                guard let result = supplied[key(claim.id)] else { throw Failure.cashOutRequired(claim.id) }
                guard exact(result.result, verification.expected) else { throw Failure.cashOutFailed(claim.id) }
            }
        }
        next.results += batch.cashOut.count; next.batches.append(batch)
        _ = try next.snapshot()
        self = next
    }

    private func validateGraph() throws {
        var claims: [[UInt8]: Observation] = [:]
        for claim in observations {
            guard [claim.id, claim.entity, claim.predicate, claim.source].allSatisfy({ bounded($0, Self.maxIDBytes) }),
                  bounded(claim.value, Self.maxPayloadBytes) else { throw Failure.invalid("observation") }
            if let v = claim.verified, !bounded(v.check, Self.maxIDBytes) || !bounded(v.expected, Self.maxResultBytes) {
                throw Failure.invalid("verification")
            }
            guard claims.updateValue(claim, forKey: key(claim.id)) == nil else { throw Failure.duplicate }
        }
        var seen = Set<EdgeKey>()
        var degrees = Dictionary(uniqueKeysWithValues: claims.keys.map { ($0, 0) })
        var children: [[UInt8]: [[UInt8]]] = [:]
        for edge in edges {
            let from = key(edge.from), to = key(edge.to)
            guard let a = claims[from], let b = claims[to] else { throw Failure.missingEndpoint }
            guard from != to, exact(a.entity, b.entity), exact(a.predicate, b.predicate),
                  edge.effectiveAt >= max(a.observedAt, b.observedAt) else { throw Failure.invalid("edge scope/time") }
            let reverse = edge.relation == .conflicts && to.lexicographicallyPrecedes(from)
            guard seen.insert(EdgeKey(from: reverse ? to : from, to: reverse ? from : to,
                                      relation: edge.relation.rawValue)).inserted else { throw Failure.duplicate }
            if edge.relation != .conflicts {
                degrees[to, default: 0] += 1; children[from, default: []].append(to)
            }
        }
        var ready = degrees.compactMap { $0.value == 0 ? $0.key : nil }
        var visited = 0
        while let id = ready.popLast() {
            visited += 1
            for child in children[id] ?? [] {
                degrees[child, default: 0] -= 1
                if degrees[child] == 0 { ready.append(child) }
            }
        }
        guard visited == claims.count else { throw Failure.cycle }
    }
    private struct EdgeKey: Hashable { let from: [UInt8]; let to: [UInt8]; let relation: String }
    private func retired(_ id: String, at: UInt64) -> Bool {
        edges.contains { exact($0.to, id) && $0.effectiveAt <= at && $0.relation != .conflicts }
    }
    private func active(at: UInt64) -> [Observation] {
        observations.filter { $0.observedAt <= at && !retired($0.id, at: at) }
            .sorted { $0.id.utf8.lexicographicallyPrecedes($1.id.utf8) }
    }
    private func conflicting(_ a: Observation, _ b: Observation, at: UInt64) -> Bool {
        exact(a.entity, b.entity) && exact(a.predicate, b.predicate) && (!exact(a.value, b.value) || edges.contains {
            $0.relation == .conflicts && $0.effectiveAt <= at &&
                ((exact($0.from, a.id) && exact($0.to, b.id)) || (exact($0.from, b.id) && exact($0.to, a.id)))
        })
    }
    public func resolve(entity: String?, predicate: String, at: UInt64) -> Resolution {
        guard let entity, !entity.isEmpty else { return .abstain(.identityRequired) }
        let candidates = active(at: at).filter { exact($0.entity, entity) && exact($0.predicate, predicate) }
        guard !candidates.isEmpty else { return .abstain(.noEvidence) }
        for i in candidates.indices {
            for j in candidates.indices where j > i {
                if conflicting(candidates[i], candidates[j], at: at) { return .abstain(.conflict(candidates.map(\.id))) }
            }
        }
        return .belief(candidates)
    }
    public func contradictionDensity(at: UInt64) -> Density {
        let candidates = active(at: at)
        var vertices = Set<Int>()
        for i in candidates.indices {
            for j in candidates.indices where j > i {
                if conflicting(candidates[i], candidates[j], at: at) { vertices.insert(i); vertices.insert(j) }
            }
        }
        return Density(conflicting: vertices.count, active: candidates.count)
    }
    private struct Snapshot: Codable { let version: UInt32; let batches: [Batch] }
    /// Version-1 JSON; deterministic for identical accepted append order. Plaintext,
    /// not authenticated. Caller owns privacy and atomic local persistence.
    public func snapshot() throws -> Data {
        let encoder = JSONEncoder(); encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        let bytes: Data
        do { bytes = try encoder.encode(Snapshot(version: 1, batches: batches)) } catch { throw Failure.snapshot }
        guard bytes.count <= Self.maxSnapshotBytes else { throw Failure.limit }
        return bytes
    }
    public static func reload(_ bytes: Data) throws -> Self {
        guard bytes.count <= maxSnapshotBytes else { throw Failure.limit }
        let snapshot: Snapshot
        do {
            // Check every vocabulary level before Codable, which otherwise ignores
            // unknown members. JSONDecoder performs typed integer/string decoding.
            try checkJSONTokens(bytes)
            let root = try JSONSerialization.jsonObject(with: bytes)
            try validateSnapshotShape(root)
            snapshot = try JSONDecoder().decode(Snapshot.self, from: bytes)
        } catch { throw Failure.snapshot }
        guard snapshot.version == 1, snapshot.batches.count <= maxRecords + maxEdges else { throw Failure.snapshot }
        var ledger = Self()
        for batch in snapshot.batches { try ledger.append(batch) }
        return ledger
    }
    private static func validateSnapshotShape(_ root: Any) throws {
        func object(_ value: Any, required: Set<String>, optional: Set<String> = []) throws -> [String: Any] {
            guard let obj = value as? [String: Any], required.isSubset(of: Set(obj.keys)),
                  Set(obj.keys).isSubset(of: required.union(optional)) else { throw Failure.snapshot }
            return obj
        }
        let root = try object(root, required: ["version", "batches"])
        guard let batches = root["batches"] as? [Any], batches.count <= maxRecords + maxEdges else { throw Failure.snapshot }
        for batch in batches {
            let b = try object(batch, required: ["observations", "edges", "cash_out"])
            guard let observations = b["observations"] as? [Any], let edges = b["edges"] as? [Any],
                  let results = b["cash_out"] as? [Any] else { throw Failure.snapshot }
            for observation in observations {
                let o = try object(observation, required: ["id", "entity", "predicate", "value", "source", "observed_at"], optional: ["verified"])
                if let v = o["verified"], !(v is NSNull) { _ = try object(v, required: ["check", "expected"]) }
            }
            for edge in edges { _ = try object(edge, required: ["from", "to", "relation", "effective_at"]) }
            for result in results { _ = try object(result, required: ["claim", "check", "result"]) }
        }
    }
}

// Reject duplicate (including escaped) members before Foundation can collapse them.
// Only the snapshot vocabulary's objects, arrays, strings, null and unsigned integer
// tokens are accepted; bounded depth prevents hostile recursive decoder input.
private func checkJSONTokens(_ data: Data) throws {
    var reader = BeliefJSONTokens(bytes: Array(data))
    try reader.value(depth: 0)
    reader.space()
    guard reader.position == reader.bytes.count else { throw BeliefLedger.Failure.snapshot }
}
private struct BeliefJSONTokens {
    let bytes: [UInt8]
    var position = 0
    mutating func space() {
        while position < bytes.count && [9, 10, 13, 32].contains(bytes[position]) { position += 1 }
    }
    mutating func take(_ byte: UInt8) -> Bool {
        space()
        guard position < bytes.count, bytes[position] == byte else { return false }
        position += 1; return true
    }
    mutating func string() throws -> String {
        space(); let start = position
        guard take(34) else { throw BeliefLedger.Failure.snapshot }
        while position < bytes.count {
            let byte = bytes[position]; position += 1
            if byte == 34 {
                return try JSONDecoder().decode(String.self, from: Data(bytes[start..<position]))
            }
            if byte == 92 { position += 1 }
        }
        throw BeliefLedger.Failure.snapshot
    }
    mutating func value(depth: Int) throws {
        guard depth <= 8 else { throw BeliefLedger.Failure.snapshot }
        space()
        guard position < bytes.count else { throw BeliefLedger.Failure.snapshot }
        if take(123) {
            var keys = Set<[UInt8]>()
            if take(125) { return }
            repeat {
                let name = try string()
                guard keys.insert(key(name)).inserted, take(58) else { throw BeliefLedger.Failure.snapshot }
                try value(depth: depth + 1)
                if take(125) { return }
                guard take(44) else { throw BeliefLedger.Failure.snapshot }
            } while true
        }
        if take(91) {
            if take(93) { return }
            repeat {
                try value(depth: depth + 1)
                if take(93) { return }
                guard take(44) else { throw BeliefLedger.Failure.snapshot }
            } while true
        }
        if bytes[position] == 34 { _ = try string(); return }
        if bytes[position...].starts(with: [110, 117, 108, 108]) { position += 4; return }
        let start = position
        while position < bytes.count, (48...57).contains(bytes[position]) { position += 1 }
        guard position > start, position - start == 1 || bytes[start] != 48,
              UInt64(String(decoding: bytes[start..<position], as: UTF8.self)) != nil else {
            throw BeliefLedger.Failure.snapshot
        }
    }
}

private func key(_ s: String) -> [UInt8] { Array(s.utf8) }
private func exact(_ a: String, _ b: String) -> Bool { a.utf8.elementsEqual(b.utf8) }
private func bounded(_ s: String, _ max: Int) -> Bool { !s.isEmpty && s.utf8.prefix(max + 1).count <= max }
