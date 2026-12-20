/// Opt-in, offline prompt-presentation utility. No provider, clock, tokenizer,
/// transport, grants or automatic deferral. The caller owns schema validity,
/// history provenance/completeness and current authorization at actual invocation.
/// A revision pins this immutable snapshot, not an externally authenticated hash.
public enum ToolCatalogProjectionError: Swift.Error, Sendable, Equatable {
    case invalidIdentity
    case invalidWindow
    case invalidCount
    case duplicateID(String)
    case unknownID(String)
    case revisionMismatch
    case timeRegression
    case eventOutsideHistory
    case resourceExhausted
}

/// Raw caller-owned schema bytes are retained verbatim, never parsed/re-encoded.
/// Token counts describe precisely these schema bytes and the caller's names-only
/// representation under the catalog's supplied basis; nil means unknown, not zero.
public struct ToolCatalogSchema: Sendable, Equatable {
    public let id: String
    public let schemaBytes: [UInt8]
    public let suppliedSchemaTokens: Int?
    public let suppliedNameTokens: Int?

    public init(id: String, schemaBytes: [UInt8], suppliedSchemaTokens: Int? = nil,
                suppliedNameTokens: Int? = nil) {
        self.id = id
        self.schemaBytes = Array(schemaBytes)
        self.suppliedSchemaTokens = suppliedSchemaTokens
        self.suppliedNameTokens = suppliedNameTokens
    }
}

/// Nonnegative caller-defined logical time, start inclusive / end exclusive.
/// No wall clock or duration is inferred. A nonempty window is required.
public struct ToolCatalogWindow: Sendable, Equatable {
    public static let maximumTime: Int64 = 9_007_199_254_740_991
    public let start: Int64
    public let end: Int64

    public init(start: Int64, end: Int64) throws {
        guard start >= 0, start < end, end <= Self.maximumTime else {
            throw ToolCatalogProjectionError.invalidWindow
        }
        self.start = start
        self.end = end
    }
}

public struct ToolCatalogInvocation: Sendable, Equatable {
    public let id: String
    public let toolID: String
    public let time: Int64

    public init(id: String, toolID: String, time: Int64) {
        self.id = id
        self.toolID = toolID
        self.time = time
    }
}

/// `complete` asserts ALL invocations in coverage, including failed calls, are
/// present. Unknown/truncated observations must use false (or nil history).
/// The utility validates consistency, not the truth of this caller assertion.
public struct ToolCatalogHistory: Sendable, Equatable {
    public let revision: UInt64
    public let coverage: ToolCatalogWindow
    public let complete: Bool
    public let invocations: [ToolCatalogInvocation]

    public init(revision: UInt64, coverage: ToolCatalogWindow, complete: Bool,
                invocations: [ToolCatalogInvocation]) {
        self.revision = revision
        self.coverage = coverage
        self.complete = complete
        self.invocations = invocations
    }
}

public enum ToolCatalogPresentation: Sendable, Equatable {
    case fullSchema([UInt8])
    case namesOnly
}

public struct ToolCatalogProjectedEntry: Sendable, Equatable {
    public let id: String
    public let presentation: ToolCatalogPresentation
    /// Known only when the entire requested window has complete history.
    public let invocationCount: Int?
    public let suppliedPresentedTokens: Int?
}

/// Supplied-count accounting only: not measured input/billed tokens, savings,
/// cache hits or dollars. Shared prompt framing is not modeled. Totals remain
/// unknown if any contributing count is unknown. Empty catalogs total zero.
public struct ToolCatalogAccounting: Sendable, Equatable {
    public let tokenCountBasis: String?
    public let suppliedFullSchemaTokens: Int?
    public let suppliedPresentedTokens: Int?
    public var accountingBasis: String { "caller_supplied_token_counts" }
    public var measuredProviderSavings: Int? { nil }
}

public struct ToolCatalogProjection: Sendable, Equatable {
    public let revision: UInt64
    public let window: ToolCatalogWindow
    public let historyEligible: Bool
    /// Always catalog order, regardless of event or requested-ID order.
    public let entries: [ToolCatalogProjectedEntry]
    public let accounting: ToolCatalogAccounting
}

/// Immutable, bounded, revision-pinned catalog. All operations validate the whole
/// input before returning any output. Failures never update a cursor, consume a
/// shared budget, truncate history or publish a partial projection/expansion.
public struct ToolCatalogProjector: Sendable {
    public static let maximumTools = 128
    public static let maximumSchemaBytes = 65_536
    public static let maximumCatalogBytes = 1_048_576
    public static let maximumInvocations = 4_096
    public static let maximumSuppliedTokens = 1_000_000_000
    public let revision: UInt64
    public let tools: [ToolCatalogSchema]
    public let tokenCountBasis: String?
    private let index: [String: Int]

