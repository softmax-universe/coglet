/// A refusal of the complete caller snapshot; no partial projection is returned.
public enum MemoryViewProjectionError: Error, Sendable, Equatable {
    case limit(String)
    case invalidID
    case duplicateID
}

/// Already-authorized metadata only, not a handle for fetching private memory.
/// The writer is implicitly a witness even when absent from `witnessIDs`.
public struct MemoryViewRecord: Sendable {
    public let id: String
    public let writerID: String
    public let witnessIDs: [String]

    public init(id: String, writerID: String, witnessIDs: [String] = []) {
        self.id = id
        self.writerID = writerID
        self.witnessIDs = witnessIDs
    }
}

public enum MemoryViewSharing: Sendable {
    case shared
    case perCharacter
}

/// Current membership, supplied afresh by the caller for each projection.
public struct MemoryViewGroup: Sendable {
    public let id: String
    public let sharing: MemoryViewSharing
    public let memberIDs: [String]

    public init(id: String, sharing: MemoryViewSharing, memberIDs: [String]) {
        self.id = id
        self.sharing = sharing
        self.memberIDs = memberIDs
    }
}

/// Pure ADVISORY presentation filtering over already-authorized caller snapshots.
/// NOT an authorization boundary: callers must authorize the COMPLETE input before
/// invoking this helper, including records that will be excluded. Returned IDs do
/// not grant access, change grants, or authorize private-memory reads.
///
/// Include a record if the reader witnessed it (the writer always counts), or if
/// a witness belongs to a current Shared group containing the reader. PerCharacter
/// groups never broaden the view. Sharing is one-hop only: seeing a record never
/// adds the reader to its witnesses or transfers knowledge into another group.
/// Reproject with current membership after departure; no membership or projection
/// is retained. No mutation, storage, I/O, providers or prompt injection occurs.
///
/// IDs are nonempty, control-free, at most 128 UTF-8 bytes, with raw UTF-8 identity
/// and sorting (no normalization or case folding). Duplicates within each record-ID,
/// group-ID, witness or member collection refuse; IDs may recur across collections.
/// The writer may also appear once in its explicit witness list; the effective
/// witness set including the writer must fit the 64-witness bound. All bounds are
/// inclusive and all input is validated, including excluded records/unused groups.
public enum MemoryViewProjection {
    public static let maximumRecords = 2048
    public static let maximumGroups = 64
    public static let maximumWitnesses = 64
    public static let maximumMembers = 64
    public static let maximumIDBytes = 128

    /// Returns IDs only; caller-owned payloads can then enter RecallSelection and
    /// ReaderPerspective explicitly. Match returned IDs by UTF-8, not Swift String
    /// equality (which treats canonically equivalent spellings as identical).
    public static func project(
        records: [MemoryViewRecord], readerID: String, groups: [MemoryViewGroup] = []
    ) throws -> [String] {
        guard records.count <= maximumRecords else { throw MemoryViewProjectionError.limit("records") }
        guard groups.count <= maximumGroups else { throw MemoryViewProjectionError.limit("groups") }
        let reader = try key(readerID)
        var recordIDs = Set<[UInt8]>()
        var witnesses: [Set<[UInt8]>] = []
        for record in records {
            let id = try key(record.id)
            guard recordIDs.insert(id).inserted else { throw MemoryViewProjectionError.duplicateID }
            let writer = try key(record.writerID)
            var known = try collection(record.witnessIDs, maximum: maximumWitnesses, field: "witnesses")
            known.insert(writer)
            guard known.count <= maximumWitnesses else { throw MemoryViewProjectionError.limit("witnesses") }
            witnesses.append(known)
        }
        var groupIDs = Set<[UInt8]>()
        var sharedPeers = Set<[UInt8]>()
        for group in groups {
            let id = try key(group.id)
            guard groupIDs.insert(id).inserted else { throw MemoryViewProjectionError.duplicateID }
            let members = try collection(group.memberIDs, maximum: maximumMembers, field: "members")
            if group.sharing == .shared && members.contains(reader) {
                sharedPeers.formUnion(members)
            }
        }
        return records.indices.filter {
            witnesses[$0].contains(reader) || !witnesses[$0].isDisjoint(with: sharedPeers)
        }.map { records[$0].id }.sorted { $0.utf8.lexicographicallyPrecedes($1.utf8) }
    }

    private static func key(_ id: String) throws -> [UInt8] {
        guard id.utf8.prefix(maximumIDBytes + 1).count <= maximumIDBytes else {
            throw MemoryViewProjectionError.limit("id bytes")
        }
        guard !id.isEmpty,
              !id.unicodeScalars.contains(where: { $0.properties.generalCategory == .control }) else {
            throw MemoryViewProjectionError.invalidID
        }
        return Array(id.utf8)
    }

    private static func collection(_ ids: [String], maximum: Int, field: String) throws -> Set<[UInt8]> {
        guard ids.count <= maximum else { throw MemoryViewProjectionError.limit(field) }
        var result = Set<[UInt8]>()
        for id in ids {
            guard result.insert(try key(id)).inserted else { throw MemoryViewProjectionError.duplicateID }
        }
        return result
    }
}
