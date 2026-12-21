import AppKit
import SoftmaxCore
import SwiftUI

/// Cancels any redirect whose target `DisplayURLPolicy` would not have admitted on open, so an
/// approved https URL cannot bounce to http, a LAN host, a credentialed URL or another scheme.
final class PolicyRedirectGuard: NSObject, URLSessionTaskDelegate, @unchecked Sendable {
    let policy: DisplayURLPolicy
    init(policy: DisplayURLPolicy) { self.policy = policy }

    static func redirectTarget(_ request: URLRequest, policy: DisplayURLPolicy) -> URLRequest? {
        policy.allowsNavigation(to: request.url) ? request : nil
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
                    newRequest request: URLRequest, completionHandler: @escaping (URLRequest?) -> Void) {
        completionHandler(Self.redirectTarget(request, policy: policy))
    }
}

enum ImageSurfaceLoader {
    /// Upper bound for an image body, remote or local.
    static let maxBytes = 64 * 1024 * 1024

    static func load(_ url: URL, policy: DisplayURLPolicy) async throws -> Data {
        if url.isFileURL {
            return try await Task.detached(priority: .userInitiated) { try readFile(url) }.value
        }
        let config = URLSessionConfiguration.ephemeral
        config.timeoutIntervalForRequest = 20
        let session = URLSession(configuration: config, delegate: PolicyRedirectGuard(policy: policy), delegateQueue: nil)
        defer { session.finishTasksAndInvalidate() }
        let (bytes, response) = try await session.bytes(from: url)
        guard let http = response as? HTTPURLResponse, (200..<300).contains(http.statusCode) else { throw URLError(.badServerResponse) }
        if response.expectedContentLength > Int64(maxBytes) { throw URLError(.dataLengthExceedsMaximum) }
        var data = Data()
        var chunk = [UInt8]()
        chunk.reserveCapacity(64 * 1024)
        for try await byte in bytes {
            chunk.append(byte)
            if chunk.count == 64 * 1024 {
                data.append(contentsOf: chunk); chunk.removeAll(keepingCapacity: true)
                if data.count > maxBytes { throw URLError(.dataLengthExceedsMaximum) }
            }
        }
        data.append(contentsOf: chunk)
        if data.count > maxBytes { throw URLError(.dataLengthExceedsMaximum) }
        return data
    }

    static func readFile(_ url: URL) throws -> Data {
        let size = (try url.resourceValues(forKeys: [.fileSizeKey])).fileSize ?? 0
        if size > maxBytes { throw URLError(.dataLengthExceedsMaximum) }
        return try Data(contentsOf: url)
    }
}

/// Aspect-fit image surface with pinch/slider zoom. Loads a local file or an https/loopback image.
struct ImageSurfaceView: View {
    let url: URL
    let policy: DisplayURLPolicy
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
            let data = try await ImageSurfaceLoader.load(url, policy: policy)
            guard let decoded = NSImage(data: data) else { throw URLError(.cannotDecodeContentData) }
            image = decoded
        } catch { failed = true }
    }
}
