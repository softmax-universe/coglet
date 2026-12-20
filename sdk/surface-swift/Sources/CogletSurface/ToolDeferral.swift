/// Opt-in history-driven tool/skill presentation and trace-ready attribution.
/// Reuses the revision-pinned ToolCatalogProjector; no second policy engine,
/// provider calls, automatic loading, trace writes, grants or state mutations.
/// A skill may use a stable catalog ID just like a tool. The caller owns schema
/// validity, complete invocation history and authorization at actual execution.
public enum ToolDeferral {
    /// One catalog exposure in a caller-owned request, not cumulative history
    /// spend. Counts must describe the full schema and names-only representation
    /// under the catalog's tokenCountBasis, excluding shared prompt framing.
    public struct Row: Sendable, Equatable, Codable {
        public let toolID: String
        public let deferred: Bool
        public let invocationCount: Int?
        public let suppliedFullSchemaTokens: Int?
        public let suppliedPresentedTokens: Int?
        /// Signed difference, not clamped: a costly stub can have negative savings.
        /// Unknown counts remain nil, never zero or a fabricated estimate.
        public let suppliedTokenOverheadSaved: Int?
    }

    /// Immutable metadata suitable for a caller's trace/spend ledger. Recording
    /// it is explicit and external; this API never touches SurfaceLedgerStore.
    /// Catalog revision and completeness are caller assertions, not provenance.
    public struct Ledger: Sendable, Equatable, Encodable {
        public let revision: UInt64
        public let windowStartInclusive: Int64
        public let windowEndExclusive: Int64
        public let historyEligible: Bool
        public let tokenCountBasis: String?
        /// Catalog order, matching the projection exactly.
        public let tools: [Row]
        public let suppliedTokenOverheadSaved: Int?
        public var accountingBasis: String { "caller_supplied_token_counts" }
        public var measuredProviderSavings: Int? { nil }

        // Include basis/unknown measured savings in serialized trace records.
        private enum CodingKeys: String, CodingKey {
            case revision, windowStartInclusive, windowEndExclusive, historyEligible
            case tokenCountBasis, tools, suppliedTokenOverheadSaved
            case accountingBasis, measuredProviderSavings
        }

        public func encode(to encoder: Encoder) throws {
            var out = encoder.container(keyedBy: CodingKeys.self)
            try out.encode(revision, forKey: .revision)
            try out.encode(windowStartInclusive, forKey: .windowStartInclusive)
            try out.encode(windowEndExclusive, forKey: .windowEndExclusive)
            try out.encode(historyEligible, forKey: .historyEligible)
            try out.encode(tokenCountBasis, forKey: .tokenCountBasis)
            try out.encode(tools, forKey: .tools)
            try out.encode(suppliedTokenOverheadSaved, forKey: .suppliedTokenOverheadSaved)
            try out.encode(accountingBasis, forKey: .accountingBasis)
            try out.encode(measuredProviderSavings, forKey: .measuredProviderSavings)
        }
    }

    public struct Result: Sendable, Equatable {
        public let projection: ToolCatalogProjection
        public let ledger: Ledger
    }

    /// Only zero-use entries in complete history covering the configurable,
    /// nonempty [start, end) window defer. Missing/incomplete history keeps all
    /// schemas full. Requested IDs load exact bytes from the original snapshot
    /// for this result only; later requests do not inherit expansion state.
    /// All validation and finite bounds are those of ToolCatalogProjector.
    public static func project(catalog: ToolCatalogProjector, revision: UInt64,
                               window: ToolCatalogWindow, history: ToolCatalogHistory?,
                               requestedIDs: [String] = []) throws -> Result {
        let projection = try catalog.project(revision: revision, window: window,
                                             history: history, requestedIDs: requestedIDs)
        let rows = zip(catalog.tools, projection.entries).map { tool, entry in
            let deferred: Bool
            switch entry.presentation {
            case .namesOnly: deferred = true
            case .fullSchema: deferred = false
            }
            let saved: Int?
            if let full = tool.suppliedSchemaTokens, let presented = entry.suppliedPresentedTokens {
                // Validated counts are 0...1e9, so subtraction fits Int.
                saved = full - presented
            } else { saved = nil }
            return Row(toolID: tool.id, deferred: deferred, invocationCount: entry.invocationCount,
                       suppliedFullSchemaTokens: tool.suppliedSchemaTokens,
                       suppliedPresentedTokens: entry.suppliedPresentedTokens,
                       suppliedTokenOverheadSaved: saved)
        }
        var total: Int? = 0
        for row in rows {
            guard let saved = row.suppliedTokenOverheadSaved, let current = total else {
                total = nil
                break
            }
            let sum = current.addingReportingOverflow(saved)
            total = sum.overflow ? nil : sum.partialValue
        }
        return Result(projection: projection, ledger: Ledger(revision: revision,
            windowStartInclusive: window.start, windowEndExclusive: window.end,
            historyEligible: projection.historyEligible, tokenCountBasis: catalog.tokenCountBasis,
            tools: rows, suppliedTokenOverheadSaved: total))
    }

    /// Explicit on-demand load, never a provider lookup or permission grant.
    /// Unknown, duplicate or stale IDs refuse atomically. Returned bytes are the
    /// original immutable snapshot, not model-supplied replacement schemas.
    public static func load(catalog: ToolCatalogProjector, revision: UInt64,
                            requestedIDs: [String]) throws -> [ToolCatalogSchema] {
        try catalog.expand(revision: revision, requestedIDs: requestedIDs)
    }
}
