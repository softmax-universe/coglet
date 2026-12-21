import AppKit
import SwiftUI

/// Aspect-fit image surface with pinch/slider zoom. Loads a local file or an https/loopback image.
struct ImageSurfaceView: View {
    let url: URL
    @State private var image: NSImage?
    @State private var failed = false
    @State private var zoom: CGFloat = 1
    @GestureState private var pinch: CGFloat = 1

    var body: some View {
        ZStack {
            Color(nsColor: .underPageBackgroundColor)
            if let image {
                GeometryReader { proxy in
                    ScrollView([.horizontal, .vertical]) {
                        Image(nsImage: image)
                            .resizable()
                            .aspectRatio(contentMode: .fit)
                            .frame(width: proxy.size.width * effectiveZoom, height: proxy.size.height * effectiveZoom)
                            .accessibilityLabel(url.lastPathComponent)
                    }
                }
                .gesture(MagnificationGesture().updating($pinch) { value, state, _ in state = value }
                    .onEnded { zoom = Self.clamp(zoom * $0) })
            } else if failed {
                Text("Unable to load image").foregroundStyle(.secondary)
            } else {
                ProgressView()
            }
        }
        .overlay(alignment: .bottomTrailing) {
            if image != nil {
                HStack(spacing: 8) {
                    Image(systemName: "minus.magnifyingglass")
                    Slider(value: Binding(get: { Double(zoom) }, set: { zoom = Self.clamp(CGFloat($0)) }), in: 0.25...8)
                        .frame(width: 120)
                    Image(systemName: "plus.magnifyingglass")
                    Button("Fit") { zoom = 1 }.buttonStyle(.borderless)
                }
                .padding(8).background(.regularMaterial, in: RoundedRectangle(cornerRadius: 8)).padding(12)
            }
        }
        .task(id: url) { await load() }
    }

    private var effectiveZoom: CGFloat { Self.clamp(zoom * pinch) }
    static func clamp(_ value: CGFloat) -> CGFloat { min(max(value, 0.25), 8) }

    private func load() async {
        image = nil; failed = false
        do {
            let data: Data
            if url.isFileURL {
                data = try Data(contentsOf: url)
            } else {
                let config = URLSessionConfiguration.ephemeral
                config.timeoutIntervalForRequest = 20
                let (body, response) = try await URLSession(configuration: config).data(from: url)
                guard (response as? HTTPURLResponse).map({ (200..<300).contains($0.statusCode) }) ?? false else { throw URLError(.badServerResponse) }
                data = body
            }
            guard let decoded = NSImage(data: data) else { throw URLError(.cannotDecodeContentData) }
            image = decoded
        } catch { failed = true }
    }
}
