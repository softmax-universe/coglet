import SwiftUI
import ImageIO
import PDFKit
import Darwin

/// Only pixels decoded from the already validated descriptor enter the overlay.
struct OverlayImageCardView: View {
    let image: CGImage
    let caption: String
    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Image(decorative: image, scale: 1).resizable().scaledToFit()
            if !caption.isEmpty { Text(caption).font(.caption).textSelection(.enabled) }
        }
    }
}

struct DecodedOverlayImage: @unchecked Sendable { let image: CGImage }

enum OverlayImageDecoder {
    static func decode(_ file: ValidatedWorkspaceFile) throws -> DecodedOverlayImage {
        var info = stat()
        guard fstat(file.descriptor, &info) == 0, info.st_size > 0,
              info.st_size <= SafeWorkspaceFileOpener.maximumImageBytes else { throw SafeWorkspaceFileOpener.Failure.denied }
        var data = Data(count: Int(info.st_size))
        let readOK = data.withUnsafeMutableBytes { buffer -> Bool in
            var offset = 0
            while offset < buffer.count {
                let n = pread(file.descriptor, buffer.baseAddress!.advanced(by: offset), buffer.count - offset, off_t(offset))
                guard n > 0 else { return false }
                offset += n
            }
            return true
        }
        guard readOK else { throw SafeWorkspaceFileOpener.Failure.unavailable }
        if file.url.pathExtension.lowercased() == "pdf" {
            guard let document = PDFDocument(data: data), let page = document.page(at: 0) else { throw SafeWorkspaceFileOpener.Failure.denied }
            let bounds = page.bounds(for: .mediaBox)
            guard bounds.width.isFinite, bounds.height.isFinite, bounds.width > 0, bounds.height > 0 else { throw SafeWorkspaceFileOpener.Failure.denied }
            let scale = min(1, 1600 / max(bounds.width, bounds.height))
            let size = NSSize(width: max(1, bounds.width * scale), height: max(1, bounds.height * scale))
            let thumbnail = page.thumbnail(of: size, for: .mediaBox)
            guard let image = thumbnail.cgImage(forProposedRect: nil, context: nil, hints: nil) else { throw SafeWorkspaceFileOpener.Failure.denied }
            return DecodedOverlayImage(image: image)
        }
        guard let source = CGImageSourceCreateWithData(data as CFData, [kCGImageSourceShouldCache: false] as CFDictionary),
              let image = CGImageSourceCreateThumbnailAtIndex(source, 0, [
                kCGImageSourceCreateThumbnailFromImageAlways: true,
                kCGImageSourceThumbnailMaxPixelSize: 1600,
                kCGImageSourceCreateThumbnailWithTransform: true,
                kCGImageSourceShouldCacheImmediately: true
              ] as CFDictionary) else { throw SafeWorkspaceFileOpener.Failure.denied }
        return DecodedOverlayImage(image: image)
    }
}
