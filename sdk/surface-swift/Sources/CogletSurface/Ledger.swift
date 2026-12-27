import Foundation
import CogletTypes
#if canImport(Darwin)
import Darwin
#else
import Glibc
#endif

/// A snapshot is committed before receipts or native effects are released. Store
/// implementations must make save durable atomically, or throw. Never fall back
/// to an empty store on corruption/loss. A finished or rejected record is kept
/// for at least 24h after the later of its end time and deadline, then may be
/// dropped; pending records are kept. A full ledger refuses new IDs.
public protocol SurfaceLedgerStore: AnyObject {
    func load() throws -> [UInt8]
    func save(_ bytes: [UInt8]) throws
}

// Storage policy, not a wire limit. Keep readers and writers in agreement.
enum LedgerSizePolicy {
    static let maximumBytes: Int64 = 268_435_456
    static func accepts(_ count: Int64, maximum: Int64 = maximumBytes) -> Bool {
        count > 0 && count <= maximum && maximum <= maximumBytes
    }
}

/// The supervisor provisions a new private directory once per NEW identity.
/// Reopening an identity requires the existing file. Lost files are fatal.
public final class FileSurfaceLedger: SurfaceLedgerStore {
    private let url: URL
    public init(directory: URL, newIdentity: Bool = false) throws {
        url = directory.appendingPathComponent("ledger.cbor")
        if newIdentity {
            guard mkdir(directory.path, 0o700) == 0 else { throw SurfaceFailure.system(errno) }
            do { try save(try CBORCodec.encodeProfile(.map([]))) }
            catch { try? FileManager.default.removeItem(at: directory); throw error }
        }
        var info = stat()
        guard lstat(directory.path, &info) == 0,
              info.st_mode & mode_t(S_IFMT) == mode_t(S_IFDIR),
              info.st_uid == getuid(), info.st_mode & 0o777 == 0o700 else { throw SurfaceFailure.unauthenticated }
        guard FileManager.default.fileExists(atPath: url.path) else {
            throw SurfaceFailure.protocolViolation("lost ledger: reconcile and rotate surface identity")
        }
    }
    public func load() throws -> [UInt8] {
        var info = stat()
        guard lstat(url.path, &info) == 0, info.st_mode & mode_t(S_IFMT) == mode_t(S_IFREG),
              info.st_uid == getuid(), info.st_mode & 0o777 == 0o600,
              LedgerSizePolicy.accepts(Int64(info.st_size)) else { throw SurfaceFailure.unauthenticated }
        return Array(try Data(contentsOf: url))
    }
    public func save(_ bytes: [UInt8]) throws {
        try save(bytes, maximumBytes: LedgerSizePolicy.maximumBytes)
    }
    // Internal limit seam exercises the real writer without huge test buffers.
    func save(_ bytes: [UInt8], maximumBytes: Int64) throws {
        guard LedgerSizePolicy.accepts(Int64(bytes.count), maximum: maximumBytes) else {
            throw SurfaceFailure.exhausted
        }
        // Data.atomic alone does not promise crash durability. fsync the temporary
        // file BEFORE rename and the directory AFTER rename.
        let temporary = url.deletingLastPathComponent().appendingPathComponent(".ledger-" + UUID().uuidString)
        let fd = open(temporary.path, O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC, 0o600)
        guard fd >= 0 else { throw SurfaceFailure.system(errno) }
        defer {
#if canImport(Darwin)
            _ = Darwin.close(fd)
#else
            _ = Glibc.close(fd)
#endif
            _ = unlink(temporary.path)
        }
        try bytes.withUnsafeBytes { buffer in
            var offset = 0
            while offset < bytes.count {
                let n = write(fd, buffer.baseAddress!.advanced(by: offset), bytes.count - offset)
                if n < 0, errno == EINTR { continue }
                guard n > 0 else { throw SurfaceFailure.system(errno) }
                offset += n
            }
        }
        guard fsync(fd) == 0, rename(temporary.path, url.path) == 0 else { throw SurfaceFailure.system(errno) }
        let parent = open(url.deletingLastPathComponent().path, O_RDONLY | O_CLOEXEC)
        guard parent >= 0 else { throw SurfaceFailure.system(errno) }
        defer {
#if canImport(Darwin)
            _ = Darwin.close(parent)
#else
            _ = Glibc.close(parent)
#endif
        }
        guard fsync(parent) == 0 else { throw SurfaceFailure.system(errno) }
    }
}

