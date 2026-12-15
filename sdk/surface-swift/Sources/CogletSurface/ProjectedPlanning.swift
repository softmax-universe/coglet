/// Local assembly failures. Catalog validation errors are propagated unchanged
/// as `ToolCatalogProjectionError`. No failure publishes a partial request.
public enum ProjectedPlanningError: Swift.Error, Sendable, Equatable {
    case invalidSchemaUTF8(String)
    case invalidLogicalTime
    case invalidOutputLimit
    case outputOverflow
}

/// A completed, offline request. Only `gatewayInput()` goes to the gateway;
/// projection revision, history eligibility and supplied-count accounting remain
/// local. Counts are not measured tokens, cache hits, savings or billing data.
public struct ProjectedPlanningRequest: Sendable, Equatable {
    public let system: String
    public let user: String
    public let projection: ToolCatalogProjection

    public func gatewayInput() -> [String: String] {
        ["system": system, "user": user]
    }

    /// Swift String equality normalizes Unicode; request identity must not.
    public static func == (lhs: Self, rhs: Self) -> Bool {
        lhs.system.utf8.elementsEqual(rhs.system.utf8)
            && lhs.user.utf8.elementsEqual(rhs.user.utf8)
            && lhs.projection == rhs.projection
    }
}

/// Opt-in composition of `ToolCatalogProjector` and `PlanningPrompt`. Takes
/// value snapshots, never changes either API/default, and performs no I/O.
///
/// Schemas are opaque UTF-8 text, not parsed JSON: their exact bytes survive
/// JSON-string escaping and decoding. Non-UTF-8 catalogs refuse rather than
/// replacing bytes. Model replies can select IDs only; they cannot replace the
/// pinned schema text. Deferral/expansion is presentation, never authorization.
public struct ProjectedPlanning: Sendable {
    public static let maximumOutputBytes = 4_194_304
    private let prompt: PlanningPrompt
    private let catalog: ToolCatalogProjector
    private let schemaText: [String: String]
    public let outputByteLimit: Int

    /// Limit is the combined UTF-8 size of the returned system/user strings,
    /// including JSON escaping/framing, not the outer transport serialization.
    public init(prompt: PlanningPrompt, catalog: ToolCatalogProjector,
                outputByteLimit: Int = 1_048_576) throws {
        guard (1...Self.maximumOutputBytes).contains(outputByteLimit) else {
            throw ProjectedPlanningError.invalidOutputLimit
        }
        var text: [String: String] = [:]
        for tool in catalog.tools {
            guard let value = String(validating: tool.schemaBytes, as: UTF8.self),
                  value.utf8.elementsEqual(tool.schemaBytes) else {
                throw ProjectedPlanningError.invalidSchemaUTF8(tool.id)
            }
            text[tool.id] = value
        }
        self.prompt = prompt
        self.catalog = catalog
        self.schemaText = text
        self.outputByteLimit = outputByteLimit
    }

    /// All windows/events must be in the caller's nonnegative logical-time past
    /// (end exclusive, up to 2^53-1). No wall clock or epoch conversion is inferred.
    /// Incomplete/missing history keeps every schema full. Explicit expansion IDs
    /// are validated as one batch against the original revision-pinned catalog.
    /// No state/cursor/budget is consumed, including on refusal.
    public func build(revision: UInt64, logicalTime: Int64,
                      window: ToolCatalogWindow, history: ToolCatalogHistory?,
                      expansionIDs: [String] = []) throws -> ProjectedPlanningRequest {
        // Reuse expansion admission, even for empty batches, before projection.
        let expanded = try catalog.expand(revision: revision, requestedIDs: expansionIDs)
        guard (0...ToolCatalogWindow.maximumTime).contains(logicalTime),
              window.end <= logicalTime,
              history.map({ $0.coverage.end <= logicalTime }) ?? true else {
            throw ProjectedPlanningError.invalidLogicalTime
        }
        let projection = try catalog.project(revision: revision, window: window,
            history: history, requestedIDs: expanded.map(\.id))
        let entries: [PlanningJSON] = projection.entries.map { entry in
            switch entry.presentation {
            case .namesOnly:
                return .object([("id", .string(entry.id)), ("presentation", .string("names_only"))])
            case .fullSchema:
                // Only text from the pinned catalog is reachable here, not reply bytes.
                return .object([("id", .string(entry.id)), ("presentation", .string("full_schema")),
                                ("schema", .string(schemaText[entry.id]!))])
            }
        }
        var assembled = prompt
        assembled.observations = .object([
            ("catalog", .array(entries)), ("observations", prompt.observations)
        ])
        let built = assembled.build()
        guard built.system.utf8.count <= outputByteLimit,
              built.user.utf8.count <= outputByteLimit - built.system.utf8.count else {
            throw ProjectedPlanningError.outputOverflow
        }
        return ProjectedPlanningRequest(system: built.system, user: built.user, projection: projection)
    }
}
