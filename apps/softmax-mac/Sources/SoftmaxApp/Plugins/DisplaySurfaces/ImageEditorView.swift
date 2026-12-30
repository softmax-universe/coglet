import AppKit
import SoftmaxCore
import SwiftUI
import UniformTypeIdentifiers

struct ImageEditorView: View {
    let url: URL
    let policy: DisplayURLPolicy
    @ObservedObject var session: ImageEditorSession
    @State private var mode = "Edit"
    @State private var tool = "crop"
    @State private var callout = "Note"
    @State private var comparison = 0.5
    @State private var exportError: String?
    @State private var selection: CGRect?
    @Environment(\.softmaxTextScale) private var textScale

    var body: some View {
        // Bound both the export header and preview to the actual viewport.
        // Leaving the header outside this reader lets ViewThatFits advertise
        // its horizontal ideal width to NSHostingView at larger text scales.
        GeometryReader { viewport in
        VStack(spacing: 0) {
        ImageEditorExportControls(session: session, copy: copy, save: save, provider: provider)
        ScrollView {
        VStack(spacing: 8) {
            // Horizontal scrolling keeps every control reachable at minimum width and large text.
            ScrollView(.horizontal) {
                HStack {
                    Picker("Tool", selection: $tool) {
                        Text("Crop").tag("crop")
                        ForEach(DisplayImageEdit.Annotation.Kind.allCases, id: \.rawValue) { Text($0.rawValue.capitalized).tag($0.rawValue) }
                    }.frame(width: 180)
                    TextField("Callout", text: $callout).frame(width: 140)
                    Menu("Aspect") {
                        Button("Original") { preset(nil) }
                        Button("Square") { preset(1) }
                        Button("4:3") { preset(4.0 / 3) }
                        Button("16:9") { preset(16.0 / 9) }
                    }
                    Menu("Resize") {
                        Button("Crop pixels") { resize(nil) }
                        ForEach([640, 1280, 1920, 4096], id: \.self) { width in
                            Button("\(width) px wide") { resize(width) }
                        }
                    }
                    Button("Undo") { session.undo() }.disabled(!session.canUndo)
                    Button("Reset") { session.replace(.init()) }
                }.padding(8)
            }.fixedSize(horizontal: false, vertical: true)
            Picker("Compare", selection: $mode) {
                Text("Edit").tag("Edit"); Text("Side by side").tag("Side by side"); Text("Slider").tag("Slider")
            }.pickerStyle(.segmented).padding(.horizontal, 8)
            if let original = session.original, let preview = session.preview {
                if mode == "Edit" {
                    // Editing always shows the full original coordinate space, even after a crop.
                    GeometryReader { proxy in
                        let size = fit(original, in: proxy.size)
                        ZStack {
                            Image(decorative: original, scale: 1).resizable().frame(width: size.width, height: size.height)
                            Rectangle().stroke(.white, lineWidth: 2)
                                .frame(width: size.width * session.recipe.crop.width, height: size.height * session.recipe.crop.height)
                                .position(x: size.width * (session.recipe.crop.x + session.recipe.crop.width / 2),
                                          y: size.height * (session.recipe.crop.y + session.recipe.crop.height / 2))
                            if let selection {
                                Rectangle().stroke(.red, lineWidth: 2).frame(width: selection.width, height: selection.height)
                                    .position(x: selection.midX, y: selection.midY)
                            }
                        }.frame(width: size.width, height: size.height).contentShape(Rectangle())
                            .gesture(DragGesture(minimumDistance: 2).onChanged { selection = rect($0, size: size) }
                                .onEnded { value in apply(rect(value, size: size), size: size); selection = nil })
                            .frame(maxWidth: .infinity, maxHeight: .infinity)
                    }.frame(height: 320).accessibilityLabel("Original image. Drag to crop or annotate; compare to see edited result.")
                } else if mode == "Side by side" {
                    HStack { labeled("Before", NSImage(cgImage: original, size: NSSize(width: original.width, height: original.height))); labeled("After", preview) }.frame(height: 320)
                } else {
                    VStack {
                        GeometryReader { proxy in
                            ZStack(alignment: .leading) {
                                Image(nsImage: preview).resizable().scaledToFit()
                                Image(decorative: original, scale: 1).resizable().scaledToFit()
                                    .mask(alignment: .leading) { Rectangle().frame(width: proxy.size.width * comparison) }
                            }.frame(maxWidth: .infinity, maxHeight: .infinity)
                        }
                        .frame(height: 320)
                        Slider(value: $comparison, in: 0...1) { Text("Before / after split") }
                    }
                }
                Text("Crop and marks use original coordinates. Blur/pixelation may leave information recoverable; do not rely on them to remove secrets.")
                    .font(.system(size: 11 * textScale)).fixedSize(horizontal: false, vertical: true).padding(.horizontal, 8)
                Text("\(session.recipe.annotations.count) marks").padding(.horizontal, 8)
            } else if session.failed {
                SurfaceFailureView(source: "image-editor", message: "Unable to load or render image") { session.open(url, policy: policy) }
            } else { ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity) }
            if let exportError { Text(exportError).fixedSize(horizontal: false, vertical: true).padding(8) }
        }
        .frame(width: viewport.size.width)
        }
        }
        .frame(width: viewport.size.width, height: viewport.size.height, alignment: .top)
        }
        .font(.system(size: 13 * textScale))
        .task(id: url) { session.open(url, policy: policy) }
        .onDisappear { session.release() }
    }
    private func labeled(_ title: String, _ image: NSImage) -> some View {
        VStack { Text(title); Image(nsImage: image).resizable().scaledToFit() }.frame(maxWidth: .infinity, maxHeight: .infinity)
    }
    private func fit(_ image: CGImage, in size: CGSize) -> CGSize {
        let scale = min(size.width / CGFloat(image.width), size.height / CGFloat(image.height))
        return CGSize(width: CGFloat(image.width) * scale, height: CGFloat(image.height) * scale)
    }
    private func rect(_ value: DragGesture.Value, size: CGSize) -> CGRect {
        let x = min(max(0, value.startLocation.x), size.width), y = min(max(0, value.startLocation.y), size.height)
        let endX = min(max(0, value.location.x), size.width), endY = min(max(0, value.location.y), size.height)
        return CGRect(x: min(x, endX), y: min(y, endY), width: abs(endX - x), height: abs(endY - y))
    }
    private func apply(_ rect: CGRect, size: CGSize) {
        guard size.width > 0, size.height > 0, rect.width >= 1, rect.height >= 1 else { return }
        let r = DisplayImageEdit.Rect(x: rect.minX / size.width, y: rect.minY / size.height,
                                     width: rect.width / size.width, height: rect.height / size.height)
        var recipe = session.recipe
        if tool == "crop" { recipe.crop = r }
        else if let kind = DisplayImageEdit.Annotation.Kind(rawValue: tool) {
            recipe.annotations.append(.init(kind: kind, rect: r, text: kind == .text ? String(callout.prefix(128)) : nil))
        }
        session.replace(recipe)
    }
    private func resize(_ width: Int?) { var r = session.recipe; r.outputWidth = width; session.replace(r) }
    private func preset(_ ratio: Double?) {
        guard let original = session.original else { return }
        var r = session.recipe; r.crop = .full
        if let ratio {
            let sourceRatio = Double(original.width) / Double(original.height)
            if sourceRatio > ratio { r.crop.width = ratio / sourceRatio; r.crop.x = (1 - r.crop.width) / 2 }
            else { r.crop.height = sourceRatio / ratio; r.crop.y = (1 - r.crop.height) / 2 }
        }
        session.replace(r)
    }
    private func copy() {
        guard let data = session.exportPNG(for: session.revision) else { return }
        NSPasteboard.general.clearContents(); NSPasteboard.general.setData(data, forType: .png)
    }
    private func provider() -> NSItemProvider {
        let item = NSItemProvider()
        if let data = session.exportPNG(for: session.revision) {
            item.registerDataRepresentation(forTypeIdentifier: UTType.png.identifier, visibility: .all) { done in done(data, nil); return nil }
            item.suggestedName = "Edited.png"
        }
        return item
    }
    private func save() {
        guard session.canExport else { return }
        let revision = session.revision
        let panel = NSSavePanel(); panel.allowedContentTypes = [.png]; panel.nameFieldStringValue = "Edited.png"
        panel.begin { response in
            guard response == .OK, let destination = panel.url else { return }
            do {
                // A recipe change or close while the panel was open invalidates this export.
                guard let data = session.exportPNG(for: revision) else {
                    exportError = "Image changed. Save the latest preview again."; return
                }
                try data.write(to: destination, options: .atomic); exportError = nil
            } catch { exportError = "Unable to save edited image" }
        }
    }
}

