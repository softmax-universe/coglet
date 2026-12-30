import Foundation
import PDFKit

/// One extraction and one replaceable pending request per viewer. PDFKit objects never
/// cross this queue: only immutable admitted bytes and page/range values do.
final class PDFSearchWorker: @unchecked Sendable {
    struct Hit: Sendable { let page: Int; let range: NSRange }
    struct Result: Sendable { var hits: [Hit] = []; var truncated = false }
    final class Cancellation: @unchecked Sendable {
        private let lock = NSLock()
        private var cancelled = false
        func cancel() { lock.lock(); cancelled = true; lock.unlock() }
        var isCancelled: Bool { lock.lock(); defer { lock.unlock() }; return cancelled }
    }
    struct Request: Sendable {
        let data: Data
        let query: String
        let cancellation: Cancellation
        let completion: @Sendable (Result) -> Void
    }
    // A pathological page cannot create unlimited extraction threads as windows close/reopen.
    private static let queue: OperationQueue = {
        let queue = OperationQueue()
        queue.name = "PDF text extraction"
        queue.maxConcurrentOperationCount = 2
        queue.qualityOfService = .userInitiated
        return queue
    }()
    private let lock = NSLock()
    private var pending: Request?
    private var running = false
    // Injectable held extraction seam; invoked on the worker, never on MainActor.
    private let beforePage: @Sendable () -> Void
    init(beforePage: @escaping @Sendable () -> Void = {}) { self.beforePage = beforePage }

    func submit(_ request: Request) {
        lock.lock()
        pending?.cancellation.cancel()
        pending = request
        let launch = !running
        running = true
        lock.unlock()
        if launch { DispatchQueue.global(qos: .userInitiated).async { self.drain() } }
    }
    private func take() -> Request? {
        lock.lock(); defer { lock.unlock() }
        let next = pending; pending = nil
        if next == nil { running = false }
        return next
    }
    private func drain() {
        while let request = take() {
            autoreleasepool {
                guard !request.cancellation.isCancelled else { return }
                let result = search(request)
                if !request.cancellation.isCancelled { request.completion(result) }
            }
        }
    }
    private func search(_ request: Request) -> Result {
        var result = Result()
        guard let document = PDFDocument(data: request.data) else { return result }
        var budget = 4 * 1024 * 1024
        for index in 0..<min(document.pageCount, 2000) {
            guard !request.cancellation.isCancelled else { return result }
            beforePage()
            guard !request.cancellation.isCancelled else { return result }
            autoreleasepool {
                guard let page = document.page(at: index) else { return }
                // PDFKit cannot interrupt a single page.string. It is isolated here;
                // cancellation is checked on both sides and between every match.
                let text = (page.string ?? "") as NSString
                guard !request.cancellation.isCancelled else { return }
                let length = min(text.length, budget)
                budget -= length
                if length < text.length { result.truncated = true }
                var range = NSRange(location: 0, length: length)
                while range.length > 0, result.hits.count < 200, !request.cancellation.isCancelled {
                    let found = text.range(of: request.query, options: [.caseInsensitive, .literal], range: range)
                    guard found.location != NSNotFound else { break }
                    if page.selection(for: found) != nil { result.hits.append(Hit(page: index, range: found)) }
                    let end = NSMaxRange(found)
                    range = NSRange(location: end, length: length - end)
                }
            }
            if result.hits.count == 200 || budget == 0 { result.truncated = true; break }
        }
        return result
    }
}