public struct SurfaceActionRecord {
    public let envelope: [UInt8]
    public let accept: CBORValue
    public var outcome: CBORValue?
    var age: SurfaceRecordAge?
    init(envelope: [UInt8], accept: CBORValue, outcome: CBORValue? = nil, age: SurfaceRecordAge? = nil) {
        self.envelope = envelope; self.accept = accept; self.outcome = outcome; self.age = age
    }
    /// Rejected or with an outcome. Only such a record can ever be dropped.
    var isFinal: Bool { outcome != nil || accept["accepted"] != .boolean(true) }
}

/// Where a final record's retention window starts, on the host's clock. `since`
/// is at or after its end time and moves back to `now` if the clock restarted.
/// `hold` is how far the deadline lay beyond that: a duration, so it survives.
struct SurfaceRecordAge: Equatable {
    var since: UInt64
    let hold: UInt64
}

/// Internal durable state; not a wire schema and not a second authority catalog.
final class SurfaceLedger {
    let store: any SurfaceLedgerStore
    let identity: String
    let contractProfile: SurfaceContractProfile
    let catalogPin: String?
    var epoch: UInt64 = 0
    var workEpoch: UInt64 = 0
    var sequence: UInt64 = 0
    var killed = false
    // Write-ahead authority marker. A missing marker in an old snapshot is
    // uncertain, not proof of an orderly shutdown.
    var running = false
    var records: [String: SurfaceActionRecord] = [:]
    init(store: any SurfaceLedgerStore, identity: String, contractProfile: SurfaceContractProfile = .surface01, catalogPin: String? = nil) throws {
        self.store = store; self.identity = identity
        self.contractProfile = contractProfile; self.catalogPin = catalogPin
        let root = try CBORCodec.decodeProfile(store.load())
        if root == .map([]) { try save(); return }
        let savedProfile = root["contract_profile"] ?? .text(SurfaceContractProfile.surface01.rawValue)
        let savedPin = root["catalog_pin"] ?? .null
        guard savedProfile == .text(contractProfile.rawValue), savedPin == (catalogPin.map(CBORValue.text) ?? .null) else {
            throw SurfaceFailure.protocolViolation("ledger catalog/profile identity mismatch")
        }
        guard root["identity"] == .text(identity), case .unsigned(let epoch) = root["epoch"],
              case .unsigned(let sequence) = root["sequence"], case .boolean(let killed) = root["killed"],
              case .map(let rows) = root["records"] else { throw SurfaceFailure.protocolViolation("invalid/lost identity ledger") }
        self.epoch = epoch; self.sequence = sequence; self.killed = killed
        if let saved = root["work_epoch"] {
            guard case .unsigned(let value) = saved else { throw SurfaceFailure.protocolViolation("invalid work epoch") }; workEpoch = value
        }
        running = root["running"] != .boolean(false)
        if running { self.killed = true }
        for row in rows {
            guard case .text(let encoded) = row.value["envelope"], let raw = Data(base64Encoded: encoded) else {
                throw SurfaceFailure.protocolViolation("corrupt action ledger")
            }
            let accept: CBORValue
            let outcome: CBORValue?
            switch (row.value["accept"], row.value["outcome"]) {
            case (.text(let encodedAccept), .text(let encodedOutcome)):
                accept = try Self.decodeReceipt(encodedAccept)
                outcome = try Self.decodeReceipt(encodedOutcome)
            case (.text(let encodedAccept), .null):
                accept = try Self.decodeReceipt(encodedAccept)
                outcome = nil
            case (.map(let entries), .array(let outcomes)) where outcomes.count <= 1:
                // Legacy snapshots embedded receipt trees directly. The disjoint
                // map/array versus text/(text|null) pairs prevent format guessing.
                accept = .map(entries)
                outcome = outcomes.first
            default:
                throw SurfaceFailure.protocolViolation("corrupt action ledger")
            }
            let bytes = Array(raw)
            let envelope = try SurfaceWire.decode(bytes, from: .runtime, contractProfile: contractProfile)
            guard envelope["type"] == .text("act"), let action = envelope["body"]?["action"],
                  let owner = action["coglet"]?.textValue, let id = action["id"]?.textValue,
                  row.key == owner + "/" + id, accept["id"] == action["id"],
                  accept["correlation_id"] == action["correlation_id"] else { throw SurfaceFailure.protocolViolation("corrupt ledger key") }
            _ = try SurfaceWire.encode(.message("accept", accept), from: .surface, contractProfile: contractProfile)
            if let outcome {
                try CBORCodec.validate("common::action-outcome", outcome)
                guard accept["accepted"] == .boolean(true), outcome["id"] == action["id"],
                      outcome["correlation_id"] == action["correlation_id"] else { throw SurfaceFailure.protocolViolation("corrupt ledger outcome") }
            }
            // Both keys are optional: older ledgers have neither.
            let age: SurfaceRecordAge?
            switch (row.value["retain_since"], row.value["retain_hold"]) {
            case (nil, nil): age = nil
            case (.unsigned(let since), .unsigned(let hold)): age = .init(since: since, hold: hold)
            default: throw SurfaceFailure.protocolViolation("corrupt action ledger")
            }
            records[row.key] = .init(envelope: bytes, accept: accept, outcome: outcome, age: age)
        }
    }
    static let retentionMicroseconds: UInt64 = 24 * 60 * 60 * 1_000_000
    private static let maximumDeadlineLead: UInt64 = 60_000_000

