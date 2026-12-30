import AppKit
import ImageIO
import SoftmaxCore
import SwiftUI

/// Thumbnails use the same admission, redirect and byte guards, and retain only a small decode.
struct ImageGalleryThumbnail: View {
    let item: DisplayImageItem
    let policy: DisplayURLPolicy
    @State private var thumbnail: NSImage?

    var body: some View {
        ZStack {
            Color(nsColor: .controlBackgroundColor)
            if let thumbnail { Image(nsImage: thumbnail).resizable().scaledToFit() }
            else { Image(systemName: "photo").accessibilityHidden(true) }
        }
        .task(id: item.url) {
            guard policy.allowsNavigation(to: item.url) else { return }
            do {
                let data = try await ImageSurfaceLoader.load(item.url, policy: policy)
                let decoded = await Task.detached(priority: .utility) {
                    guard let source = CGImageSourceCreateWithData(data as CFData, nil),
                          let image = CGImageSourceCreateThumbnailAtIndex(source, 0, [
                            kCGImageSourceCreateThumbnailFromImageAlways: true,
                            kCGImageSourceCreateThumbnailWithTransform: true,
                            kCGImageSourceThumbnailMaxPixelSize: 144
                          ] as CFDictionary) else { return nil as NSImage? }
                    return NSImage(cgImage: image, size: .zero)
                }.value
                try Task.checkCancellation()
                thumbnail = decoded
            } catch { thumbnail = nil }
        }
        .onDisappear { thumbnail = nil }
    }
}

/// Plain text only, never Markdown or a navigable metadata URL. Opaque semantic colors preserve
/// contrast regardless of the image underneath; scroll rather than truncate long metadata.
struct ImageInfoOverlay: View {
    let item: DisplayImageItem
    let dimensions: String

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 6) {
                Text(item.title ?? item.url.lastPathComponent).bold()
                if let caption = item.caption { Text(caption) }
                Text(dimensions)
                Text(item.source ?? item.url.absoluteString)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(10)
        }
        .foregroundStyle(Color(nsColor: .labelColor))
        .background(Color(nsColor: .windowBackgroundColor), in: RoundedRectangle(cornerRadius: 8))
        .accessibilityIdentifier("image.info")
    }
}
