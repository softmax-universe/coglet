import Foundation
#if canImport(Darwin)
import Darwin
#else
import Glibc
#endif

/// Installer-owned identity/history, not an authorization token. Loading this
/// record MUST NOT enable a runtime publication gate or approve a tool call.
/// Native Settings reviews these exact IDs before granting finite helper access.
public struct MCPInstalledContext: Equatable, Sendable {
    public let surface: String
    public let coglet: String
    public let ledgerDirectory: URL
    public let ledgerIdentity: MCPInstalledLedgerIdentity

    public enum Failure: Error { case invalidInstallation }

    /// No creation, permission repair, symlink following or missing-history reset.
    /// The caller supplies the same private installation root used by RuntimeHost.
    public static func load(runtimeDirectory: URL, expectedCatalogPin: String? = nil) throws -> Self {
        guard runtimeDirectory.isFileURL, runtimeDirectory.path.hasPrefix("/") else {
            throw Failure.invalidInstallation
        }
        let directory = open(runtimeDirectory.path, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)
        guard directory >= 0 else { throw Failure.invalidInstallation }
        defer { close(directory) }
        try requirePrivate(directory, directory: true)
        let binding = try readPrivate(directory, name: "mcp-binding.json")
        let speech = try readPrivate(directory, name: "binding.json")
        let router = try readPrivate(directory, name: "router_binding.json")
        let runtime = try readPrivate(directory, name: "runtime.json")

        let ledger = openat(directory, "mcp-surface", O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)
        guard ledger >= 0 else { throw Failure.invalidInstallation }
        defer { close(ledger) }
        try requirePrivate(ledger, directory: true)
        // The SDK decodes and checks the identity/catalog when opening. Here we
        // only establish that the installer retained a nonempty private ledger.
        let history = openat(ledger, "ledger.cbor", O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC)
        guard history >= 0 else { throw Failure.invalidInstallation }
        defer { close(history) }
        try requirePrivate(history, directory: false, maximum: 268_435_456)
        let identity = try MCPInstalledLedgerIdentity.checked(directory: ledger, history: history)
        return try parse(binding: binding, speech: speech, router: router, runtime: runtime,
                         ledgerDirectory: runtimeDirectory.appendingPathComponent("mcp-surface", isDirectory: true),
                         ledgerIdentity: identity, expectedCatalogPin: expectedCatalogPin)
    }

    private static func parse(binding: Data, speech: Data, router: Data, runtime: Data, ledgerDirectory: URL,
                              ledgerIdentity: MCPInstalledLedgerIdentity, expectedCatalogPin: String?) throws -> Self {
        guard let mcp = try JSONSerialization.jsonObject(with: binding) as? [String: Any],
              Set(mcp.keys) == ["surface", "permitted_coglets"],
              let surface = mcp["surface"] as? String, validID(surface, prefix: "surface:"),
              let owners = mcp["permitted_coglets"] as? [String], owners.count == 1,
              validID(owners[0], prefix: "coglet:"),
              let installed = try JSONSerialization.jsonObject(with: runtime) as? [String: Any],
              let setup = installed["setup"] as? [String: Any],
              setup["contract_profile"] as? String == "surface-0.2",
              let manifest = setup["manifest"] as? [String: Any], manifest["id"] as? String == owners[0],
              let face = try JSONSerialization.jsonObject(with: speech) as? [String: Any],
              let faceSurface = face["surface"] as? String, validID(faceSurface, prefix: "surface:"),
              faceSurface != surface, face["permitted_coglets"] as? [String] == owners,
              let work = try JSONSerialization.jsonObject(with: router) as? [String: Any],
              let workSurface = work["surface"] as? String, validID(workSurface, prefix: "surface:"),
              workSurface != surface, workSurface != faceSurface,
              work["permitted_coglets"] as? [String] == owners else {
            throw Failure.invalidInstallation
        }
        if let pin = expectedCatalogPin {
            // Match RuntimeHost's installer configuration precedence. The
            // running service separately checks its actual WAL-fenced catalog.
            let records: [[String: Any]]
            if let single = installed["trusted_extension_catalog"] as? [String: Any] {
                records = [single]
            } else {
                records = installed["trusted_extension_catalogs"] as? [[String: Any]] ?? []
            }
            let matches = records.filter { $0["sha256"] as? String == pin }
            guard matches.count == 1, let record = matches.first, record.count == 2,
                  let raw = record["json"] as? String,
                  LocalStdioHash.sha256Hex(Data(raw.utf8)) == pin else {
                throw Failure.invalidInstallation
            }
        }
        return Self(surface: surface, coglet: owners[0], ledgerDirectory: ledgerDirectory, ledgerIdentity: ledgerIdentity)
    }

    private static func validID(_ value: String, prefix: String) -> Bool {
        guard value.hasPrefix(prefix) else { return false }
        let suffix = value.utf8.dropFirst(prefix.utf8.count)
        return suffix.count == 64 && suffix.allSatisfy { (48...57).contains($0) || (97...102).contains($0) }
    }
    private static func requirePrivate(_ fd: Int32, directory: Bool, maximum: Int64 = 0) throws {
        var info = stat()
        guard fstat(fd, &info) == 0, info.st_uid == getuid(),
              info.st_mode & mode_t(S_IFMT) == mode_t(directory ? S_IFDIR : S_IFREG),
              info.st_mode & 0o7777 == (directory ? 0o700 : 0o600),
              directory || (info.st_nlink == 1 && info.st_size > 0 && info.st_size <= maximum) else {
            throw Failure.invalidInstallation
        }
    }
    private static func readPrivate(_ directory: Int32, name: String) throws -> Data {
        let fd = openat(directory, name, O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC)
        guard fd >= 0 else { throw Failure.invalidInstallation }
        defer { close(fd) }
        try requirePrivate(fd, directory: false, maximum: 1_048_576)
        var bytes = Data(), buffer = [UInt8](repeating: 0, count: 8192)
        while true {
            let count = read(fd, &buffer, buffer.count)
            if count < 0 && errno == EINTR { continue }
            guard count >= 0 else { throw Failure.invalidInstallation }
            if count == 0 { return bytes }
            guard bytes.count + count <= 1_048_576 else { throw Failure.invalidInstallation }
            bytes.append(contentsOf: buffer.prefix(count))
        }
    }
}

/// The explicit finite operation selection shown by native Settings before
/// device-owner authentication. This value alone is not native proof and cannot
/// open runtime publication custody. Per-call write consent remains mandatory.
public struct MCPAppOperationSelection: Equatable, Sendable {
    public let operations: [String]
    /// Relative to the helper's new monotonic session origin, in microseconds.
    public let expires: UInt64
    /// With no configured backend, review only finite metadata reads.
    public static let unconfigured = Self(operations: ["mcp.accounts", "mcp.catalog"], expires: 300_000_000)

    private init(operations: [String], expires: UInt64) {
        self.operations = operations
        self.expires = expires
    }

    public init(allowWrites: Bool, lifetimeSeconds: UInt64 = 300) throws {
        guard (1...300).contains(lifetimeSeconds) else { throw MCPInstalledContext.Failure.invalidInstallation }
        operations = ["mcp.accounts", "mcp.call", "mcp.catalog", "mcp.catalog_changed"] + (allowWrites ? ["mcp.write_call"] : [])
        expires = lifetimeSeconds * 1_000_000
    }
}
