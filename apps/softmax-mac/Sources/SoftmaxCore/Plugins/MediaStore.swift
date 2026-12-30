import Foundation
#if canImport(Darwin)
import Darwin
#else
import Glibc
#endif

/// Where generated clips are kept: a private folder inside the display surfaces' admitted folder,
/// so that `display.show` can play them. Old clips are removed when a new one is saved.
public struct MediaStore: Sendable {
    public enum Failure: Error { case folder, reference }

    static let prefix = "media-"
    let surfaces: URL
    let maxFiles: Int
    let maxTotalBytes: Int
    let maxAge: TimeInterval
    let now: @Sendable () -> Date
    var folder: URL { surfaces.appendingPathComponent("media", isDirectory: true) }

    public init(surfaces: URL = DisplayURLPolicy.defaultSurfacesFolder(), maxFiles: Int = 20,
                maxTotalBytes: Int = 300 * 1024 * 1024, maxAge: TimeInterval = 7 * 24 * 3600,
                now: @escaping @Sendable () -> Date = { Date() }) {
        self.surfaces = DisplayURLPolicy.canonical(surfaces); self.maxFiles = maxFiles; self.maxTotalBytes = maxTotalBytes
        self.maxAge = maxAge; self.now = now
    }

    /// Write a candidate without evicting any existing clip. The caller must validate it, then
    /// commit it or discard it; a failed generation must not consume the retention budget.
    func stage(_ data: Data, suffix: String) throws -> URL {
        let files = FileManager.default
        try files.createDirectory(at: folder, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        // Neither a link nor another user's writable folder may redirect clips or cleanup.
        var directory = folder
        while directory.path != "/" {
            var info = stat()
            guard lstat(directory.path, &info) == 0, info.st_mode & S_IFMT == S_IFDIR,
                  info.st_uid == geteuid() || info.st_uid == 0,
                  info.st_mode & 0o022 == 0 || info.st_mode & S_ISVTX != 0 else { throw Failure.folder }
            directory.deleteLastPathComponent()
        }
        var info = stat()
        guard lstat(folder.path, &info) == 0, info.st_uid == geteuid(), info.st_mode & 0o777 == 0o700 else {
            throw Failure.folder
        }
        let url = folder.appendingPathComponent("\(Self.prefix)\(UUID().uuidString.lowercased()).\(suffix)")
        try data.write(to: url, options: [.atomic])
        do {
            try files.setAttributes([.posixPermissions: 0o600, .modificationDate: now()], ofItemAtPath: url.path)
        } catch {
            try? files.removeItem(at: url)
            throw error
        }
        return url
    }

    /// No suspension between the caller's final cancellation check and retention cleanup.
    func commit(_ url: URL) {
        precondition(url.deletingLastPathComponent() == folder)
        prune(keeping: url.lastPathComponent)
    }

    func discard(_ url: URL) throws {
        guard url.deletingLastPathComponent() == folder else { throw Failure.folder }
        try FileManager.default.removeItem(at: url)
    }

    /// Only this store's own files; anything the person put there stays.
    private func prune(keeping newest: String) {
        let files = FileManager.default
        let clips = ((try? files.contentsOfDirectory(atPath: folder.path)) ?? [])
            .filter { name in
                let file = URL(fileURLWithPath: name)
                return ["mp4", "mp3", "wav"].contains(file.pathExtension)
                    && name.hasPrefix(Self.prefix)
                    && UUID(uuidString: String(file.deletingPathExtension().lastPathComponent.dropFirst(Self.prefix.count))) != nil
            }
            .compactMap { name -> (name: String, date: Date, bytes: Int)? in
                let path = folder.appendingPathComponent(name).path
                guard let facts = try? files.attributesOfItem(atPath: path),
                      facts[.type] as? FileAttributeType == .typeRegular,
                      let date = facts[.modificationDate] as? Date, let bytes = facts[.size] as? Int else { return nil }
                return (name, date, bytes)
            }
            // The one just saved counts first and always stays.
            .sorted { ($0.name == newest ? Date.distantFuture : $0.date) > ($1.name == newest ? Date.distantFuture : $1.date) }
        var kept = 0, total = 0
        for clip in clips {
            let fits = kept < maxFiles && total + clip.bytes <= maxTotalBytes && now().timeIntervalSince(clip.date) <= maxAge
            if clip.name == newest || fits {
                kept += 1; total += clip.bytes
            } else {
                try? files.removeItem(at: folder.appendingPathComponent(clip.name))
            }
        }
    }

    /// A picture to start a video from. It leaves this Mac, so only one already inside the surfaces folder.
    func referenceImage(_ raw: String, limit: Int) throws -> (data: Data, mimeType: String) {
        let policy = DisplayURLPolicy(allowedFolders: [surfaces])
        guard case .success(let url) = policy.validate(raw), url.isFileURL else { throw Failure.reference }
        let file = DisplayURLPolicy.canonical(url)
        let facts = try FileManager.default.attributesOfItem(atPath: file.path)
        guard facts[.type] as? FileAttributeType == .typeRegular, let size = facts[.size] as? Int, size <= limit else {
            throw Failure.reference
        }
        let handle = try FileHandle(forReadingFrom: file)
        defer { try? handle.close() }
        let data = try handle.read(upToCount: limit + 1) ?? Data()
        guard data.count <= limit else { throw Failure.reference }
        if data.starts(with: [0x89, 0x50, 0x4E, 0x47]) { return (data, "image/png") }
        if data.starts(with: [0xFF, 0xD8, 0xFF]) { return (data, "image/jpeg") }
        throw Failure.reference
    }
}
