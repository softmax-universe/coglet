import SwiftUI

/// Only pixels decoded from the already validated descriptor enter the overlay.
struct OverlayImageCardView: View {
    let image: CGImage
    let caption: String
    let captionSize: CGFloat
    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Image(decorative: image, scale: 1).resizable().scaledToFit()
            if !caption.isEmpty { Text(caption).font(.system(size: captionSize)).textSelection(.enabled) }
        }
    }
}
