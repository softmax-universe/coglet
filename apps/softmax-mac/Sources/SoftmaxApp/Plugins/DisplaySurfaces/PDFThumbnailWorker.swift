import AppKit
import PDFKit

/// Only admitted bytes enter this worker. Each operation owns its PDFKit objects;
/// no UI document, page, annotation or lazily rendered NSImage crosses threads.
final class PDFThumbnailWorker: @unchecked Sendable {
    struct Raster: @unchecked Sendable { let image: CGImage }
    enum Result: Sendable { case busy, completed(Raster?) }
    private static let queue: OperationQueue = {
        let queue = OperationQueue()
        queue.name = "PDF thumbnails"
        queue.maxConcurrentOperationCount = 2
        queue.qualityOfService = .utility
        return queue
    }()
    private static let slots = DispatchSemaphore(value: 10)
    private let beforeRender: @Sendable () -> Void
    private let afterRender: @Sendable () -> Void
    init(beforeRender: @escaping @Sendable () -> Void = {}, afterRender: @escaping @Sendable () -> Void = {}) {
        self.beforeRender = beforeRender; self.afterRender = afterRender
    }
    private func reserveSlot() -> Bool { Self.slots.wait(timeout: .now()) == .success }
    func render(data: Data, page: Int, cancellation: PDFSearchWorker.Cancellation) async -> Result {
        guard reserveSlot() else { return .busy }
        return await withCheckedContinuation { continuation in
            Self.queue.addOperation {
                defer { Self.slots.signal() }
                let raster: Raster? = autoreleasepool {
                    guard !cancellation.isCancelled else { return nil }
                    self.beforeRender()
                    guard !cancellation.isCancelled,
                          let document = PDFDocument(data: data), !document.isLocked, !document.isEncrypted,
                          (1...2000).contains(document.pageCount),
                          let page = document.page(at: page - 1) else { return nil }
                    // Match admission's action stripping, without touching its UI-owned copy.
                    for annotation in page.annotations where annotation.type == "Link" || annotation.type == "Widget" {
                        page.removeAnnotation(annotation)
                    }
                    let thumbnail = page.thumbnail(of: NSSize(width: 96, height: 120), for: .cropBox)
                    guard !cancellation.isCancelled,
                          let image = thumbnail.cgImage(forProposedRect: nil, context: nil, hints: nil) else { return nil }
                    return Raster(image: image)
                }
                self.afterRender()
                continuation.resume(returning: .completed(raster))
            }
        }
    }
}

/// One outstanding render per session, two globally, at most ten admitted operations.
/// The 64-entry LRU contains only fixed-size rasters (about 3 MiB at 96 x 120 RGBA).
@MainActor final class PDFThumbnails: ObservableObject {
    static let capacity = 64
    @Published private(set) var images: [Int: NSImage] = [:]
    private var lru: [Int] = []
    private var visible: [Int] = []
    private var failed: Set<Int> = []
    private var data: Data?
    private let pages: Int
    private let worker: PDFThumbnailWorker
    private var task: Task<Void, Never>?
    private var cancellation = PDFSearchWorker.Cancellation()
    private var generation = UUID()

    init(data: Data, pages: Int, worker: PDFThumbnailWorker) {
        self.data = data; self.pages = pages; self.worker = worker
    }
    deinit { task?.cancel(); cancellation.cancel() }

    func show(_ page: Int) {
        guard data != nil, (1...pages).contains(page) else { return }
        if images[page] != nil { touch(page); return }
        if !visible.contains(page) { visible.append(page) }
        start()
    }
    func hide(_ page: Int) { visible.removeAll { $0 == page } }
    private func touch(_ page: Int) { lru.removeAll { $0 == page }; lru.append(page) }
    private func start() {
        guard task == nil, let data else { return }
        let current = generation, token = cancellation
        task = Task { [weak self] in
            guard let self else { return }
            while !Task.isCancelled, !token.isCancelled, self.generation == current,
                  let page = self.visible.first(where: { self.images[$0] == nil && !self.failed.contains($0) }) {
                let result = await self.worker.render(data: data, page: page, cancellation: token)
                guard !Task.isCancelled, !token.isCancelled, self.generation == current else { return }
                switch result {
                case .busy:
                    try? await Task.sleep(for: .milliseconds(100))
                case .completed(let raster):
                    self.visible.removeAll { $0 == page }
                    if let raster {
                        if self.images.count == Self.capacity, let oldest = self.lru.first {
                            self.images.removeValue(forKey: oldest); self.lru.removeFirst()
                        }
                        // Logical size follows the raster, not the row's fixed 48 x 60 slot.
                        // NSImageView fits these proportions into that slot without distortion.
                        self.images[page] = NSImage(cgImage: raster.image,
                            size: NSSize(width: CGFloat(raster.image.width) / 2,
                                         height: CGFloat(raster.image.height) / 2))
                        self.touch(page)
                    } else { self.failed.insert(page) }
                }
            }
            self.task = nil
        }
    }
    func dispose() {
        generation = UUID(); cancellation.cancel(); task?.cancel(); task = nil
        data = nil; visible = []; failed = []; lru = []; images = [:]
    }
}
