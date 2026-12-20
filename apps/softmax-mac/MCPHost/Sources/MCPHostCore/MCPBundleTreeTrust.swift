import Foundation
#if canImport(Darwin)
import Darwin
#else
import Glibc
#endif

/// Filesystem trust for the entire signed app, independently of code-signature
/// validation. Prevents the app's helper/runtime/resources from being replaced
/// by the current UID between verification and launch. Administrator updates
/// remain a trusted boundary. This does NOT approve any local MCP server.
public enum MCPBundleTreeTrust {
    @discardableResult
    public static func validate(_ root: URL) throws -> URL {
        // Reject a mutable alias even if it currently points to a sealed tree.
        // LocalInventoryTrust walks every ancestor, checks ACL authority and
        // constrains every descriptor to the actual System/Data boot volumes.
        try LocalInventoryTrust.validateDirectory(atPath: root.path)
        guard root.path != "/" else { throw failure() }
        let prefix = Array((root.path + "/").utf8)
        var enumerationFailed = false
        guard let enumerator = FileManager.default.enumerator(at: root,
            includingPropertiesForKeys: nil, options: [], errorHandler: { _, _ in
                enumerationFailed = true
                return false
            }) else { throw failure() }
        var count = 0
        for case let url as URL in enumerator {
            count += 1
            guard count <= 100_000 else { throw failure() }
            // Framework version symlinks are sealed content, but their resolved
            // destination must stay byte-for-byte inside the validated bundle.
            // Swift String prefix/equality permits canonical Unicode equivalence;
            // filesystem namespace boundaries must use actual UTF-8 bytes.
            guard let physical = realpath(url.path, nil) else { throw failure() }
            let path = String(cString: physical)
            free(physical)
            guard Array(path.utf8).starts(with: prefix) else { throw failure() }
            var info = stat()
            guard lstat(path, &info) == 0 else { throw failure() }
            switch info.st_mode & S_IFMT {
            case S_IFDIR: try LocalInventoryTrust.validateDirectory(atPath: path)
            case S_IFREG: try LocalInventoryTrust.validateFile(atPath: path)
            default: throw failure()
            }
        }
        guard !enumerationFailed else { throw failure() }
        return root
    }

    private static func failure() -> LocalStdioError {
        .executableUntrusted("signed MCP bundle is not an immutable boot-volume tree")
    }
}