    /// IDs and count basis are 1...128 ASCII [A-Za-z0-9_.:-] bytes. This avoids
    /// Unicode-normalizing identity comparisons. Schemas are opaque nonempty
    /// bytes; this is not a schema validator or permission/catalog registration.
    public init(revision: UInt64, tools: [ToolCatalogSchema], tokenCountBasis: String? = nil) throws {
        guard tools.count <= Self.maximumTools else {
            throw ToolCatalogProjectionError.resourceExhausted
        }
        if let basis = tokenCountBasis { try Self.identity(basis) }
        var index: [String: Int] = [:]
        var bytes = 0
        for (position, tool) in tools.enumerated() {
            try Self.identity(tool.id)
            guard index.updateValue(position, forKey: tool.id) == nil else {
                throw ToolCatalogProjectionError.duplicateID(tool.id)
            }
            guard !tool.schemaBytes.isEmpty,
                  tool.schemaBytes.count <= Self.maximumSchemaBytes,
                  tool.schemaBytes.count <= Self.maximumCatalogBytes - bytes else {
                throw ToolCatalogProjectionError.resourceExhausted
            }
            bytes += tool.schemaBytes.count
            for count in [tool.suppliedSchemaTokens, tool.suppliedNameTokens] {
                if let count {
                    guard tokenCountBasis != nil, (0...Self.maximumSuppliedTokens).contains(count) else {
                        throw ToolCatalogProjectionError.invalidCount
                    }
                }
            }
        }
        self.revision = revision
        self.tools = tools
        self.tokenCountBasis = tokenCountBasis
        self.index = index
    }

    /// Only zero-use tools in a fully covered, complete window defer. Missing,
    /// incomplete or insufficient coverage keeps EVERY schema full and counts
    /// unknown. Requested tools and tools invoked in the window always stay full.
    /// Even ineligible history must validate: bad observations are not ignored.
    public func project(revision: UInt64, window: ToolCatalogWindow,
                        history: ToolCatalogHistory?, requestedIDs: [String] = []) throws -> ToolCatalogProjection {
        try checkRevision(revision)
        let requested = try validatedIDs(requestedIDs)
        var used: [String: Int] = [:]
        var eligible = false
        if let history {
            try checkRevision(history.revision)
            guard history.invocations.count <= Self.maximumInvocations else {
                throw ToolCatalogProjectionError.resourceExhausted
            }
            var seen = Set<String>()
            var previous: Int64? = nil
            for event in history.invocations {
                try Self.identity(event.id)
                try requireTool(event.toolID)
                guard seen.insert(event.id).inserted else {
                    throw ToolCatalogProjectionError.duplicateID(event.id)
                }
                if let previous, event.time < previous { throw ToolCatalogProjectionError.timeRegression }
                guard event.time >= history.coverage.start, event.time < history.coverage.end else {
                    throw ToolCatalogProjectionError.eventOutsideHistory
                }
                previous = event.time
                if event.time >= window.start, event.time < window.end {
                    used[event.toolID, default: 0] += 1
                }
            }
            eligible = history.complete && history.coverage.start <= window.start && history.coverage.end >= window.end
        }
        let entries = tools.map { tool in
            let count: Int? = eligible ? used[tool.id, default: 0] : nil
            let deferred = count == 0 && !requested.contains(tool.id)
            return ToolCatalogProjectedEntry(id: tool.id,
                presentation: deferred ? .namesOnly : .fullSchema(tool.schemaBytes),
                invocationCount: count,
                suppliedPresentedTokens: deferred ? tool.suppliedNameTokens : tool.suppliedSchemaTokens)
        }
        return ToolCatalogProjection(revision: revision, window: window, historyEligible: eligible,
            entries: entries, accounting: ToolCatalogAccounting(tokenCountBasis: tokenCountBasis,
                suppliedFullSchemaTokens: Self.total(tools.map(\.suppliedSchemaTokens)),
                suppliedPresentedTokens: Self.total(entries.map(\.suppliedPresentedTokens))))
    }

    /// Exact offline expansion from this snapshot, in catalog order. A stub does
    /// not confer authority and cannot supply replacement schema bytes. Revision
    /// is mandatory; unknown/duplicate requests reject the ENTIRE batch.
    public func expand(revision: UInt64, requestedIDs: [String]) throws -> [ToolCatalogSchema] {
        try checkRevision(revision)
        let requested = try validatedIDs(requestedIDs)
        return tools.filter { requested.contains($0.id) }
    }

    private func checkRevision(_ revision: UInt64) throws {
        guard revision == self.revision else { throw ToolCatalogProjectionError.revisionMismatch }
    }

    private func requireTool(_ id: String) throws {
        try Self.identity(id)
        guard index[id] != nil else { throw ToolCatalogProjectionError.unknownID(id) }
    }

    private func validatedIDs(_ ids: [String]) throws -> Set<String> {
        guard ids.count <= Self.maximumTools else { throw ToolCatalogProjectionError.resourceExhausted }
        var seen = Set<String>()
        for id in ids {
            try requireTool(id)
            guard seen.insert(id).inserted else { throw ToolCatalogProjectionError.duplicateID(id) }
        }
        return seen
    }

    private static func identity(_ value: String) throws {
        let bytes = Array(value.utf8)
        guard (1...128).contains(bytes.count),
              bytes.allSatisfy({ byte in
                  (0x41...0x5A).contains(byte) || (0x61...0x7A).contains(byte)
                      || (0x30...0x39).contains(byte)
                      || byte == 0x5F || byte == 0x2E || byte == 0x3A || byte == 0x2D
              }) else { throw ToolCatalogProjectionError.invalidIdentity }
    }

    private static func total(_ counts: [Int?]) -> Int? {
        // 128 tools * 1e9 fits Int64. Checked arithmetic also supports smaller Int.
        var total = 0
        for count in counts {
            guard let count else { return nil }
            let sum = total.addingReportingOverflow(count)
            guard !sum.overflow else { return nil }
            total = sum.partialValue
        }
        return total
    }
}
