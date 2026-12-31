import Foundation
import FaceMac
#if canImport(Darwin)
import Darwin
#else
import Glibc
#endif

/// An explicit local import, not a Cogent storage/sync API. Only app-owned snapshots
/// are persisted. A retired snapshot survives until outstanding readers release it.
public final class LocalAvatarPack: @unchecked Sendable {
    private struct ImportError: Error { let reason: String }
    public struct Selection: Codable, Equatable, Sendable {
        public let id: UUID
        public var choice: AvatarPack.Choice
        public init(id: UUID, choice: AvatarPack.Choice) { self.id = id; self.choice = choice }
    }
    public let selection: Selection
    public let directory: URL
    private let lock = NSLock()
    private var retired = false
    public init(selection: Selection, parent: URL) {
        self.selection = selection
        directory = parent.appendingPathComponent(selection.id.uuidString, isDirectory: true)
    }
    public func retire() { lock.lock(); retired = true; lock.unlock() }
    deinit {
        lock.lock(); let remove = retired; lock.unlock()
        if remove { try? FileManager.default.removeItem(at: directory) }
    }

    /// Caller runs this away from the UI actor while holding the person's file access.
    /// Geometry is always copied from the bundle, never from the selected directory.
    public static func importing(directory: URL, bundled: URL, parent: URL) throws -> LocalAvatarPack {
        let files = FileManager.default
        let admitted = try AvatarPack(directory: directory, bundled: bundled)
        try files.createDirectory(at: parent, withIntermediateDirectories: true,
                                  attributes: [.posixPermissions: 0o700])
        let attrs = try files.attributesOfItem(atPath: parent.path)
        guard attrs[.type] as? FileAttributeType == .typeDirectory,
              (attrs[.posixPermissions] as? NSNumber)?.intValue == 0o700,
              (attrs[.ownerAccountID] as? NSNumber)?.uint32Value == getuid() else {
            throw ImportError(reason: "private local pack storage unavailable")
        }
        let id = UUID(), target = parent.appendingPathComponent(id.uuidString)
        guard target.withUnsafeFileSystemRepresentation({ $0.map { mkdir($0, 0o700) } ?? -1 }) == 0 else {
            throw ImportError(reason: "new private snapshot required")
        }
        do {
            // Bound the second read too: the original folder may have changed since admission.
            let descriptor = directory.appendingPathComponent("pack.json").withUnsafeFileSystemRepresentation {
                $0.map { open($0, O_RDONLY | O_NOFOLLOW | O_NONBLOCK) } ?? -1
            }
            guard descriptor >= 0 else { throw ImportError(reason: "plain manifest required") }
            let handle = FileHandle(fileDescriptor: descriptor, closeOnDealloc: true)
            defer { try? handle.close() }
            var info = stat()
            guard fstat(descriptor, &info) == 0, (info.st_mode & S_IFMT) == S_IFREG,
                  info.st_mode & 0o111 == 0, info.st_size <= 1 << 20 else {
                throw ImportError(reason: "plain bounded manifest required")
            }
            let manifest = try handle.read(upToCount: (1 << 20) + 1) ?? Data()
            guard manifest.count <= 1 << 20 else { throw ImportError(reason: "manifest too large") }
            try manifest.write(to: target.appendingPathComponent("pack.json"))
            let names = try files.contentsOfDirectory(atPath: bundled.path)
            for avatar in admitted.avatarIDs {
                guard let name = names.first(where: { $0.hasSuffix("-\(avatar).bear") }) else {
                    throw ImportError(reason: "bundled avatar unavailable")
                }
                try files.copyItem(at: bundled.appendingPathComponent(name),
                                   to: target.appendingPathComponent(avatar + ".bear"))
            }
            // Revalidate the private snapshot, not the mutable original, before saving it.
            let checked = try AvatarPack(directory: target, bundled: bundled)
            return LocalAvatarPack(selection: Selection(id: id, choice: checked.choice), parent: parent)
        } catch {
            try? files.removeItem(at: target)
            throw error
        }
    }

    /// Lifetime of the private BearKit layout; retain beside its controller/assets.
    public final class Resources: @unchecked Sendable {
        public let binding: AvatarPack.Binding
        fileprivate init(_ binding: AvatarPack.Binding) { self.binding = binding }
        deinit { try? FileManager.default.removeItem(at: binding.folder) }
    }
    public func resources(bundled: URL) throws -> Resources? {
        let pack = try AvatarPack(directory: directory, bundled: bundled)
        let destination = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        return try pack.bind(selection.choice, into: destination).map(Resources.init)
    }
}

public struct LocalAvatarPackPreferences {
    private static let key = "localAvatarPackSelection"
    private let defaults: UserDefaults
    public init(defaults: UserDefaults = .standard) { self.defaults = defaults }
    public var selection: LocalAvatarPack.Selection? {
        get { defaults.data(forKey: Self.key).flatMap { try? JSONDecoder().decode(LocalAvatarPack.Selection.self, from: $0) } }
        nonmutating set {
            if let newValue { defaults.set(try? JSONEncoder().encode(newValue), forKey: Self.key) }
            else { defaults.removeObject(forKey: Self.key) }
        }
    }
    public static var directory: URL {
        FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("Softmax/LocalAvatarPacks", isDirectory: true)
    }
}
