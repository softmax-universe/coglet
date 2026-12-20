/// Pure, bounded accounting of caller-supplied schema token counts, not measured
/// provider costs or savings. No tokenizer, trace reader, deferral or I/O is used.
/// All records (including those outside the window) must describe complete requests.
/// Stable tool IDs must retain the same schema count across the entire input.
public enum ToolOverhead {
    public static let maximumRequests = 10_000
    public static let maximumToolsPerRequest = 128
    public static let maximumInvocationsPerRequest = 256
    public static let maximumDistinctTools = 10_000
    public static let maximumIdentityBytes = 128
    public static let maximumTime: Int64 = 9_007_199_254_740_991
    public static let maximumSchemaTokens: Int64 = 1_000_000_000

    public enum Refusal: Error, Sendable, Equatable {
        case invalidIdentity, invalidWindow, invalidTime, regressedTime
        case invalidTokenCount, inconsistentTokenCount, incompleteObservation
        case duplicateRequest, duplicateTool, duplicateInvocation, absentTool
        case requestLimit, toolLimit, invocationLimit, distinctToolLimit
        case noRequests, overflow
    }

    public struct Tool: Sendable, Equatable {
        public let id: String
        public let schemaTokens: Int64
        public init(id: String, schemaTokens: Int64) {
            self.id = id
            self.schemaTokens = schemaTokens
        }
    }

    public struct Invocation: Sendable, Equatable {
        public let id: String
        public let toolID: String
        public init(id: String, toolID: String) {
            self.id = id
            self.toolID = toolID
        }
    }

    public struct Request: Sendable, Equatable {
        public let id: String
        public let time: Int64
        public let catalogComplete: Bool
        public let invocationsComplete: Bool
        public let tools: [Tool]
        public let invocations: [Invocation]

        /// Completeness is an explicit caller assertion, not inferred from empty arrays.
        public init(id: String, time: Int64, catalogComplete: Bool,
                    invocationsComplete: Bool, tools: [Tool], invocations: [Invocation]) {
            self.id = id
            self.time = time
            self.catalogComplete = catalogComplete
            self.invocationsComplete = invocationsComplete
            self.tools = tools
            self.invocations = invocations
        }
    }

    public struct Window: Sendable, Equatable {
        public let startInclusive: Int64
        public let endExclusive: Int64
        public init(startInclusive: Int64, endExclusive: Int64) {
            self.startInclusive = startInclusive
            self.endExclusive = endExclusive
        }
    }

    public struct Counts: Sendable, Equatable {
        public fileprivate(set) var exposures: Int64 = 0
        public fileprivate(set) var invocations: Int64 = 0
        public fileprivate(set) var requestsWithInvocation: Int64 = 0
        public fileprivate(set) var unusedExposures: Int64 = 0
        public fileprivate(set) var suppliedSchemaTokens: Int64 = 0
        public fileprivate(set) var unusedSuppliedSchemaTokens: Int64 = 0

        fileprivate mutating func add(_ other: Counts) throws {
            exposures = try checkedAdd(exposures, other.exposures)
            invocations = try checkedAdd(invocations, other.invocations)
            requestsWithInvocation = try checkedAdd(requestsWithInvocation, other.requestsWithInvocation)
            unusedExposures = try checkedAdd(unusedExposures, other.unusedExposures)
            suppliedSchemaTokens = try checkedAdd(suppliedSchemaTokens, other.suppliedSchemaTokens)
            unusedSuppliedSchemaTokens = try checkedAdd(unusedSuppliedSchemaTokens, other.unusedSuppliedSchemaTokens)
        }
    }

    public struct Row: Sendable, Equatable {
        public let toolID: String
        public let schemaTokens: Int64
        public let counts: Counts
    }

    public struct Report: Sendable, Equatable {
        public let scopeID: String
        public let tokenCountBasis: String
        public let window: Window
        public let validatedRequests: Int
        public let selectedRequests: Int
        /// Ascending ASCII identity order, independent of catalog ordering.
        public let tools: [Row]
        public let totals: Counts
        public var accountingBasis: String { "caller_supplied_schema_token_counts" }
        /// Always unknown. Supplied counts do not measure actual provider savings.
        public var measuredProviderSavings: Int64? { nil }
        // No input digest: in-memory values have no claimed file/trace provenance.
    }

