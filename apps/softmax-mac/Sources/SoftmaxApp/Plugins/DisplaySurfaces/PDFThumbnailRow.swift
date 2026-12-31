import AppKit
import SwiftUI

struct PDFThumbnailRow: View {
    @ObservedObject var thumbnails: PDFThumbnails
    let page: Int
    var body: some View {
        HStack {
            Group {
                if let image = thumbnails.images[page] {
                    Image(nsImage: image).resizable().scaledToFit()
                        .accessibilityIdentifier("pdf-thumbnail-image-\(page)")
                } else {
                    // Same geometry before/after rendering; page navigation never waits.
                    RoundedRectangle(cornerRadius: 3).strokeBorder(.primary, lineWidth: 1)
                        .overlay(Image(systemName: "doc").foregroundStyle(.primary))
                        .accessibilityIdentifier("pdf-thumbnail-placeholder-\(page)")
                }
            }.frame(width: 48, height: 60).accessibilityHidden(true)
            PDFSearchStatusLabel(status: "Page \(page)", identifier: "pdf-thumbnail-label-\(page)")
        }
        .onAppear { thumbnails.show(page) }
        .onDisappear { thumbnails.hide(page) }
    }
}
