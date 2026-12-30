import AppKit
@preconcurrency import QuickLookThumbnailing
import SoftmaxCore
import SwiftUI

@MainActor final class LiveWidgetModel: ObservableObject {
    @Published var value: DisplayWidget
    init(_ value: DisplayWidget) { self.value = value }
}

/// No embedded web content or actions: tracker data stays literal and locally rendered.
struct LiveWidgetSurfaceView: View {
    @ObservedObject var model: LiveWidgetModel

    var body: some View {
        // Propose the actual viewport width to wrapping text. A vertical
        // scroller otherwise exports the longest label's unconstrained ideal
        // width to NSHostingView and can widen a compact workspace window.
        GeometryReader { viewport in
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                Text(verbatim: model.value.title)
                    .softmaxFont(SoftmaxDesignTokens.fontBody, weight: .semibold)
                    .fixedSize(horizontal: false, vertical: true)
                if !model.value.detail.isEmpty {
                    Text(verbatim: model.value.detail).softmaxFont(SoftmaxDesignTokens.fontBody)
                        .fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                }
                if let progress = model.value.progress {
                    ProgressView(value: progress).accessibilityLabel("Progress")
                    Text(progress, format: .percent.precision(.fractionLength(0)))
                        .softmaxFont(SoftmaxDesignTokens.fontBody)
                }
                if let deadline = model.value.deadline {
                    TimelineView(.periodic(from: .now, by: 1)) { context in
                        Text("Remaining: \(max(0, Int(deadline.timeIntervalSince(context.date)))) seconds")
                            .softmaxFont(SoftmaxDesignTokens.fontBody).monospacedDigit()
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                ForEach(model.value.metrics.indices, id: \.self) { index in
                    VStack(alignment: .leading, spacing: 4) {
                        Text(verbatim: model.value.metrics[index].key)
                            .softmaxFont(SoftmaxDesignTokens.fontBody, weight: .semibold)
                        Text(verbatim: model.value.metrics[index].value).softmaxFont(SoftmaxDesignTokens.fontBody)
                            .textSelection(.enabled)
                    }.fixedSize(horizontal: false, vertical: true)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading).padding(12)
            .frame(width: viewport.size.width, alignment: .leading)
        }
        }
        .accessibilityIdentifier("live-widget")
    }
}

struct FileStagingShelfView: View {
    let urls: [URL]
    let policy: DisplayURLPolicy
    var body: some View {
        GeometryReader { viewport in
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 12) {
                ForEach(Array(urls.enumerated()), id: \.offset) { _, url in
                    HStack(alignment: .top, spacing: 12) {
                        ShelfThumbnail(url: url, policy: policy).frame(width: 48, height: 48)
                        VStack(alignment: .leading, spacing: 6) {
                            Text(verbatim: url.lastPathComponent).softmaxFont(SoftmaxDesignTokens.fontBody)
                                .fixedSize(horizontal: false, vertical: true)
                            Button("Reveal in Finder") {
                                guard url.isFileURL, case .success = policy.validate(url) else { return }
                                NSWorkspace.shared.activateFileViewerSelecting([url])
                            }
                            .softmaxFont(SoftmaxDesignTokens.fontBody)
                        }
                        Spacer(minLength: 0)
                    }
                    .contentShape(Rectangle())
                    .onDrag {
                        // Recheck symlinks at the effect boundary, not only when opening the shelf.
                        guard url.isFileURL, case .success = policy.validate(url) else { return NSItemProvider() }
                        return NSItemProvider(object: url as NSURL)
                    }
                    .accessibilityHint("Drag to another app to use this file")
                    Divider()
                }
            }.padding(12)
            .frame(width: viewport.size.width, alignment: .leading)
        }
        }.accessibilityIdentifier("file-staging-shelf")
    }
}

private struct ShelfThumbnail: View {
    let url: URL
    let policy: DisplayURLPolicy
    @State private var image: NSImage?
    var body: some View {
        Group {
            if let image { Image(nsImage: image).resizable().scaledToFit() }
            else { Image(systemName: "doc").resizable().scaledToFit().padding(8) }
        }
        .accessibilityHidden(true)
        .task(id: url) {
            guard case .success = policy.validate(url), url.isFileURL else { return }
            let request = QLThumbnailGenerator.Request(fileAt: url, size: NSSize(width: 48, height: 48),
                                                       scale: 2, representationTypes: .thumbnail)
            // Structured cancellation prevents results from outliving a dismissed shelf.
            await withTaskCancellationHandler {
                let thumbnail = try? await QLThumbnailGenerator.shared.generateBestRepresentation(for: request)
                guard !Task.isCancelled else { return }
                image = thumbnail?.nsImage
            } onCancel: {
                QLThumbnailGenerator.shared.cancel(request)
            }
        }
    }
}

/// Deterministic, bounded edge placement, also used on screen configuration changes.
@MainActor enum WorkspaceSurfaceLayout {
    static func frame(size: NSSize, visible: NSRect, index: Int, slotSize: NSSize? = nil) -> NSRect {
        let width = min(size.width, max(1, visible.width - 24))
        let height = min(size.height, max(1, visible.height - 24))
        // Shared maximum dimensions define every slot, even when individual windows differ in size.
        let cellWidth = min(slotSize?.width ?? size.width, max(1, visible.width - 24))
        let cellHeight = min(slotSize?.height ?? size.height, max(1, visible.height - 24))
        let columns = max(1, Int((visible.width - 12) / (cellWidth + 12)))
        let fitting = max(1, Int((visible.height - 12) / (cellHeight + 12)))
        // When the grid can't hold every surface, keep one row and cascade: each further layer
        // starts a title bar lower, so no two slots share a frame or hide an earlier title bar.
        let rows = fitting * columns >= DisplaySurfaceManager.maxSurfaces ? fitting : 1
        let cell = index % (rows * columns)
        let x = visible.maxX - 12 - width - CGFloat(cell / rows) * (cellWidth + 12)
        let top = visible.maxY - 12 - CGFloat(cell % rows) * (cellHeight + 12) - CGFloat(index / (rows * columns)) * 32
        let y = max(visible.minY + 12, top - height)
        return NSRect(x: x, y: y, width: width, height: max(1, top - y))
    }
}
