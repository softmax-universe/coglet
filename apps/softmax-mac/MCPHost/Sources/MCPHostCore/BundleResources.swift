import Foundation
#if canImport(Darwin)
import Darwin
#endif

public enum MCPBundleResources {
    /// Use the OS image path, never argv[0] (which a launcher can replace).
    public static func current() throws -> URL {
        #if canImport(Darwin)
        var size: UInt32 = 0
        _ = _NSGetExecutablePath(nil, &size)
        guard size > 0, size <= 1_048_576 else { throw MCPFailure("unavailable") }
        var buffer = [CChar](repeating: 0, count: Int(size))
        guard _NSGetExecutablePath(&buffer, &size) == 0 else { throw MCPFailure("unavailable") }
        return try directory(executable: URL(fileURLWithPath: String(cString: buffer)))
        #else
        throw MCPFailure("unavailable", "MCPHost requires a macOS app bundle")
        #endif
    }

    static func directory(executable: URL) throws -> URL {
        let image = executable.resolvingSymlinksInPath()
        let helpers = image.deletingLastPathComponent()
        let contents = helpers.deletingLastPathComponent()
        guard image.lastPathComponent == "SoftmaxMCPHost", helpers.lastPathComponent == "Helpers",
              contents.lastPathComponent == "Contents", contents.deletingLastPathComponent().pathExtension == "app" else {
            throw MCPFailure("permission_denied", "MCPHost must run from Contents/Helpers")
        }
        return contents.appendingPathComponent("Resources", isDirectory: true)
    }
}
