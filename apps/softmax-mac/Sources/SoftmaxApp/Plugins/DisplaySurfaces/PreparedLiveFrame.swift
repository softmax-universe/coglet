import AppKit
import ImageIO

/// Immutable, owned bitmap pixels only; no AppKit object or lazy compressed representation crosses actors.
/// CGImage is immutable. The context and source never escape the decoder.
struct PreparedLiveFrame: @unchecked Sendable {
    let raster: CGImage
    var size: NSSize { NSSize(width: raster.width, height: raster.height) }

    static func decode(_ data: Data) throws -> PreparedLiveFrame {
        try Task.checkCancellation()
        guard !data.isEmpty, data.count <= LiveFrameLoader.maxBytes,
              let source = CGImageSourceCreateWithData(data as CFData, [kCGImageSourceShouldCache: false] as CFDictionary),
              let type = CGImageSourceGetType(source) as String?,
              ["public.png", "public.jpeg"].contains(type),
              let properties = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
              let width = properties[kCGImagePropertyPixelWidth] as? Int,
              let height = properties[kCGImagePropertyPixelHeight] as? Int,
              (1...4096).contains(width), (1...4096).contains(height) else {
            throw URLError(.cannotDecodeContentData)
        }
        try Task.checkCancellation()
        // Apply orientation as NSImage did, but rasterize now, not in SwiftUI's drawing pass.
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: max(width, height),
            kCGImageSourceShouldCacheImmediately: true
        ]
        guard let decoded = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary),
              let context = CGContext(data: nil, width: decoded.width, height: decoded.height,
                  bitsPerComponent: 8, bytesPerRow: decoded.width * 4,
                  space: CGColorSpaceCreateDeviceRGB(),
                  bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else {
            throw URLError(.cannotDecodeContentData)
        }
        context.draw(decoded, in: CGRect(x: 0, y: 0, width: decoded.width, height: decoded.height))
        try Task.checkCancellation()
        guard let raster = context.makeImage() else { throw URLError(.cannotDecodeContentData) }
        return PreparedLiveFrame(raster: raster)
    }
}
