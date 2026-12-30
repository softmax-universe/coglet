import SwiftUI

/// Keep one set of export controls alive when wrapping. ViewThatFits creates two
/// copies whose geometry preferences can overwrite the visible copy after edits.
struct ImageEditorExportLayout: Layout {
    private let spacing: CGFloat = 8

    private func metrics(_ subviews: Subviews, width: CGFloat?) -> (sizes: [CGSize], vertical: Bool) {
        let sizes = subviews.map { $0.sizeThatFits(.unspecified) }
        let horizontalWidth = sizes.reduce(CGFloat.zero) { $0 + $1.width }
            + spacing * CGFloat(max(0, sizes.count - 1))
        return (sizes, horizontalWidth > (width ?? .infinity))
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let (sizes, vertical) = metrics(subviews, width: proposal.width)
        let gaps = spacing * CGFloat(max(0, sizes.count - 1))
        return vertical
            ? CGSize(width: sizes.map(\.width).max() ?? 0, height: sizes.reduce(0) { $0 + $1.height } + gaps)
            : CGSize(width: sizes.reduce(0) { $0 + $1.width } + gaps, height: sizes.map(\.height).max() ?? 0)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let (sizes, vertical) = metrics(subviews, width: proposal.width)
        var origin = bounds.origin
        for (index, subview) in subviews.enumerated() {
            subview.place(at: origin, anchor: .topLeading, proposal: ProposedViewSize(sizes[index]))
            if vertical { origin.y += sizes[index].height + spacing }
            else { origin.x += sizes[index].width + spacing }
        }
    }
}