    /// Returns a complete immutable report or throws; retains no state or partial
    /// output on refusal. Equal timestamps are allowed. The window is nonempty,
    /// start-inclusive/end-exclusive, but may select zero requests.
    ///
    /// Each catalog entry is one exposure per request. Repeated invocations count
    /// separately; use in a later request never erases an earlier unused exposure.
    /// Fixed limits bound temporary state (including global invocation identities).
    /// Caller-owned input allocations are not performed or capped by this function.
    public static func report(scopeID: String, tokenCountBasis: String,
                              requests: [Request], window: Window) throws -> Report {
        try identity(scopeID)
        try identity(tokenCountBasis)
        guard window.startInclusive >= 0, window.endExclusive <= maximumTime,
              window.startInclusive < window.endExclusive else { throw Refusal.invalidWindow }
        guard !requests.isEmpty else { throw Refusal.noRequests }
        guard requests.count <= maximumRequests else { throw Refusal.requestLimit }
        var requestIDs = Set<String>()
        var invocationIDs = Set<String>()
        var schemaCounts: [String: Int64] = [:]
        var rows: [String: Counts] = [:]
        var lastTime: Int64 = 0
        var selected = 0
        for request in requests {
            try identity(request.id)
            guard requestIDs.insert(request.id).inserted else { throw Refusal.duplicateRequest }
            guard (0...maximumTime).contains(request.time) else { throw Refusal.invalidTime }
            guard request.time >= lastTime else { throw Refusal.regressedTime }
            lastTime = request.time
            guard request.catalogComplete, request.invocationsComplete else {
                throw Refusal.incompleteObservation
            }
            guard request.tools.count <= maximumToolsPerRequest else { throw Refusal.toolLimit }
            guard request.invocations.count <= maximumInvocationsPerRequest else {
                throw Refusal.invocationLimit
            }
            var catalog: [String: Int64] = [:]
            var used: [String: Int64] = [:]
            for tool in request.tools {
                try identity(tool.id)
                guard (0...maximumSchemaTokens).contains(tool.schemaTokens) else {
                    throw Refusal.invalidTokenCount
                }
                guard catalog[tool.id] == nil else { throw Refusal.duplicateTool }
                if let previous = schemaCounts[tool.id], previous != tool.schemaTokens {
                    throw Refusal.inconsistentTokenCount
                }
                schemaCounts[tool.id] = tool.schemaTokens
                guard schemaCounts.count <= maximumDistinctTools else { throw Refusal.distinctToolLimit }
                catalog[tool.id] = tool.schemaTokens
            }
            for invocation in request.invocations {
                try identity(invocation.id)
                try identity(invocation.toolID)
                guard invocationIDs.insert(invocation.id).inserted else { throw Refusal.duplicateInvocation }
                guard catalog[invocation.toolID] != nil else { throw Refusal.absentTool }
                used[invocation.toolID] = try checkedAdd(used[invocation.toolID, default: 0], 1)
            }
            guard window.startInclusive <= request.time, request.time < window.endExclusive else { continue }
            selected += 1
            for (id, tokens) in catalog {
                let calls = used[id, default: 0]
                let delta = Counts(exposures: 1, invocations: calls,
                                   requestsWithInvocation: calls > 0 ? 1 : 0,
                                   unusedExposures: calls == 0 ? 1 : 0,
                                   suppliedSchemaTokens: tokens,
                                   unusedSuppliedSchemaTokens: calls == 0 ? tokens : 0)
                var counts = rows[id, default: Counts()]
                try counts.add(delta)
                rows[id] = counts
            }
        }
        var totals = Counts()
        let ordered = try rows.keys.sorted().map { id in
            let counts = rows[id]!
            try totals.add(counts)
            return Row(toolID: id, schemaTokens: schemaCounts[id]!, counts: counts)
        }
        return Report(scopeID: scopeID, tokenCountBasis: tokenCountBasis, window: window,
                      validatedRequests: requests.count, selectedRequests: selected,
                      tools: ordered, totals: totals)
    }

    private static func checkedAdd(_ left: Int64, _ right: Int64) throws -> Int64 {
        let sum = left.addingReportingOverflow(right)
        guard !sum.overflow else { throw Refusal.overflow }
        return sum.partialValue
    }

    private static func identity(_ value: String) throws {
        // Check length before allocating any key; ASCII grammar also avoids Unicode
        // normalization/equality ambiguities in Swift String dictionary keys.
        guard !value.isEmpty, value.utf8.count <= maximumIdentityBytes,
              value.utf8.allSatisfy({ byte in
                  (65...90).contains(byte) || (97...122).contains(byte) ||
                  (48...57).contains(byte) || [45, 46, 58, 95].contains(byte)
              }) else { throw Refusal.invalidIdentity }
    }
}
