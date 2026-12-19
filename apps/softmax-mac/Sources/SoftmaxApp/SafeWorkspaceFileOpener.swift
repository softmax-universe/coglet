import AppKit
import Darwin
import UniformTypeIdentifiers

/// The descriptor, not an untrusted path, is the authority for image reads.
final class ValidatedWorkspaceFile: @unchecked Sendable {
    let descriptor: Int32
    let url: URL
    let displayPath: String
    let directory: Bool
    init(descriptor: Int32, url: URL, displayPath: String, directory: Bool) {
        self.descriptor = descriptor; self.url = url; self.displayPath = displayPath; self.directory = directory
    }
    deinit { if descriptor >= 0 { close(descriptor) } }
}

enum SafeWorkspaceFileOpener {
    static let maximumImageBytes: Int64 = 32 * 1024 * 1024
    enum Failure: Error { case denied, unavailable }
    private static let scopes = ["Desktop", "Documents", "Downloads", "Pictures"]
    private static let deniedExtensions: Set<String> = [
        "app", "bundle", "framework", "plugin", "terminal", "command", "sh", "bash", "zsh", "fish",
        "py", "pyc", "rb", "pl", "php", "js", "mjs", "cjs", "scpt", "applescript", "workflow", "shortcut",
        "webloc", "inetloc", "fileloc", "url", "html", "htm", "xhtml", "svg", "svgz",
        "zip", "tar", "gz", "bz2", "xz", "7z", "rar", "dmg", "pkg", "iso", "jar"
    ]

    static func validate(path: String, image: Bool = false, home: URL = FileManager.default.homeDirectoryForCurrentUser) throws -> ValidatedWorkspaceFile {
        guard !path.isEmpty, path.utf8.count <= 1024, !path.utf8.contains(0) else { throw Failure.denied }
        let url = URL(fileURLWithPath: (path as NSString).expandingTildeInPath).standardizedFileURL
        guard url.pathComponents.allSatisfy({ !$0.hasPrefix(".") }),
              !deniedExtensions.contains(url.pathExtension.lowercased()) else { throw Failure.denied }
        let values = try url.resourceValues(forKeys: [.isAliasFileKey, .isSymbolicLinkKey, .isPackageKey, .isDirectoryKey, .contentTypeKey])
        guard values.isAliasFile != true, values.isSymbolicLink != true, values.isPackage != true else { throw Failure.denied }
        let flags = O_RDONLY | O_NOFOLLOW | O_CLOEXEC | O_NONBLOCK
        let fd = Darwin.open(url.path, flags)
        guard fd >= 0 else { throw Failure.unavailable }
        var keep = false
        defer { if !keep { close(fd) } }
        var info = stat()
        guard fstat(fd, &info) == 0 else { throw Failure.unavailable }
        let directory = info.st_mode & S_IFMT == S_IFDIR
        guard directory || (info.st_mode & S_IFMT == S_IFREG && info.st_nlink == 1 && info.st_mode & 0o111 == 0) else { throw Failure.denied }
        if image { guard !directory, info.st_size > 0, info.st_size <= maximumImageBytes else { throw Failure.denied } }
        var bytes = [CChar](repeating: 0, count: Int(MAXPATHLEN))
        guard fcntl(fd, F_GETPATH, &bytes) == 0 else { throw Failure.unavailable }
        let canonical = URL(fileURLWithPath: String(cString: bytes)).standardizedFileURL
        guard canonical.pathComponents.allSatisfy({ !$0.hasPrefix(".") }) else { throw Failure.denied }
        let root = home.resolvingSymlinksInPath().standardizedFileURL
        guard let scope = scopes.first(where: { canonical.path == root.appendingPathComponent($0).path || canonical.path.hasPrefix(root.appendingPathComponent($0).path + "/") }) else { throw Failure.denied }
        // Re-check every canonical component: a symlinked parent must not hide a package.
        var component = root
        for segment in canonical.path.dropFirst(root.path.count).split(separator: "/") {
            component.appendPathComponent(String(segment))
            let v = try component.resourceValues(forKeys: [.isPackageKey, .isAliasFileKey])
            guard v.isPackage != true, v.isAliasFile != true, !deniedExtensions.contains(component.pathExtension.lowercased()) else { throw Failure.denied }
        }
        let type = values.contentType
        if directory {
            guard !image, type?.conforms(to: .folder) == true else { throw Failure.denied }
        } else {
            guard let type else { throw Failure.denied }
            // Deny before allow: SVG/HTML and archives can also conform to broad safe types.
            guard !type.conforms(to: .html), !type.conforms(to: .svg), !type.conforms(to: .archive),
                  !type.conforms(to: .executable), !type.conforms(to: .script) else { throw Failure.denied }
            let allowed = image ? (type.conforms(to: .image) || type.conforms(to: .pdf))
                : (type.conforms(to: .plainText) || type.conforms(to: .image) || type.conforms(to: .pdf) || type.conforms(to: .audio) || type.conforms(to: .movie))
            guard allowed else { throw Failure.denied }
        }
        let relative = canonical.path.dropFirst(root.path.count + 1)
        guard relative.hasPrefix(scope), relative.utf8.count <= 512 else { throw Failure.denied }
        keep = true
        return ValidatedWorkspaceFile(descriptor: fd, url: canonical, displayPath: String(relative), directory: directory)
    }

    @MainActor static func open(_ file: ValidatedWorkspaceFile, reveal: Bool) throws {
        // A path replacement between validation and NSWorkspace must fail closed.
        var current = stat(), original = stat()
        guard lstat(file.url.path, &current) == 0, fstat(file.descriptor, &original) == 0,
              current.st_dev == original.st_dev, current.st_ino == original.st_ino else { throw Failure.denied }
        if file.directory || reveal { NSWorkspace.shared.activateFileViewerSelecting([file.url]) }
        else { guard NSWorkspace.shared.open(file.url) else { throw Failure.unavailable } }
    }
}
