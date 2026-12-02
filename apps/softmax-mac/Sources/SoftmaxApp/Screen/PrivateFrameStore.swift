import Foundation
import CryptoKit
import Darwin
import Security
import CogletTypes

/// Closed error taxonomy for `screen.perception` operations.
public enum ScreenPerceptionError: Swift.Error, Equatable, Sendable {
    case invalidArguments
    case permissionDenied
    case resourceExhausted
    case notFound
    case unavailable
    case unsupported
    case internalError

    public var wireCode: String {
        switch self {
        case .invalidArguments: return "invalid_arguments"
        case .permissionDenied: return "permission_denied"
        case .resourceExhausted: return "resource_exhausted"
        case .notFound: return "not_found"
        case .unavailable: return "unavailable"
        case .unsupported: return "unsupported"
        case .internalError: return "internal"
        }
    }
}

/// Reason emitted in `screen.revoked` and passed to `PrivateFrameStore.purge(reason:)`.
public enum ScreenRevocationReason: String, Sendable, Equatable, CaseIterable {
    case tccRevoked = "tcc_revoked"
    case policyDisabled = "policy_disabled"
    case sessionClosed = "session_closed"
}

/// Allowed image MIME types in `screen.catalog.v1.json`.
public enum ScreenImageMime: String, Sendable, Equatable, CaseIterable {
    case jpeg = "image/jpeg"
    case png = "image/png"
}

/// Float-free integer display/window geometry matching `screen-rect` (`RectPx`).
public struct RectPx: Sendable, Equatable {
    public static let minCoordinate: Int64 = Int64(Int32.min)
    public static let maxCoordinate: Int64 = Int64(Int32.max)
    public static let minDimension: UInt64 = 1
    public static let maxDimension: UInt64 = 32_768
    public static let minScaleMilli: UInt64 = 1_000
    public static let maxScaleMilli: UInt64 = 4_000

    public let displayID: UInt64
    public let x: Int64
    public let y: Int64
    public let width: UInt64
    public let height: UInt64
    public let scaleMilli: UInt64

    public init(
        displayID: UInt64,
        x: Int64,
        y: Int64,
        width: UInt64,
        height: UInt64,
        scaleMilli: UInt64
    ) throws {
        guard (Self.minCoordinate...Self.maxCoordinate).contains(x),
              (Self.minCoordinate...Self.maxCoordinate).contains(y),
              (Self.minDimension...Self.maxDimension).contains(width),
              (Self.minDimension...Self.maxDimension).contains(height),
              (Self.minScaleMilli...Self.maxScaleMilli).contains(scaleMilli) else {
            throw ScreenPerceptionError.invalidArguments
        }
        self.displayID = displayID
        self.x = x
        self.y = y
        self.width = width
        self.height = height
        self.scaleMilli = scaleMilli
    }

    /// Clamps raw screen coordinates into valid `RectPx` integer bounds.
    /// Clamps in `Double` before integer conversion so extreme finite values (e.g. `1e20`) never trap.
    public static func clamped(
        displayID: UInt64,
        x: Double,
        y: Double,
        width: Double,
        height: Double,
        scaleFactor: Double
    ) -> RectPx {
        let clampedX = clampDoubleToInt64(x, min: minCoordinate, max: maxCoordinate)
        let clampedY = clampDoubleToInt64(y, min: minCoordinate, max: maxCoordinate)
        let clampedW = clampDoubleToUInt64(width, min: minDimension, max: maxDimension, rounding: .up, fallback: minDimension)
        let clampedH = clampDoubleToUInt64(height, min: minDimension, max: maxDimension, rounding: .up, fallback: minDimension)
        let clampedScale = clampDoubleToUInt64(
            scaleFactor.isFinite && scaleFactor > 0 ? scaleFactor * 1000.0 : .nan,
            min: minScaleMilli,
            max: maxScaleMilli,
            rounding: .toNearestOrAwayFromZero,
            fallback: minScaleMilli
        )
        return try! RectPx(
            displayID: displayID,
            x: clampedX,
            y: clampedY,
            width: clampedW,
            height: clampedH,
            scaleMilli: clampedScale
        )
    }

