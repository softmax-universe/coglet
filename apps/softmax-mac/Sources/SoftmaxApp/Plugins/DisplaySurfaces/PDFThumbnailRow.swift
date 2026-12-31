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

private struct PDFThumbnailImage: NSViewRepresentable {
    let image: NSImage?
    let page: Int
    @Environment(\.colorScheme) private var scheme
    func makeNSView(context: Context) -> PDFThumbnailImageView {
        let view = PDFThumbnailImageView()
        view.imageScaling = .scaleProportionallyUpOrDown
        return view
    }
    // NSImageView's intrinsic height follows the current image (including the
    // SF Symbol placeholder). Do not let that native minimum enlarge the fixed
    // SwiftUI slot or change sidebar geometry when the raster arrives.
    func sizeThatFits(_ proposal: ProposedViewSize, nsView: NSImageView, context: Context) -> CGSize? {
        CGSize(width: 48, height: 60)
    }
    func updateNSView(_ view: NSImageView, context: Context) {
        view.appearance = NSAppearance(named: scheme == .dark ? .darkAqua : .aqua)
        view.contentTintColor = surfaceColor(light: SoftmaxDesignTokens.Light.ink, dark: SoftmaxDesignTokens.Dark.ink)
        view.image = image ?? NSImage(systemSymbolName: "doc", accessibilityDescription: nil)
        view.setAccessibilityIdentifier("pdf-thumbnail-\(image == nil ? "placeholder" : "image")-\(page)")
    }
}
