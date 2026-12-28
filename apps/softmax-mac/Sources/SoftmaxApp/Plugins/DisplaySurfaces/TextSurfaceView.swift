import AppKit
import SoftmaxCore
import SwiftUI

/// Literal content only: no Markdown, HTML, data detectors or navigation callbacks.
/// Host inside `SoftmaxWindowRoot`, which supplies the theme, Text size and Appearance.
struct TextSurfaceView: View {
    let text: String
    let isTable: Bool
    /// Reports rendered table cell frames in the table viewport, for native layout tests.
    let onCellFrame: ((TableCellPosition, CGRect) -> Void)?
    @Environment(\.softmaxTextScale) private var textScale

    init(text: String, isTable: Bool, onCellFrame: ((TableCellPosition, CGRect) -> Void)? = nil) {
        self.text = text
        self.isTable = isTable
        self.onCellFrame = onCellFrame
    }

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Text(isTable ? "Table" : "Text").softmaxFont(SoftmaxDesignTokens.fontBody, weight: .semibold)
                Spacer()
                Button("Copy") {
                    NSPasteboard.general.clearContents()
                    NSPasteboard.general.setString(text, forType: .string)
                }
                .accessibilityLabel(isTable ? "Copy table as tab-separated text" : "Copy text")
            }
            .padding(12)
            Divider()
            if isTable {
                table((try? DisplayTextPolicy.tableRows(text)) ?? [])
            } else {
                LiteralSurfaceText(text: text)
            }
        }
    }

    private func table(_ rows: [[String]]) -> some View {
        let widths = TableColumnLayout.widths(rows, textScale: textScale)
        let total = widths.reduce(0) { $0 + $1 + 2 * TableColumnLayout.cellPadding }
        // A two-axis ScrollView centres content smaller than itself. Fill at least
        // the viewport so a small table stays at the top leading corner.
        return GeometryReader { viewport in
            ScrollView([.horizontal, .vertical]) {
                LazyVStack(alignment: .leading, spacing: 0) {
                    ForEach(rows.indices, id: \.self) { row in
                        HStack(alignment: .top, spacing: 0) {
                            ForEach(rows[row].indices, id: \.self) { column in
                                Text(verbatim: rows[row][column])
                                    .softmaxFont(SoftmaxDesignTokens.fontBody, weight: row == 0 ? .semibold : .regular)
                                    .textSelection(.enabled)
                                    .fixedSize(horizontal: false, vertical: true)
                                    .frame(width: widths[column], alignment: .leading)
                                    .padding(TableColumnLayout.cellPadding)
                                    .background { frameReporter(TableCellPosition(row: row, column: column)) }
                            }
                        }
                        .frame(width: total, alignment: .leading)
                        .background(row == 0 ? Color.primary.opacity(0.08) : Color.clear)
                        Divider().frame(width: total)
                    }
                }
                .frame(width: total, alignment: .leading)
                .frame(minWidth: viewport.size.width, minHeight: viewport.size.height, alignment: .topLeading)
            }
            .coordinateSpace(.named(Self.tableSpace))
        }
    }

    private static let tableSpace = "softmax-table"

    @ViewBuilder private func frameReporter(_ position: TableCellPosition) -> some View {
        if let onCellFrame {
            GeometryReader { cell in
                let frame = cell.frame(in: .named(Self.tableSpace))
                Color.clear
                    .onAppear { onCellFrame(position, frame) }
                    .onChange(of: frame) { _, changed in onCellFrame(position, changed) }
            }
        }
    }
}

struct TableCellPosition: Hashable {
    let row: Int
    let column: Int
}

/// One width per column, from its widest cell, so every row lines up.
enum TableColumnLayout {
    /// Bounds of the text area at standard Text size; both grow with the text.
    static let minimumWidth: CGFloat = 40
    static let maximumWidth: CGFloat = 320
    static let cellPadding: CGFloat = 8

    static func font(header: Bool, textScale: Double) -> NSFont {
        .systemFont(ofSize: SoftmaxDesignTokens.fontBody * textScale, weight: header ? .semibold : .regular)
    }

    static func widths(_ rows: [[String]], textScale: Double) -> [CGFloat] {
        guard let first = rows.first else { return [] }
        var widest = [CGFloat](repeating: 0, count: first.count)
        for (row, cells) in rows.enumerated() {
            let attributes: [NSAttributedString.Key: Any] = [.font: font(header: row == 0, textScale: textScale)]
            for (column, cell) in cells.prefix(widest.count).enumerated() {
                widest[column] = max(widest[column], (cell as NSString).size(withAttributes: attributes).width)
            }
        }
        // Two points of slack: SwiftUI must not wrap a cell AppKit measured as one line.
        let scale = CGFloat(textScale)
        return widest.map { min(max(($0 + 2).rounded(.up), minimumWidth * scale), maximumWidth * scale) }
    }
}

private struct LiteralSurfaceText: NSViewRepresentable {
    let text: String
    @Environment(\.softmaxTextScale) private var textScale
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast

    func makeNSView(context: Context) -> NSScrollView {
        // AppKit's factory sizes the text view to its scroll view.
        let scroll = NSTextView.scrollableTextView()
        guard let view = scroll.documentView as? NSTextView else { return scroll }
        view.isEditable = false
        view.isSelectable = true
        view.isRichText = false
        view.isAutomaticLinkDetectionEnabled = false
        view.isAutomaticDataDetectionEnabled = false
        view.textContainerInset = NSSize(width: 12, height: 12)
        // The themed window background shows through.
        scroll.drawsBackground = false
        view.drawsBackground = false
        view.string = text
        style(view)
        return scroll
    }

    func updateNSView(_ scroll: NSScrollView, context: Context) {
        guard let view = scroll.documentView as? NSTextView else { return }
        if view.string != text { view.string = text }
        style(view)
    }

    private func style(_ view: NSTextView) {
        view.font = .systemFont(ofSize: SoftmaxDesignTokens.fontBody * textScale)
        view.textColor = contrast == .increased ? .textColor
            : NSColor(scheme == .dark ? SoftmaxDesignTokens.Dark.ink : SoftmaxDesignTokens.Light.ink)
    }
}