    public init(cborValue: CBORValue) throws {
        let entries = try screenRequireClosedMap(
            cborValue,
            required: ["display_id", "x", "y", "width", "height", "scale_milli"]
        )
        let displayID = try screenRequireUnsigned(entries, "display_id")
        let x = try screenRequireInt64(entries, "x")
        let y = try screenRequireInt64(entries, "y")
        let width = try screenRequireUnsigned(entries, "width")
        let height = try screenRequireUnsigned(entries, "height")
        let scaleMilli = try screenRequireUnsigned(entries, "scale_milli")
        try self.init(
            displayID: displayID,
            x: x,
            y: y,
            width: width,
            height: height,
            scaleMilli: scaleMilli
        )
    }

    public func cborValue() -> CBORValue {
        .map([
            CBORMapEntry("x", screenInt64CBOR(x)),
            CBORMapEntry("y", screenInt64CBOR(y)),
            CBORMapEntry("width", .unsigned(width)),
            CBORMapEntry("height", .unsigned(height)),
            CBORMapEntry("display_id", .unsigned(displayID)),
            CBORMapEntry("scale_milli", .unsigned(scaleMilli))
        ])
    }

    private static func clampDoubleToInt64(_ value: Double, min low: Int64, max high: Int64) -> Int64 {
        guard value.isFinite else { return 0 }
        let truncated = value.rounded(.towardZero)
        if truncated <= Double(low) { return low }
        if truncated >= Double(high) { return high }
        return Int64(truncated)
    }

    private static func clampDoubleToUInt64(
        _ value: Double,
        min low: UInt64,
        max high: UInt64,
        rounding: FloatingPointRoundingRule,
        fallback: UInt64
    ) -> UInt64 {
        guard value.isFinite, value > 0 else { return fallback }
        let rounded = value.rounded(rounding)
        if !rounded.isFinite || rounded >= Double(high) { return high }
        if rounded <= Double(low) { return low }
        return UInt64(rounded)
    }
}

/// Opaque metadata handle for a privately cached frame.
/// Never carries raw image bytes or base64 payloads.
public struct StoredFrameHandle: Sendable, Equatable {
    public let frameID: String
    public let sha256: String
    public let mime: ScreenImageMime
    public let widthPx: UInt64
    public let heightPx: UInt64
    public let bounds: RectPx
    public let expiresMs: UInt64
    public let ownerID: String
    public let grantEpoch: UInt64

    public init(
        frameID: String,
        sha256: String,
        mime: ScreenImageMime,
        widthPx: UInt64,
        heightPx: UInt64,
        bounds: RectPx,
        expiresMs: UInt64,
        ownerID: String,
        grantEpoch: UInt64
    ) {
        self.frameID = frameID
        self.sha256 = sha256
        self.mime = mime
        self.widthPx = widthPx
        self.heightPx = heightPx
        self.bounds = bounds
        self.expiresMs = expiresMs
        self.ownerID = ownerID
        self.grantEpoch = grantEpoch
    }
}

/// Out-of-band dereferenced frame bytes returned only to the authorized owner/gateway.
public struct DereferencedFrame: Sendable, Equatable {
    public let handle: StoredFrameHandle
    public let data: Data

    public init(handle: StoredFrameHandle, data: Data) {
        self.handle = handle
        self.data = data
    }
}

