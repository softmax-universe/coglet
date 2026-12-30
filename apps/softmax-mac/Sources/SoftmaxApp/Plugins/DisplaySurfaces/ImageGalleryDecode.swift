import CoreGraphics
import Foundation
import ImageIO

/// Immutable, owned RGBA pixels only: no encoded source or lazy AppKit representation reaches drawing.
struct ImageGalleryRaster: @unchecked Sendable {
    let image: CGImage
    let originalWidth: Int
    let originalHeight: Int

    var dimensions: String { "\(originalWidth) × \(originalHeight) pixels" }
}

enum ImageGalleryDecode {
    // Up to 64 MiB of retained RGBA pixels per pane, useful for zoom on Retina displays.
    static let maxEdge = 4096
    // Refuse extreme source sizes before invoking a codec, even if their compressed body is tiny.
    static let maxSourcePixels = 100_000_000
    typealias Decode = @Sendable (Data) throws -> ImageGalleryRaster

    /// The synchronous seam runs in the very same worker as ImageIO, never in the caller's actor.
    static func decode(_ data: Data, using decode: @escaping Decode = { try raster($0) }) async throws -> ImageGalleryRaster {
        let worker = Task.detached(priority: .userInitiated) {
            try Task.checkCancellation()
            let result = try autoreleasepool { try decode(data) }
            try Task.checkCancellation()
            return result
        }
        return try await withTaskCancellationHandler {
            try await worker.value
        } onCancel: { worker.cancel() }
    }

    static func raster(_ data: Data) throws -> ImageGalleryRaster {
        try Task.checkCancellation()
        guard let source = CGImageSourceCreateWithData(data as CFData,
                [kCGImageSourceShouldCache: false] as CFDictionary),
              let properties = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
              let width = (properties[kCGImagePropertyPixelWidth] as? NSNumber)?.intValue,
              let height = (properties[kCGImagePropertyPixelHeight] as? NSNumber)?.intValue,
              width > 0, height > 0 else { throw URLError(.cannotDecodeContentData) }
        guard width <= maxSourcePixels / height else { throw URLError(.dataLengthExceedsMaximum) }
        let orientation = (properties[kCGImagePropertyOrientation] as? NSNumber)?.intValue ?? 1
        guard (1...8).contains(orientation) else { throw URLError(.cannotDecodeContentData) }
        guard let thumbnail = CGImageSourceCreateThumbnailAtIndex(source, 0, [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceShouldCacheImmediately: true,
            kCGImageSourceThumbnailMaxPixelSize: maxEdge
        ] as CFDictionary), thumbnail.width > 0, thumbnail.height > 0,
            thumbnail.width <= maxEdge, thumbnail.height <= maxEdge else {
            throw URLError(.cannotDecodeContentData)
        }
        try Task.checkCancellation()
        // Force rasterization into a known 8-bit format on this worker. Even codecs with lazy
        // thumbnail providers cannot leave decompression or source/color conversion to UI drawing.
        guard let context = CGContext(data: nil, width: thumbnail.width, height: thumbnail.height,
            bitsPerComponent: 8, bytesPerRow: thumbnail.width * 4,
            space: CGColorSpace(name: CGColorSpace.sRGB)!,
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue),
            let _ = context.data else { throw URLError(.cannotDecodeContentData) }
        context.draw(thumbnail, in: CGRect(x: 0, y: 0, width: thumbnail.width, height: thumbnail.height))
        guard let image = context.makeImage() else { throw URLError(.cannotDecodeContentData) }
        let rotated = (5...8).contains(orientation)
        return ImageGalleryRaster(image: image, originalWidth: rotated ? height : width,
                                  originalHeight: rotated ? width : height)
    }
}
