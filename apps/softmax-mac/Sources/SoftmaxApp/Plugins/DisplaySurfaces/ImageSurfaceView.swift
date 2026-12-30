import AppKit
import Darwin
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

    /// `didInspect` is a test seam, run between inspecting an opened local file and reading it.
    static func load(_ url: URL, policy: DisplayURLPolicy,
                     didInspect: @escaping @Sendable () throws -> Void = {}) async throws -> Data {
        if url.isFileURL {
            let reader = Task.detached(priority: .userInitiated) { try readFile(url, didInspect: didInspect) }
            // A detached task does not inherit cancellation: pass it on, so a closed surface stops reading.
            return try await withTaskCancellationHandler { try await reader.value } onCancel: { reader.cancel() }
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

    /// Reads a regular file through one descriptor, so that a path replaced meanwhile changes nothing,
    /// and bounds the bytes actually read, so that a file that grows cannot pass `maxBytes`.
    static func readFile(_ url: URL, didInspect: () throws -> Void = {}) throws -> Data {
        try Task.checkCancellation()
        // Nonblocking: opening a FIFO without a writer returns at once, to be refused below.
        let descriptor = url.withUnsafeFileSystemRepresentation { path in
            path.map { Darwin.open($0, O_RDONLY | O_NONBLOCK | O_CLOEXEC | O_NOCTTY) } ?? -1
        }
        guard descriptor >= 0 else { throw URLError(.cannotOpenFile) }
        defer { Darwin.close(descriptor) }
        var info = stat()
        guard fstat(descriptor, &info) == 0, info.st_mode & S_IFMT == S_IFREG else { throw URLError(.cannotOpenFile) }
        guard info.st_size <= off_t(maxBytes) else { throw URLError(.dataLengthExceedsMaximum) }
        try didInspect()
        try Task.checkCancellation()
        var data = Data()
        data.reserveCapacity(Int(info.st_size))
        var chunk = [UInt8](repeating: 0, count: 64 * 1024)
        while true {
            try Task.checkCancellation()
            // One byte past the limit is enough to know that the file is too large.
            let wanted = min(chunk.count, maxBytes + 1 - data.count)
            let count = chunk.withUnsafeMutableBytes { Darwin.read(descriptor, $0.baseAddress, wanted) }
            try Task.checkCancellation()
            if count == 0 { return data }
            if count < 0 {
                if errno == EINTR { continue }
                throw URLError(.cannotOpenFile)
            }
            data.append(contentsOf: chunk[0..<count])
            if data.count > maxBytes { throw URLError(.dataLengthExceedsMaximum) }
        }
    }
}

/// One admitted URL per presentation; retirement fences even a loader that ignores cancellation.
@MainActor
final class ImageSurfaceRecovery: ObservableObject {
    enum Phase { case idle, loading, loaded(NSImage), failed }
    typealias Load = @MainActor (URL, DisplayURLPolicy) async throws -> Data
    @Published private(set) var phase: Phase = .idle
    private(set) var task: Task<Void, Never>?
    private var attempt = UUID()
    private var source: (URL, DisplayURLPolicy)?
    private let load: Load

    init(load: Load? = nil) {
        if let load { self.load = load }
        else { self.load = { try await ImageSurfaceLoader.load($0, policy: $1) } }
    }

    deinit { task?.cancel() } // A torn-down window need not deliver `onDisappear`.

    func open(_ url: URL, policy: DisplayURLPolicy) {
        close()
        guard policy.allowsNavigation(to: url) else { phase = .failed; return }
        source = (url, policy)
        begin()
    }

    func retry() {
        // Admit again: a local path may have become a link out of the allowed folders since open.
        guard case .failed = phase, let (url, policy) = source, policy.allowsNavigation(to: url) else { return }
        begin() // Changes state synchronously, before another click can be admitted.
    }

    func close() {
        attempt = UUID()
        task?.cancel()
        task = nil
        source = nil
        phase = .idle
    }

    private func begin() {
        guard let (url, policy) = source else { return }
        let token = UUID()
        attempt = token
        phase = .loading
        let load = self.load
        task = Task { [weak self] in
            do {
                try Task.checkCancellation()
                let data = try await load(url, policy)
                try Task.checkCancellation()
                guard let decoded = NSImage(data: data) else { throw URLError(.cannotDecodeContentData) }
                guard let self, self.attempt == token, !Task.isCancelled else { return }
                self.task = nil
                self.phase = .loaded(decoded)
            } catch {
                guard let self, self.attempt == token, !Task.isCancelled else { return }
                self.task = nil
                self.phase = .failed
            }
        }
    }
}

/// Failed image and web surfaces: the message and Try again, in the person's Text size and
/// Appearance. Not `SoftmaxWindowRoot`: its `preferredColorScheme` would restyle the whole window,
/// and with it what a web page sees.
struct SurfaceFailureView: View {
    /// Which surface failed; names the accessibility identifiers.
    let source: String
    let message: String
    var retry: () -> Void
    @AppStorage("appearance") private var appearance = "System"
    @AppStorage("textScale") private var textScale = 1.0

    var body: some View {
        SurfaceFailureControls(source: source, message: message, textScale: textScale,
                               appearance: appearance, retry: retry)
    }
}

/// Outside the view class so that AppKit may resolve the color off the main actor.
func surfaceColor(light: Color, dark: Color) -> NSColor {
    NSColor(name: nil) { NSColor($0.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua ? dark : light) }
}

/// AppKit controls, so tests can measure their geometry and contrast at the minimum window size.
struct SurfaceFailureControls: NSViewRepresentable {
    let source: String
    let message: String
    let textScale: Double
    let appearance: String
    var retry: () -> Void

    final class Controls: NSView {
        let message = NSTextField(wrappingLabelWithString: "")
        /// Scrolls a message too tall for the window, so Try again never leaves it.
        let scroll = NSScrollView()
        let button = NSButton(title: "Try again", target: nil, action: nil)
        var retry: () -> Void = {}

        override init(frame: NSRect) {
            super.init(frame: frame)
            message.textColor = surfaceColor(light: SoftmaxDesignTokens.Light.ink, dark: SoftmaxDesignTokens.Dark.ink)
            message.alignment = .center
            message.isSelectable = false
            scroll.documentView = message
            scroll.drawsBackground = false
            scroll.hasVerticalScroller = true
            scroll.autohidesScrollers = true
            scroll.scrollerStyle = .overlay
            scroll.automaticallyAdjustsContentInsets = false
            button.bezelStyle = .flexiblePush // Grows with its title, unlike `.rounded`.
            button.target = self
            button.action = #selector(tryAgain)
            addSubview(scroll)
            addSubview(button)
        }
        required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

        func show(source: String, message text: String, textScale: Double, appearance name: String) {
            appearance = name == "Dark" ? NSAppearance(named: .darkAqua)
                : name == "Light" ? NSAppearance(named: .aqua) : nil
            let font = NSFont.systemFont(ofSize: SoftmaxDesignTokens.fontBody * textScale)
            message.stringValue = text
            message.font = font
            button.font = font
            let web = source == "web" // The web notice had these names first.
            message.setAccessibilityIdentifier(web ? "webFailureMessage" : "\(source).failure")
            button.setAccessibilityIdentifier(web ? "webFailureRetry" : "\(source).try-again")
            needsLayout = true
        }

        override func setFrameSize(_ newSize: NSSize) {
            super.setFrameSize(newSize)
            needsLayout = true
        }

        override func layout() {
            super.layout()
            let margin: CGFloat = 16, gap: CGFloat = 12
            let width = max(0, bounds.width - 2 * margin)
            let textHeight = ceil(message.cell?.cellSize(
                forBounds: NSRect(x: 0, y: 0, width: width, height: .greatestFiniteMagnitude)).height ?? 0)
            let title = button.cell?.cellSize ?? .zero
            let lineHeight = button.font.map { ceil($0.ascender - $0.descender + $0.leading) } ?? 0
            let buttonSize = NSSize(width: min(ceil(title.width) + 24, width),
                                    height: max(ceil(title.height), lineHeight + 12))
            let visible = max(0, min(textHeight, bounds.height - 2 * margin - gap - buttonSize.height))
            let bottom = floor((bounds.height - visible - gap - buttonSize.height) / 2)
            button.frame = NSRect(origin: NSPoint(x: floor((bounds.width - buttonSize.width) / 2), y: bottom),
                                  size: buttonSize)
            scroll.frame = NSRect(x: margin, y: bottom + buttonSize.height + gap, width: width, height: visible)
            message.frame = NSRect(x: 0, y: 0, width: width, height: textHeight)
            scroll.verticalScrollElasticity = textHeight > visible ? .automatic : .none
            scroll.contentView.scroll(to: .zero) // The label is flipped: zero is its first line.
            scroll.reflectScrolledClipView(scroll.contentView)
            if textHeight > visible { scroll.flashScrollers() }
        }

        override func draw(_ dirtyRect: NSRect) {
            surfaceColor(light: SoftmaxDesignTokens.Light.background,
                         dark: SoftmaxDesignTokens.Dark.background).setFill()
            bounds.fill()
        }
        @objc private func tryAgain() { retry() }
    }

    // Not `.zero`: there is no room for the 16 point margins in an empty frame.
    func makeNSView(context: Context) -> Controls { Controls(frame: NSRect(x: 0, y: 0, width: 320, height: 240)) }
    func updateNSView(_ view: Controls, context: Context) {
        view.retry = retry
        view.show(source: source, message: message, textScale: textScale, appearance: appearance)
    }
    func sizeThatFits(_ proposal: ProposedViewSize, nsView: Controls, context: Context) -> CGSize? {
        proposal.replacingUnspecifiedDimensions(by: CGSize(width: 320, height: 240))
    }
}

/// Gallery actions are window-local SwiftUI shortcuts, never global key monitors.
struct ImageSurfaceView: View {
    let collection: DisplayImageCollection
    let policy: DisplayURLPolicy
    private let load: ImageSurfaceRecovery.Load?
    @State private var gallery: ImageGalleryState
    @State private var hasLoaded = false
    @AppStorage("appearance") private var appearance = "System"
    @AppStorage("textScale") private var textScale = 1.0

    init(url: URL, policy: DisplayURLPolicy, load: ImageSurfaceRecovery.Load? = nil) {
        self.init(collection: DisplayImageCollection(images: [DisplayImageItem(url: url)]), policy: policy, load: load)
    }

    init(collection: DisplayImageCollection, policy: DisplayURLPolicy, load: ImageSurfaceRecovery.Load? = nil) {
        self.collection = collection; self.policy = policy; self.load = load
        _gallery = State(initialValue: ImageGalleryState(count: collection.images.count, showsInfo: collection.showsInfo))
    }

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 1) {
                pane(gallery.selected)
                if gallery.comparing { pane(gallery.comparisonIndex) }
            }
            if collection.images.count > 1 { strip }
            if hasLoaded || collection.images.count > 1 { controls }
        }
        .background(Color(nsColor: .windowBackgroundColor))
        // `preferredColorScheme` restyles the whole window: not for a lone image that only shows its failure.
        .preferredColorScheme(!hasLoaded && collection.images.count == 1 ? nil
            : appearance == "Dark" ? .dark : appearance == "Light" ? .light : nil)
        .font(.system(size: SoftmaxDesignTokens.fontBody * textScale))
    }

    @ViewBuilder private func pane(_ index: Int) -> some View {
        if collection.images.indices.contains(index) {
            ImageGalleryPane(item: collection.images[index], policy: policy, zoom: $gallery,
                             showsInfo: gallery.showsInfo, load: load, onLoaded: { hasLoaded = $0 })
                .id(index)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }

    private var strip: some View {
        ScrollViewReader { proxy in
            ScrollView(.horizontal) {
                LazyHStack(spacing: 8) {
                    ForEach(collection.images.indices, id: \.self) { index in
                        Button { gallery.select(index) } label: {
                            ImageGalleryThumbnail(item: collection.images[index], policy: policy)
                                .frame(width: 72, height: 56)
                                .overlay(RoundedRectangle(cornerRadius: 4).strokeBorder(
                                    gallery.selected == index ? Color.accentColor : Color.secondary,
                                    lineWidth: gallery.selected == index ? 3 : 1))
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel(collection.images[index].title ?? "Image \(index + 1)")
                        .accessibilityAddTraits(gallery.selected == index ? .isSelected : [])
                        .id(index)
                    }
                }.padding(8)
            }
            .onChange(of: gallery.selected) { index in proxy.scrollTo(index, anchor: .center) }
        }
        .frame(height: 72)
        .accessibilityIdentifier("image.gallery")
    }

    private var controls: some View {
        // Horizontal scrolling keeps every action reachable at 320pt and the largest Text size.
        ScrollView(.horizontal) {
            HStack(spacing: 12) {
                if collection.images.count > 1 {
                    Button("Previous") { gallery.step(-1) }.keyboardShortcut(.leftArrow, modifiers: [])
                    Text("\(gallery.selected + 1) / \(collection.images.count)").monospacedDigit()
                    Button("Next") { gallery.step(1) }.keyboardShortcut(.rightArrow, modifiers: [])
                    Button(gallery.comparing ? "End compare" : "Compare") { gallery.toggleCompare() }
                        .keyboardShortcut("c", modifiers: [])
                }
                Button("−") { gallery.setZoom(gallery.zoom / 1.25) }.keyboardShortcut("-", modifiers: [])
                    .accessibilityLabel("Zoom out")
                Text("\(Int(gallery.zoom * 100))%").monospacedDigit()
                Button("+") { gallery.setZoom(gallery.zoom * 1.25) }.keyboardShortcut("+", modifiers: [])
                    .accessibilityLabel("Zoom in")
                Button("Fit") { gallery.setZoom(1) }.keyboardShortcut("0", modifiers: [])
                Button(gallery.showsInfo ? "Hide info" : "Info") { gallery.showsInfo.toggle() }
                    .keyboardShortcut("i", modifiers: [])
            }.padding(8)
        }
        .fixedSize(horizontal: false, vertical: true)
        .accessibilityIdentifier("image.controls")
    }

    static func clamp(_ value: CGFloat) -> CGFloat { min(max(value, 0.25), 8) }
}

private struct ImageGalleryPane: View {
    let item: DisplayImageItem
    let policy: DisplayURLPolicy
    @Binding var zoom: ImageGalleryState
    let showsInfo: Bool
    let onLoaded: (Bool) -> Void
    @StateObject private var recovery: ImageSurfaceRecovery
    @GestureState private var pinch: CGFloat = 1

    init(item: DisplayImageItem, policy: DisplayURLPolicy, zoom: Binding<ImageGalleryState>,
         showsInfo: Bool, load: ImageSurfaceRecovery.Load?, onLoaded: @escaping (Bool) -> Void) {
        self.item = item; self.policy = policy; _zoom = zoom; self.showsInfo = showsInfo; self.onLoaded = onLoaded
        _recovery = StateObject(wrappedValue: ImageSurfaceRecovery(load: load))
    }

    var body: some View {
        GeometryReader { proxy in
            ZStack(alignment: .topLeading) {
                Color(nsColor: .underPageBackgroundColor)
                if case .loaded(let image) = recovery.phase {
                    ScrollView([.horizontal, .vertical]) {
                        Image(nsImage: image).resizable().aspectRatio(contentMode: .fit)
                            .frame(width: proxy.size.width * ImageSurfaceView.clamp(zoom.zoom * pinch),
                                   height: proxy.size.height * ImageSurfaceView.clamp(zoom.zoom * pinch))
                            .accessibilityLabel(item.title ?? item.url.lastPathComponent)
                            .onTapGesture(count: 2) { zoom.setZoom(zoom.zoom == 1 ? 2 : 1) }
                    }
                    .gesture(MagnificationGesture().updating($pinch) { value, state, _ in state = value }
                        .onEnded { zoom.setZoom(zoom.zoom * $0) })
                    if showsInfo {
                        ImageInfoOverlay(item: item, dimensions: Self.dimensions(image))
                            .frame(maxWidth: max(0, proxy.size.width - 16),
                                   maxHeight: max(0, proxy.size.height * 0.45), alignment: .topLeading)
                            .padding(8)
                    }
                } else if case .failed = recovery.phase {
                    SurfaceFailureView(source: "image", message: "Unable to load image") { recovery.retry() }
                } else { ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity) }
            }.clipped()
        }
        .onReceive(recovery.$phase) { phase in
            if case .loaded = phase { onLoaded(true) } else { onLoaded(false) }
        }
        .task(id: item.url) { recovery.open(item.url, policy: policy) }
        .onDisappear { recovery.close() }
    }

    static func dimensions(_ image: NSImage) -> String {
        guard let rep = image.representations.max(by: { $0.pixelsWide < $1.pixelsWide }) else { return "Unknown dimensions" }
        return "\(rep.pixelsWide) × \(rep.pixelsHigh) pixels"
    }
}

