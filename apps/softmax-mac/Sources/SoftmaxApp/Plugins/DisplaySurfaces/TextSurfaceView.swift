import AppKit
import SoftmaxCore
import SwiftUI

/// Literal content only: no Markdown, HTML, data detectors or navigation callbacks.
struct TextSurfaceView: View {
    let text: String
    let isTable: Bool

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Text(isTable ? "Table" : "Text").font(.headline)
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
                let rows = (try? DisplayTextPolicy.tableRows(text)) ?? []
                ScrollView([.horizontal, .vertical]) {
                    LazyVStack(alignment: .leading, spacing: 0) {
                        ForEach(rows.indices, id: \.self) { row in
                            HStack(alignment: .top, spacing: 0) {
                                ForEach(rows[row].indices, id: \.self) { column in
                                    Text(verbatim: rows[row][column])
                                        .fontWeight(row == 0 ? .semibold : .regular)
                                        .textSelection(.enabled)
                                        .frame(width: 180, alignment: .leading)
                                        .padding(8)
                                }
                            }
                            .background(row == 0 ? Color.primary.opacity(0.08) : Color.clear)
                            Divider()
                        }
                    }
                }
            } else {
                LiteralSurfaceText(text: text)
            }
        }
    }
}

private struct LiteralSurfaceText: NSViewRepresentable {
    let text: String

    func makeNSView(context: Context) -> NSScrollView {
        let scroll = NSScrollView()
        scroll.hasVerticalScroller = true
        let view = NSTextView()
        view.isEditable = false
        view.isSelectable = true
        view.isRichText = false
        view.isAutomaticLinkDetectionEnabled = false
        view.isAutomaticDataDetectionEnabled = false
        view.isHorizontallyResizable = false
        view.isVerticallyResizable = true
        view.minSize = NSSize(width: 0, height: 0)
        view.maxSize = NSSize(width: CGFloat.greatestFiniteMagnitude, height: CGFloat.greatestFiniteMagnitude)
        view.autoresizingMask = [.width]
        view.textContainer?.widthTracksTextView = true
        view.textContainerInset = NSSize(width: 12, height: 12)
        view.font = .systemFont(ofSize: NSFont.systemFontSize)
        view.string = text
        view.textColor = .textColor // a bare NSTextView stays black in dark mode
        scroll.documentView = view
        return scroll
    }

    func updateNSView(_ view: NSScrollView, context: Context) {
        (view.documentView as? NSTextView)?.string = text
    }
}
