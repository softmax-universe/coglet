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

/// One admitted URL per presentation; retirement fences even a loader that ignores cancellation.
@MainActor
final class ImageSurfaceRecovery: ObservableObject {
    enum State { case idle, loading, loaded(NSImage), failed }
    typealias Load = @MainActor (URL, DisplayURLPolicy) async throws -> Data
    @Published private(set) var state: State = .idle
    private var task: Task<Void, Never>?
    private var attempt = UUID()
    private var source: (URL, DisplayURLPolicy)?
    private let load: Load

    init(load: @escaping Load = { try await ImageSurfaceLoader.load($0, policy: $1) }) {
        self.load = load
    }

    func open(_ url: URL, policy: DisplayURLPolicy) {
        close()
        source = (url, policy)
        begin()
    }

    func retry() {
        guard case .failed = state else { return }
        begin() // Changes state synchronously, before another click can be admitted.
    }

    func close() {
        attempt = UUID()
        task?.cancel()
        task = nil
        source = nil
        state = .idle
    }

    private func begin() {
        guard let (url, policy) = source else { return }
        let token = UUID()
        attempt = token
        state = .loading
        let load = self.load
        task = Task { [weak self] in
            do {
                let data = try await load(url, policy)
                try Task.checkCancellation()
                guard let decoded = NSImage(data: data) else { throw URLError(.cannotDecodeContentData) }
                guard let self, self.attempt == token, !Task.isCancelled else { return }
                self.task = nil
                self.state = .loaded(decoded)
            } catch {
                guard let self, self.attempt == token, !Task.isCancelled else { return }
                self.task = nil
                self.state = .failed
            }
        }
    }
}

/// Native controls keep keyboard activation and measurable AppKit geometry at minimum size.
struct ImageSurfaceFailureControls: NSViewRepresentable {
    var retry: () -> Void

    final class Controls: NSView {
        let message = NSTextField(labelWithString: "Unable to load image")
        let button = NSButton(title: "Try again", target: nil, action: nil)
        var retry: () -> Void = {}

        override init(frame: NSRect) {
            super.init(frame: frame)
            wantsLayer = true
            message.textColor = .labelColor
            message.font = .systemFont(ofSize: 13)
            message.alignment = .center
            button.bezelStyle = .rounded
            button.target = self
            button.action = #selector(tryAgain)
            button.setAccessibilityIdentifier("image.try-again")
            message.setAccessibilityIdentifier("image.failure")
            let stack = NSStackView(views: [message, button])
            stack.orientation = .vertical
            stack.alignment = .centerX
            stack.spacing = 12
            stack.translatesAutoresizingMaskIntoConstraints = false
            addSubview(stack)
            NSLayoutConstraint.activate([
                stack.centerXAnchor.constraint(equalTo: centerXAnchor),
                stack.centerYAnchor.constraint(equalTo: centerYAnchor),
                stack.leadingAnchor.constraint(greaterThanOrEqualTo: leadingAnchor, constant: 16),
                stack.trailingAnchor.constraint(lessThanOrEqualTo: trailingAnchor, constant: -16),
                stack.topAnchor.constraint(greaterThanOrEqualTo: topAnchor, constant: 16),
                stack.bottomAnchor.constraint(lessThanOrEqualTo: bottomAnchor, constant: -16)
            ])
        }
        required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }
        override func updateLayer() { layer?.backgroundColor = NSColor.windowBackgroundColor.cgColor }
        @objc private func tryAgain() { retry() }
    }

    func makeNSView(context: Context) -> Controls { Controls(frame: .zero) }
    func updateNSView(_ view: Controls, context: Context) { view.retry = retry }
}

/// Aspect-fit image surface with pinch/slider zoom. Loads a local file or an https/loopback image.
struct ImageSurfaceView: View {
    let url: URL
    let policy: DisplayURLPolicy
    @StateObject private var recovery = ImageSurfaceRecovery()
    private var image: NSImage? {
        if case .loaded(let image) = recovery.state { return image }
        return nil
    }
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
            } else if case .failed = recovery.state {
                ImageSurfaceFailureControls { recovery.retry() }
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