/// Owner-scoped ephemeral blob cache (memory-first with `0600` spill directory,
/// 300 s TTL, max 16 live frames). Mints opaque 32-hex `frame_id` + 64-hex `sha256`
/// handles for CBOR envelopes and purges immediately on TCC revocation, toggle off, or quit.
public actor PrivateFrameStore {
    public static let defaultTTLMs: UInt64 = 300_000
    public static let maxLiveFramesCap: Int = 16
    public static let defaultMaxMemoryBytes: Int = 16 * 1024 * 1024
    public static let maxEdgePxCap: UInt64 = 2_560

    private enum Backing {
        case memory(Data)
        case spilled(URL, Int)
    }

    private struct Entry {
        let frameID: String
        let sha256: String
        let mime: ScreenImageMime
        let widthPx: UInt64
        let heightPx: UInt64
        let bounds: RectPx
        let ownerID: String
        let grantEpoch: UInt64
        let createdAtMs: UInt64
        let expiresAtMs: UInt64
        var backing: Backing
    }

    private let clock: any ScreenMonotonicClock
    private let ttlMs: UInt64
    private let maxLiveFrames: Int
    private let maxMemoryBytes: Int
    private let spillDirectoryURL: URL

    private var grantEpoch: UInt64 = 1
    private var entries: [String: Entry] = [:]
    private var insertionOrder: [String] = []
    private var inMemoryBytes: Int = 0
    private var spillDirCreated: Bool = false

    public init(
        clock: any ScreenMonotonicClock = SystemScreenMonotonicClock(),
        ttlMs: UInt64 = PrivateFrameStore.defaultTTLMs,
        maxLiveFrames: Int = PrivateFrameStore.maxLiveFramesCap,
        maxMemoryBytes: Int = PrivateFrameStore.defaultMaxMemoryBytes,
        spillDirectory: URL? = nil
    ) {
        self.clock = clock
        self.ttlMs = min(ttlMs, Self.defaultTTLMs)
        self.maxLiveFrames = max(1, min(maxLiveFrames, Self.maxLiveFramesCap))
        self.maxMemoryBytes = max(0, maxMemoryBytes)
        if let spillDirectory {
            self.spillDirectoryURL = spillDirectory.standardizedFileURL
        } else {
            self.spillDirectoryURL = FileManager.default.temporaryDirectory
                .appendingPathComponent("softmax-screen-frames-\(UUID().uuidString)", isDirectory: true)
                .standardizedFileURL
        }
    }

    deinit {
        if spillDirCreated {
            for entry in entries.values {
                if case .spilled(let url, _) = entry.backing {
                    _ = unlink(url.path)
                }
            }
            try? FileManager.default.removeItem(at: spillDirectoryURL)
        }
    }

    /// Stores encoded image bytes privately and returns an opaque handle safe for CBOR envelopes.
    /// When `expectedGrantEpoch` is supplied, atomically fails `permissionDenied` if the store's
    /// grant epoch rotated (e.g. via a concurrent purge/revocation during settle sampling).
    public func store(
        imageData: Data,
        mime: ScreenImageMime,
        widthPx: UInt64,
        heightPx: UInt64,
        bounds: RectPx,
        ownerID: String,
        expectedGrantEpoch: UInt64? = nil
    ) throws -> StoredFrameHandle {
        guard !imageData.isEmpty,
              !ownerID.isEmpty,
              (1...Self.maxEdgePxCap).contains(widthPx),
              (1...Self.maxEdgePxCap).contains(heightPx) else {
            throw ScreenPerceptionError.invalidArguments
        }
        if let expectedGrantEpoch, expectedGrantEpoch != grantEpoch {
            throw ScreenPerceptionError.permissionDenied
        }

        let now = clock.nowMs()
        evictExpired(nowMs: now)

        while insertionOrder.count >= maxLiveFrames {
            let oldestID = insertionOrder.removeFirst()
            removeEntryStorage(frameID: oldestID)
        }

        let frameID = try generateUniqueFrameID()
        let digest = screenSHA256Hex(imageData)
        let expiresAt = now &+ ttlMs

        let backing: Backing
        if inMemoryBytes + imageData.count <= maxMemoryBytes {
            backing = .memory(imageData)
            inMemoryBytes += imageData.count
        } else {
            let fileURL = try writeSpillFile(frameID: frameID, data: imageData)
            backing = .spilled(fileURL, imageData.count)
        }

        let entry = Entry(
            frameID: frameID,
            sha256: digest,
            mime: mime,
            widthPx: widthPx,
            heightPx: heightPx,
            bounds: bounds,
            ownerID: ownerID,
            grantEpoch: grantEpoch,
            createdAtMs: now,
            expiresAtMs: expiresAt,
            backing: backing
        )

        entries[frameID] = entry
        insertionOrder.append(frameID)

        return StoredFrameHandle(
            frameID: frameID,
            sha256: digest,
            mime: mime,
            widthPx: widthPx,
            heightPx: heightPx,
            bounds: bounds,
            expiresMs: ttlMs,
            ownerID: ownerID,
            grantEpoch: grantEpoch
        )
    }

    /// Owner-verified out-of-band handle dereference for vision gateways or realtime media transports.
    public func dereference(
        frameID: String,
        ownerID: String,
        expectedGrantEpoch: UInt64? = nil
    ) throws -> DereferencedFrame {
        guard screenIsLowerHex(frameID, exactLength: 32), !ownerID.isEmpty else {
            throw ScreenPerceptionError.invalidArguments
        }

        let now = clock.nowMs()
        evictExpired(nowMs: now)

        guard let entry = entries[frameID] else {
            throw ScreenPerceptionError.notFound
        }

        guard entry.ownerID == ownerID else {
            throw ScreenPerceptionError.permissionDenied
        }
        if let expectedGrantEpoch, entry.grantEpoch != expectedGrantEpoch {
            throw ScreenPerceptionError.permissionDenied
        }
        guard entry.grantEpoch == grantEpoch else {
            throw ScreenPerceptionError.permissionDenied
        }

        let data: Data
        switch entry.backing {
        case .memory(let memData):
            data = memData
        case .spilled(let url, _):
            data = try readSpillFile(at: url)
        }

        guard screenSHA256Hex(data) == entry.sha256 else {
            removeEntryStorage(frameID: frameID)
            insertionOrder.removeAll { $0 == frameID }
            throw ScreenPerceptionError.internalError
        }

        let remaining = entry.expiresAtMs > now ? min(entry.expiresAtMs - now, Self.defaultTTLMs) : 0
        let handle = StoredFrameHandle(
            frameID: entry.frameID,
            sha256: entry.sha256,
            mime: entry.mime,
            widthPx: entry.widthPx,
            heightPx: entry.heightPx,
            bounds: entry.bounds,
            expiresMs: remaining,
            ownerID: entry.ownerID,
            grantEpoch: entry.grantEpoch
        )
        return DereferencedFrame(handle: handle, data: data)
    }

    /// Immediately purges every cached frame (in RAM and on disk) and rotates the grant epoch.
    @discardableResult
    public func purge(reason: ScreenRevocationReason) -> Int {
        _ = reason
        let count = entries.count
        for id in Array(entries.keys) {
            removeEntryStorage(frameID: id)
        }
        entries.removeAll()
        insertionOrder.removeAll()
        inMemoryBytes = 0
        grantEpoch &+= 1
        if spillDirCreated {
            try? FileManager.default.removeItem(at: spillDirectoryURL)
            spillDirCreated = false
        }
        return count
    }

    /// Purges all frames owned by a specific owner without rotating other owners' epochs.
    @discardableResult
    public func purgeOwner(_ ownerID: String) -> Int {
        let matching = entries.values.filter { $0.ownerID == ownerID }.map(\.frameID)
        for id in matching {
            removeEntryStorage(frameID: id)
        }
        let removedSet = Set(matching)
        insertionOrder.removeAll { removedSet.contains($0) }
        return matching.count
    }

    /// Returns the number of currently live (unexpired) frames.
    public func liveFrameCount() -> Int {
        evictExpired(nowMs: clock.nowMs())
        return entries.count
    }

    /// Current grant epoch; increments on every `purge(reason:)`.
    public func currentGrantEpoch() -> UInt64 {
        grantEpoch
    }

    /// URLs of any currently spilled `0600` backing files.
    public func spilledFileURLs() -> [URL] {
        evictExpired(nowMs: clock.nowMs())
        return entries.values.compactMap { entry in
            if case .spilled(let url, _) = entry.backing { return url }
            return nil
        }
    }

    // MARK: - Private helpers

    private func evictExpired(nowMs: UInt64) {
        var expiredIDs: [String] = []
        for (id, entry) in entries where nowMs >= entry.expiresAtMs {
            expiredIDs.append(id)
        }
        guard !expiredIDs.isEmpty else { return }
        for id in expiredIDs {
            removeEntryStorage(frameID: id)
        }
        let expiredSet = Set(expiredIDs)
        insertionOrder.removeAll { expiredSet.contains($0) }
    }

    private func removeEntryStorage(frameID: String) {
        guard let removed = entries.removeValue(forKey: frameID) else { return }
        switch removed.backing {
        case .memory(let data):
            inMemoryBytes = max(0, inMemoryBytes - data.count)
        case .spilled(let url, _):
            _ = unlink(url.path)
        }
    }

    private func ensureSpillDirectory() throws {
        if spillDirCreated { return }
        try FileManager.default.createDirectory(
            at: spillDirectoryURL,
            withIntermediateDirectories: true,
            attributes: [.posixPermissions: NSNumber(value: 0o700)]
        )
        guard chmod(spillDirectoryURL.path, 0o700) == 0 else {
            throw ScreenPerceptionError.internalError
        }
        spillDirCreated = true
    }

    private func writeSpillFile(frameID: String, data: Data) throws -> URL {
        try ensureSpillDirectory()
        let fileURL = spillDirectoryURL.appendingPathComponent("\(frameID).blob", isDirectory: false)
        let fd = open(fileURL.path, O_WRONLY | O_CREAT | O_TRUNC | O_NOFOLLOW, 0o600)
        guard fd >= 0 else {
            throw ScreenPerceptionError.internalError
        }
        defer { close(fd) }

        guard fchmod(fd, 0o600) == 0 else {
            _ = unlink(fileURL.path)
            throw ScreenPerceptionError.internalError
        }

        let writtenOK: Bool = data.withUnsafeBytes { rawBuffer in
            guard let base = rawBuffer.baseAddress else { return data.isEmpty }
            var totalWritten = 0
            while totalWritten < rawBuffer.count {
                let wrote = Darwin.write(fd, base.advanced(by: totalWritten), rawBuffer.count - totalWritten)
                if wrote < 0 {
                    if errno == EINTR { continue }
                    return false
                }
                totalWritten += wrote
            }
            return true
        }
        guard writtenOK else {
            _ = unlink(fileURL.path)
            throw ScreenPerceptionError.internalError
        }
        return fileURL
    }

    private func readSpillFile(at url: URL) throws -> Data {
        let fd = open(url.path, O_RDONLY | O_NOFOLLOW)
        guard fd >= 0 else {
            throw ScreenPerceptionError.notFound
        }
        defer { close(fd) }
        var statBuf = stat()
        guard fstat(fd, &statBuf) == 0, (statBuf.st_mode & S_IFMT) == S_IFREG else {
            throw ScreenPerceptionError.internalError
        }
        let fileSize = Int(statBuf.st_size)
        guard fileSize > 0 else { return Data() }
        var buffer = Data(count: fileSize)
        let readOK: Bool = buffer.withUnsafeMutableBytes { rawBuffer in
            guard let base = rawBuffer.baseAddress else { return false }
            var totalRead = 0
            while totalRead < fileSize {
                let n = Darwin.read(fd, base.advanced(by: totalRead), fileSize - totalRead)
                if n < 0 {
                    if errno == EINTR { continue }
                    return false
                }
                if n == 0 { break }
                totalRead += n
            }
            return totalRead == fileSize
        }
        guard readOK else {
            throw ScreenPerceptionError.internalError
        }
        return buffer
    }

    private func generateUniqueFrameID() throws -> String {
        for _ in 0..<8 {
            var bytes = [UInt8](repeating: 0, count: 16)
            let status = SecRandomCopyBytes(kSecRandomDefault, bytes.count, &bytes)
            guard status == errSecSuccess else {
                throw ScreenPerceptionError.internalError
            }
            let candidate = bytes.map { String(format: "%02x", $0) }.joined()
            if entries[candidate] == nil {
                return candidate
            }
        }
        throw ScreenPerceptionError.internalError
    }
}