    /// Marks the ledger running and ends what was pending with `failed`, then
    /// prunes. The caller saves, so records from before a clock restart age from here.
    func recover(now: UInt64, failed: (SurfaceActionRecord) -> CBORValue) throws {
        running = true
        for (key, record) in records where !record.isFinal {
            records[key]?.outcome = failed(record)
        }
        try prune(now: now)
    }

    /// Drops final records whose window has passed. A new final record gets its
    /// window here, so the window never starts before the record ended. A record
    /// stamped later than `now` (the clock restarted) ages from `now`.
    /// `now` must be a fresh clock reading: a stale one ends the window early.
    func prune(now: UInt64) throws {
        for (key, record) in records where record.isFinal {
            guard var age = record.age else { records[key]?.age = try newAge(record, now: now); continue }
            if age.since > now {
                age.since = now; records[key]?.age = age
            } else if now - age.since >= age.hold, now - age.since - age.hold >= Self.retentionMicroseconds {
                records[key] = nil
            }
        }
    }
    private func newAge(_ record: SurfaceActionRecord, now: UInt64) throws -> SurfaceRecordAge {
        let message = try SurfaceWire.decode(record.envelope, from: .runtime, contractProfile: contractProfile)
        let deadline = message["body"]!["action"]!["deadline"]!.uintValue!
        var hold = deadline > now ? deadline - now : 0
        // Admission bounds the lead, so a larger one on an admitted action is a
        // deadline from before the clock restarted. A rejected one may be real.
        if record.accept["accepted"] == .boolean(true) { hold = min(hold, Self.maximumDeadlineLead) }
        return .init(since: now, hold: hold)
    }
    private static func encodeReceipt(_ value: CBORValue) throws -> CBORValue {
        .text(Data(try CBORCodec.encodeProfile(value)).base64EncodedString())
    }
    private static func decodeReceipt(_ encoded: String) throws -> CBORValue {
        guard let raw = Data(base64Encoded: encoded) else {
            throw SurfaceFailure.protocolViolation("corrupt opaque receipt")
        }
        return try CBORCodec.decodeProfile(Array(raw))
    }
    func save() throws {
        let rows = try records.sorted { $0.key < $1.key }.map { key, record in
            // Base64 is internal storage, not a new wire type. Keeping all
            // wire values opaque preserves their independent depth budgets.
            var fields: [(String, CBORValue)] = [
                ("envelope", .text(Data(record.envelope).base64EncodedString())),
                ("accept", try Self.encodeReceipt(record.accept)),
                ("outcome", try record.outcome.map(Self.encodeReceipt) ?? .null)]
            // Older loaders ignore these keys.
            if let age = record.age {
                fields += [("retain_since", .unsigned(age.since)), ("retain_hold", .unsigned(age.hold))]
            }
            return CBORMapEntry(key, .record(fields))
        }
        let bytes = try CBORCodec.encodeProfile(.record([
            ("identity", .text(identity)), ("contract_profile", .text(contractProfile.rawValue)),
            ("catalog_pin", catalogPin.map(CBORValue.text) ?? .null),
            ("epoch", .unsigned(epoch)), ("work_epoch", .unsigned(workEpoch)), ("sequence", .unsigned(sequence)),
            ("killed", .boolean(killed)), ("running", .boolean(running)), ("records", .map(rows))]))
        guard LedgerSizePolicy.accepts(Int64(bytes.count)) else { throw SurfaceFailure.exhausted }
        try store.save(bytes)
    }
}

extension CBORValue {
    var textValue: String? { if case .text(let value) = self { value } else { nil } }
    var uintValue: UInt64? { if case .unsigned(let value) = self { value } else { nil } }
    var arrayValue: [CBORValue]? { if case .array(let value) = self { value } else { nil } }
}
