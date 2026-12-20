import Foundation
import MCPHostCore
#if canImport(Darwin)
import Darwin
#else
import Glibc
#endif

public enum MCPProvisioningError: Error { case unsafeConfiguration, unsafeFilesystem, unavailable }

/// Only signed product resources populate this inventory. It is deliberately NOT
/// an arbitrary command importer: interpreters/package runners and mutable code
/// dependencies cannot be qualified by hashing argv[0]. No inventory ships yet.
public struct MCPBundledServer: Codable, Equatable, Sendable {
    public let id: String
    public let executableName: String
    public let executableSHA256: String
    public init(id: String, executableName: String, executableSHA256: String) {
        self.id = id; self.executableName = executableName; self.executableSHA256 = executableSHA256
    }
}

public struct MCPReviewedSelection: Codable, Equatable, Sendable {
    public var server: MCPBundledServer
    public var pins: [MCPToolPin]
    public init(server: MCPBundledServer, pins: [MCPToolPin]) { self.server = server; self.pins = pins }
    public func validate(inventory: [MCPBundledServer]) throws {
        guard inventory.contains(server), Self.identifier(server.id),
              Self.identifier(server.executableName), Self.digest(server.executableSHA256),
              !pins.isEmpty, pins.count <= 128 else { throw MCPProvisioningError.unsafeConfiguration }
        var names = Set<String>()
        for pin in pins {
            guard pin.server == server.id, Self.identifier(pin.tool), names.insert(pin.tool).inserted,
                  Self.digest(pin.schemaSHA256), pin.schemaJSON.utf8.count <= 65_536,
                  try MCPPolicy.schemaDigest(pin.schemaJSON) == pin.schemaSHA256 else {
                throw MCPProvisioningError.unsafeConfiguration
            }
        }
        // Reuse the host's closed schema profile and policy validation.
        _ = try MCPPolicy(pins: pins, scrubber: SecretScrubber())
    }
    private static func identifier(_ s: String) -> Bool {
        s.range(of: #"^[A-Za-z0-9_-][A-Za-z0-9._-]{0,63}$"#, options: .regularExpression) != nil && s != "." && s != ".."
    }
    private static func digest(_ s: String) -> Bool {
        s.range(of: #"^[0-9a-f]{64}$"#, options: .regularExpression) != nil
    }
}

/// Wire-compatible with the executable's private HostConfiguration. Provider
/// secrets and leases have no representation; only signed node Keychain selectors.
public struct MCPAppHostConfiguration: Encodable {
    public struct Grant: Encodable { public let operations: [String]; public let expires: UInt64 }
    public let identity: String
    public let owner: String
    public let runtimeUID: UInt32
    public let teamID: String
    public let runtimeSigningIdentifier: String
    public let runDirectory: String
    public let ledgerDirectory: String
    public let installedLedger: MCPInstalledLedgerIdentity
    // History is installed once. Enabling/restarting NEVER creates or resets it.
    public let newIdentity = false
    public let approvalDeadlineNS: UInt64?
    public let grants: Grant
    public let pins: [MCPToolPin]
    public let localServers: [LocalServerConfiguration]
    public let localSecretServers: [String] = []
    public let managedServers: [MCPManagedServerSelection]
    public let leaseEndpoint: URL?
    public let keychainService: String?
    public let keychainAccount: String?
    /// Production Settings can attach the installer-owned identity with no
    /// backend inventory. Its only grants are the explicitly reviewed metadata reads.
    public init(unconfigured installed: MCPInstalledContext, runtimeUID: UInt32,
                teamID: String, runDirectory: URL, approvalDeadlineNS: UInt64) {
        let operations = MCPAppOperationSelection.unconfigured
        self.approvalDeadlineNS = approvalDeadlineNS
        identity = installed.surface; owner = installed.coglet
        installedLedger = installed.ledgerIdentity
        grants = Grant(operations: operations.operations, expires: operations.expires)
        self.runtimeUID = runtimeUID; self.teamID = teamID; runtimeSigningIdentifier = "cogletd"
        self.runDirectory = runDirectory.path; ledgerDirectory = installed.ledgerDirectory.path
        pins = []; localServers = []; managedServers = []
        leaseEndpoint = nil; keychainService = nil; keychainAccount = nil
    }

    public init(managed review: MCPManagedReview, installed: MCPInstalledContext, runtimeUID: UInt32,
                teamID: String, runDirectory: URL, approvalDeadlineNS: UInt64) {
        self.approvalDeadlineNS = approvalDeadlineNS
        identity = installed.surface; owner = installed.coglet
        installedLedger = installed.ledgerIdentity
        grants = Grant(operations: review.operations.operations, expires: review.operations.expires)
        self.runtimeUID = runtimeUID; self.teamID = teamID; runtimeSigningIdentifier = "cogletd"
        self.runDirectory = runDirectory.path; ledgerDirectory = installed.ledgerDirectory.path
        pins = review.authorized.pins; localServers = []
        managedServers = review.authorized.managedServers
        leaseEndpoint = review.authorized.leaseEndpoint
        keychainService = review.authorized.keychainService; keychainAccount = review.authorized.keychainAccount
    }

    public init(selection: MCPReviewedSelection, installed: MCPInstalledContext,
                operations: MCPAppOperationSelection, executable: URL, runtimeUID: UInt32,
                teamID: String, runtimeSigningIdentifier: String, runDirectory: URL, approvalDeadlineNS: UInt64? = nil) {
        self.approvalDeadlineNS = approvalDeadlineNS
        identity = installed.surface; owner = installed.coglet
        installedLedger = installed.ledgerIdentity
        grants = Grant(operations: operations.operations, expires: operations.expires)
        self.runtimeUID = runtimeUID; self.teamID = teamID; self.runtimeSigningIdentifier = runtimeSigningIdentifier
        self.runDirectory = runDirectory.path; self.ledgerDirectory = installed.ledgerDirectory.path
        managedServers = []; leaseEndpoint = nil; keychainService = nil; keychainAccount = nil
        pins = selection.pins
        localServers = [.init(id: selection.server.id, executable: executable.path,
                              arguments: [], executableSHA256: selection.server.executableSHA256, environment: [:], artifacts: [])]
    }
}

/// Open directory descriptors, never follow user-controlled symlinks. The parent
/// Application Support directory is OS-owned; the app-specific directory must be
/// private already, rather than silently chmod'ing an attacker-selected target.
public final class MCPPrivateStore {
    public let directory: URL
    private let descriptor: Int32
    public init(directory: URL, createIfMissing: Bool = true) throws {
        self.directory = directory
        if createIfMissing && mkdir(directory.path, 0o700) != 0 && errno != EEXIST { throw MCPProvisioningError.unsafeFilesystem }
        descriptor = open(directory.path, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)
        var info = stat()
        guard descriptor >= 0 else { throw MCPProvisioningError.unsafeFilesystem }
        guard fstat(descriptor, &info) == 0, info.st_uid == getuid(), info.st_mode & 0o7777 == 0o700 else {
            close(descriptor); throw MCPProvisioningError.unsafeFilesystem
        }
    }
    /// Validate the same parent before review that launch will use. The run
    /// directory may be absent until launch, but an existing unsafe one fails.
    public static func runDirectory(in root: URL, createIfMissing: Bool) throws -> URL {
        _ = try MCPPrivateStore(directory: root, createIfMissing: false)
        let run = root.appendingPathComponent("run")
        if !createIfMissing {
            var info = stat()
            if lstat(run.path, &info) != 0 && errno == ENOENT { return run }
        }
        _ = try MCPPrivateStore(directory: run, createIfMissing: createIfMissing)
        return run
    }

    deinit { close(descriptor) }
    public func write(_ data: Data, name: String = "mcp-pins.json") throws {
        guard !name.isEmpty, !name.contains("/"), name != ".", name != "..", data.count <= 1_048_576 else {
            throw MCPProvisioningError.unsafeConfiguration
        }
        let temporary = ".mcp-" + UUID().uuidString
        let fd = openat(descriptor, temporary, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, 0o600)
        guard fd >= 0 else { throw MCPProvisioningError.unsafeFilesystem }
        defer { close(fd); unlinkat(descriptor, temporary, 0) }
        try data.withUnsafeBytes { bytes in
            var offset = 0
            while offset < bytes.count {
                let n = systemWrite(fd, bytes.baseAddress!.advanced(by: offset), bytes.count - offset)
                if n < 0 && errno == EINTR { continue }
                guard n > 0 else { throw MCPProvisioningError.unsafeFilesystem }
                offset += n
            }
        }
        guard fchmod(fd, 0o600) == 0, fsync(fd) == 0,
              renameat(descriptor, temporary, descriptor, name) == 0, fsync(descriptor) == 0 else {
            throw MCPProvisioningError.unsafeFilesystem
        }
    }
    public func removeConfiguration() { _ = unlinkat(descriptor, "mcp-pins.json", 0); _ = fsync(descriptor) }
}
private func systemWrite(_ fd: Int32, _ bytes: UnsafeRawPointer, _ count: Int) -> Int {
    #if canImport(Darwin)
    return Darwin.write(fd, bytes, count)
    #else
    return Glibc.write(fd, bytes, count)
    #endif
}

/// Lifecycle is owned by the app, not a detached launch agent. Configuration
/// changes stop/reap the old process before publishing any new authority. A
/// failed verification/write/start leaves the feature disabled, without retries.
@MainActor public final class MCPHostLifecycle {
    public enum State: Equatable { case off, running, failed }
    public private(set) var state: State = .off
    private let verify: () throws -> Void
    private let launch: (URL) throws -> Void
    private let stop: () -> Void
    private let store: MCPPrivateStore
    public init(store: MCPPrivateStore, verify: @escaping () throws -> Void,
                launch: @escaping (URL) throws -> Void, stop: @escaping () -> Void) {
        self.store = store; self.verify = verify; self.launch = launch; self.stop = stop
    }
    public func enable(configuration: Data) throws {
        disable()
        do {
            try verify()
            try store.write(configuration)
            try launch(store.directory.appendingPathComponent("mcp-pins.json"))
            state = .running
        } catch { stop(); store.removeConfiguration(); state = .failed; throw error }
    }
    public func disable() { stop(); store.removeConfiguration(); state = .off }
    public func processExited() { stop(); store.removeConfiguration(); state = .failed }
}
