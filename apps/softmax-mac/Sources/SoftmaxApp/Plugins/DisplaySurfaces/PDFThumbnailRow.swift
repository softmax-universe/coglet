import AppKit
import SwiftUI

struct PDFThumbnailRow: View {
    @ObservedObject var thumbnails: PDFThumbnails
    let page: Int
    var body: some View {
        HStack {
            PDFThumbnailImage(image: thumbnails.images[page], page: page)
                .frame(width: 48, height: 60).accessibilityHidden(true)
            PDFSearchStatusLabel(status: "Page \(page)", identifier: "pdf-thumbnail-label-\(page)")
        }
        .onAppear { thumbnails.show(page) }
        .onDisappear { thumbnails.hide(page) }
    }
}

// SwiftUI's proposed size alone does not override NSImageView's AppKit
// intrinsic-size constraints. A tall PDF raster otherwise expands the native
// view beyond its 48 x 60 SwiftUI slot (67 pt in the native layout regression).
// Keep the native minimum fixed too; imageScaling fits the pixels inside it.
private final class PDFThumbnailImageView: NSImageView {
    override var intrinsicContentSize: NSSize { NSSize(width: 48, height: 60) }
}

private struct PDFThumbnailImage: NSViewRepresentable {
    let image: NSImage?
    let page: Int
    @Environment(\.colorScheme) private var scheme
    func makeNSView(context: Context) -> PDFThumbnailImageView {
        let view = PDFThumbnailImageView()
        view.imageScaling = .scaleProportionallyUpOrDown
        return view
    }
    func sizeThatFits(_ proposal: ProposedViewSize, nsView: PDFThumbnailImageView, context: Context) -> CGSize? {
        CGSize(width: 48, height: 60)
    }
    func updateNSView(_ view: PDFThumbnailImageView, context: Context) {
        view.appearance = NSAppearance(named: scheme == .dark ? .darkAqua : .aqua)
        view.contentTintColor = surfaceColor(light: SoftmaxDesignTokens.Light.ink, dark: SoftmaxDesignTokens.Dark.ink)
        view.image = image ?? NSImage(systemSymbolName: "doc", accessibilityDescription: nil)
        view.setAccessibilityIdentifier("pdf-thumbnail-\(image == nil ? "placeholder" : "image")-\(page)")
    }
}