// MARK: - Shared Screen Wire & Digest Helpers

internal func screenSHA256Hex(_ data: Data) -> String {
    SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
}

internal func screenIsLowerHex(_ value: String, exactLength: Int) -> Bool {
    guard value.utf8.count == exactLength else { return false }
    return value.utf8.allSatisfy { byte in
        (48...57).contains(byte) || (97...102).contains(byte)
    }
}

internal func screenTruncateUTF8(_ value: String, maxBytes: Int) -> (text: String, truncated: Bool) {
    guard maxBytes >= 0 else { return ("", !value.isEmpty) }
    if value.utf8.count <= maxBytes {
        return (value, false)
    }
    var result = ""
    result.reserveCapacity(maxBytes)
    var usedBytes = 0
    for scalar in value.unicodeScalars {
        let scalarLen = scalar.utf8.count
        if usedBytes + scalarLen > maxBytes {
            break
        }
        result.unicodeScalars.append(scalar)
        usedBytes += scalarLen
    }
    return (result, true)
}

internal func screenInt64CBOR(_ value: Int64) -> CBORValue {
    value < 0 ? .negative(value) : .unsigned(UInt64(value))
}

internal func screenRequireClosedMap(
    _ value: CBORValue,
    required: Set<String>
) throws -> [CBORMapEntry] {
    guard case .map(let entries) = value else {
        throw ScreenPerceptionError.invalidArguments
    }
    var seen: Set<String> = []
    for entry in entries {
        guard required.contains(entry.key), seen.insert(entry.key).inserted else {
            throw ScreenPerceptionError.invalidArguments
        }
    }
    guard seen == required else {
        throw ScreenPerceptionError.invalidArguments
    }
    return entries
}

internal func screenField(_ entries: [CBORMapEntry], _ key: String) -> CBORValue? {
    entries.first { $0.key.utf8.elementsEqual(key.utf8) }?.value
}

internal func screenRequireText(_ entries: [CBORMapEntry], _ key: String) throws -> String {
    guard case .text(let value)? = screenField(entries, key) else {
        throw ScreenPerceptionError.invalidArguments
    }
    return value
}

internal func screenRequireUnsigned(_ entries: [CBORMapEntry], _ key: String) throws -> UInt64 {
    guard case .unsigned(let value)? = screenField(entries, key) else {
        throw ScreenPerceptionError.invalidArguments
    }
    return value
}

internal func screenRequireInt64(_ entries: [CBORMapEntry], _ key: String) throws -> Int64 {
    switch screenField(entries, key) {
    case .unsigned(let value)? where value <= UInt64(Int64.max):
        return Int64(value)
    case .negative(let value)? where value < 0:
        return value
    default:
        throw ScreenPerceptionError.invalidArguments
    }
}

internal func screenRequireBool(_ entries: [CBORMapEntry], _ key: String) throws -> Bool {
    guard case .boolean(let value)? = screenField(entries, key) else {
        throw ScreenPerceptionError.invalidArguments
    }
    return value
}
