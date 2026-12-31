import Darwin
import Foundation
import SoftmaxCore

/// Reads only the opened regular file, never a second lookup of an inspected pathname.
enum Scene3DModelReader {
    /// Mutation seam for native tests; called after descriptor inspection and before any read.
    /// `didRead` observes cumulative bytes, including the single over-limit sentinel.
    static func read(_ url: URL, didInspect: () throws -> Void = {},
                     didRead: (Int) -> Void = { _ in }) throws -> Data {
        let limit = DisplayScene3D.maxModelBytes
        // A substituted FIFO must not block the main actor waiting for a writer.
        let descriptor = url.withUnsafeFileSystemRepresentation { path in
            path.map { Darwin.open($0, O_RDONLY | O_NONBLOCK | O_CLOEXEC | O_NOCTTY) } ?? -1
        }
        guard descriptor >= 0 else { throw URLError(.cannotOpenFile) }
        defer { Darwin.close(descriptor) }
        var info = stat()
        guard fstat(descriptor, &info) == 0, info.st_mode & S_IFMT == S_IFREG,
              info.st_size >= 0 else { throw URLError(.cannotOpenFile) }
        guard info.st_size <= off_t(limit) else { throw URLError(.dataLengthExceedsMaximum) }
        try didInspect()
        var data = Data()
        var chunk = [UInt8](repeating: 0, count: 64 * 1024)
        while true {
            // Bound every read even if the opened inode grows after fstat.
            let wanted = min(chunk.count, limit + 1 - data.count)
            let count = chunk.withUnsafeMutableBytes { Darwin.read(descriptor, $0.baseAddress, wanted) }
            if count == 0 { return data }
            if count < 0 {
                if errno == EINTR { continue }
                throw URLError(.cannotOpenFile)
            }
            data.append(contentsOf: chunk[..<count])
            didRead(data.count)
            guard data.count <= limit else { throw URLError(.dataLengthExceedsMaximum) }
        }
    }
}
