import AppKit
import Darwin
import ImageIO
import SoftmaxCore
import UniformTypeIdentifiers

/// The clipboard is consulted only by an explicit Paste, never polled.
struct ConversationImagePaste {
    let id = UUID()
    let image: ConversationImage
    let thumbnail: NSImage
    static let maximumInputBytes = 20 * 1024 * 1024

    enum Failure: LocalizedError {
        case unsupported, tooLarge, unreadable
        var errorDescription: String? {
            switch self {
            case .unsupported: "Image not attached. Paste a PNG, JPEG, WebP or GIF, or a screenshot."
            case .tooLarge: "Image is too large to attach. Copy a smaller image and try again."
            case .unreadable: "Image could not be read. Try copying it again."
            }
        }
    }

    /// nil is ordinary text: the editor keeps its existing plain-text paste.
    static func read(_ pasteboard: NSPasteboard) throws -> Self? {
        if let urls = pasteboard.readObjects(forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true]) as? [URL],
           let url = urls.first {
            guard urls.count == 1 else { throw Failure.unsupported }
            let type = UTType(filenameExtension: url.pathExtension)
            guard let type, type.conforms(to: .image) else { throw Failure.unsupported }
            guard [UTType.png, .jpeg, .webP, .gif].contains(type) else { throw Failure.unsupported }
            // Open the user-selected file, not an arbitrary URL, bounded before allocating.
            let access = url.startAccessingSecurityScopedResource()
            defer { if access { url.stopAccessingSecurityScopedResource() } }
            let fd = url.withUnsafeFileSystemRepresentation { path in
                path.map { Darwin.open($0, O_RDONLY | O_CLOEXEC | O_NONBLOCK | O_NOFOLLOW) } ?? -1
            }
            guard fd >= 0 else { throw Failure.unreadable }
            let handle = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
            defer { try? handle.close() }
            var info = stat()
            guard fstat(fd, &info) == 0, info.st_mode & S_IFMT == S_IFREG else { throw Failure.unsupported }
            guard info.st_size > 0, info.st_size <= maximumInputBytes else { throw Failure.tooLarge }
            let bytes = try handle.read(upToCount: maximumInputBytes + 1) ?? Data()
            return try decode(bytes)
        }
        for type in [NSPasteboard.PasteboardType.png, .init("public.jpeg"), .init("org.webmproject.webp"), .init("com.compuserve.gif"), .tiff] {
            if let bytes = pasteboard.data(forType: type) { return try decode(bytes) }
        }
        if pasteboard.types?.contains(where: { UTType($0.rawValue)?.conforms(to: .image) == true }) == true {
            throw Failure.unsupported
        }
        return nil
    }

    static func decode(_ bytes: Data) throws -> Self {
        guard bytes.count <= maximumInputBytes else { throw Failure.tooLarge }
        guard let source = CGImageSourceCreateWithData(bytes as CFData, nil),
              let sourceType = CGImageSourceGetType(source) as String?,
              [UTType.png.identifier, UTType.jpeg.identifier, UTType.webP.identifier,
               UTType.gif.identifier, UTType.tiff.identifier].contains(sourceType),
              let properties = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
              let width = properties[kCGImagePropertyPixelWidth] as? Int,
              let height = properties[kCGImagePropertyPixelHeight] as? Int else { throw Failure.unsupported }
        guard width > 0, height > 0, width <= 32_768, height <= 32_768,
              Int64(width) * Int64(height) <= 80_000_000 else { throw Failure.tooLarge }
        // Redraw first frame only, stripping metadata and bounding decompression.
        for side in [1600, 1200, 900, 640] {
            guard let cg = CGImageSourceCreateThumbnailAtIndex(source, 0, [
                kCGImageSourceCreateThumbnailFromImageAlways: true,
                kCGImageSourceThumbnailMaxPixelSize: side,
                kCGImageSourceCreateThumbnailWithTransform: true,
                kCGImageSourceShouldCacheImmediately: true
            ] as CFDictionary) else { throw Failure.unreadable }
            let bitmap = NSBitmapImageRep(cgImage: cg)
            guard let jpeg = bitmap.representation(using: .jpeg, properties: [.compressionFactor: 0.8]) else {
                throw Failure.unreadable
            }
            if let image = try? ConversationImage(type: "image/jpeg", bytes: jpeg) {
                return Self(image: image, thumbnail: NSImage(cgImage: cg, size: .zero))
            }
        }
        throw Failure.tooLarge
    }
}