/// Outside the preview scroll region so busy state and export availability are
/// discoverable even at the minimum window size. Wrap rather than clip controls.
struct ImageEditorExportControls: View {
    @ObservedObject var session: ImageEditorSession
    var copy: () -> Void
    var save: () -> Void
    var provider: () -> NSItemProvider
    var onFrames: ([String: CGRect]) -> Void = { _ in }
    @Environment(\.softmaxTextScale) private var textScale
    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if session.busy {
                Text("Rendering latest edit… Export unavailable.")
                    .accessibilityIdentifier("image-editor.busy")
                    .background(measure("busy"))
            } else if session.failed {
                Text("Unable to render latest edit. Export unavailable.")
                if session.original != nil { Button("Retry render") { session.retry() } }
            }
            ImageEditorExportLayout { buttons }
        }
        .font(.system(size: 13 * textScale))
        .foregroundStyle(.primary)
        .fixedSize(horizontal: false, vertical: true)
        .padding(8).frame(maxWidth: .infinity, alignment: .leading)
        .background(Color(nsColor: .windowBackgroundColor))
        .overlayPreferenceValue(ImageEditorControlFrames.self) { anchors in
            GeometryReader { proxy in
                let frames = anchors.mapValues { proxy[$0] }
                // Resolve a whole layout snapshot, then deliver outside the bound
                // preference update. A fast busy -> ready turn must not lose its
                // final geometry to SwiftUI's per-frame preference update limit.
                Color.clear.task(id: frames.mapValues { [$0.minX, $0.minY, $0.width, $0.height] }) {
                    guard !Task.isCancelled else { return }
                    onFrames(frames)
                }
            }
            .allowsHitTesting(false)
            .accessibilityHidden(true)
        }
    }
    private func measure(_ name: String) -> some View {
        Color.clear.anchorPreference(key: ImageEditorControlFrames.self, value: .bounds) {
            [name: $0]
        }
    }
    @ViewBuilder private var buttons: some View {
        Button("Copy PNG", action: copy).disabled(!session.canExport)
            .accessibilityIdentifier("image-editor.copy").background(measure("copy"))
        Button("Save as…", action: save).disabled(!session.canExport)
            .accessibilityIdentifier("image-editor.save").background(measure("save"))
        if session.canExport {
            Text("Drag edited PNG").onDrag(provider)
                .accessibilityIdentifier("image-editor.drag").background(measure("drag"))
        } else {
            Text("Drag unavailable").accessibilityIdentifier("image-editor.drag-unavailable").background(measure("drag-unavailable"))
        }
    }
}

private struct ImageEditorControlFrames: PreferenceKey {
    static let defaultValue: [String: Anchor<CGRect>] = [:]
    static func reduce(value: inout [String: Anchor<CGRect>], nextValue: () -> [String: Anchor<CGRect>]) {
        value.merge(nextValue(), uniquingKeysWith: { _, new in new })
    }
}
