import Foundation
import PDFKit
import SoftmaxCore

/// Bounded PDFKit preparation. A document has exactly one owner: the worker until
/// completion, then the main actor. No view or PDFKit object is used concurrently.
final class PDFPreparationWorker: @unchecked Sendable {
    struct Entry: Sendable { let title: String; let page: Int }
    final class Snapshot: @unchecked Sendable {
        let data: Data
        // Single-use ownership handoff, not general Sendable access to PDFKit.
        private var document: PDFDocument?
        let outline: [Entry]
        init(data: Data, document: PDFDocument, outline: [Entry]) {
            self.data = data; self.document = document; self.outline = outline
        }
        @MainActor func takeDocument() -> PDFDocument? {
            defer { document = nil }
            return document
        }
    }
    private static let queue: OperationQueue = {
        let queue = OperationQueue()
        queue.name = "PDF preparation"
        queue.maxConcurrentOperationCount = 2
        queue.qualityOfService = .userInitiated
        return queue
    }()
    private static let slots = DispatchSemaphore(value: 10)
    private let beforeRead: @Sendable () -> Void
    init(beforeRead: @escaping @Sendable () -> Void = {}) { self.beforeRead = beforeRead }

    // Immediate admission only; never block an executor waiting for queue capacity.
    private func reserveSlot() -> Bool { Self.slots.wait(timeout: .now()) == .success }

    func prepare(url: URL, policy: DisplayURLPolicy) async throws -> Snapshot {
        try Task.checkCancellation()
        guard reserveSlot() else { throw DisplaySurfaceError.invalidPDF }
        let cancellation = PDFSearchWorker.Cancellation()
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                Self.queue.addOperation {
                    defer { Self.slots.signal() }
                    do {
                        let snapshot = try autoreleasepool {
                            try self.read(url: url, policy: policy, cancellation: cancellation)
                        }
                        continuation.resume(returning: snapshot)
                    } catch { continuation.resume(throwing: error) }
                }
            }
        } onCancel: { cancellation.cancel() }
    }
    private func read(url: URL, policy: DisplayURLPolicy,
                      cancellation: PDFSearchWorker.Cancellation) throws -> Snapshot {
        func check() throws { if cancellation.isCancelled { throw CancellationError() } }
        try check()
        beforeRead()
        try check()
        let data = try DisplayPDFFile.read(url, policy: policy)
        try check()
        guard let document = PDFDocument(data: data), !document.isLocked, !document.isEncrypted,
              (1...2000).contains(document.pageCount) else { throw DisplaySurfaceError.invalidPDF }
        for index in 0..<document.pageCount {
            try check()
            guard let page = document.page(at: index) else { throw DisplaySurfaceError.invalidPDF }
            for annotation in page.annotations where annotation.type == "Link" || annotation.type == "Widget" {
                try check()
                page.removeAnnotation(annotation)
            }
        }
        var outline: [Entry] = []
        // Bound visited nodes, not just emitted destinations (empty trees count too).
        var remaining = 500
        func visit(_ node: PDFOutline, depth: Int) throws {
            try check()
            guard depth < 16, remaining > 0 else { return }
            remaining -= 1
            if let page = node.destination?.page {
                let index = document.index(for: page)
                if index < document.pageCount {
                    outline.append(Entry(title: String((node.label ?? "Page \(index + 1)").prefix(200)), page: index + 1))
                }
            }
            for index in 0..<min(node.numberOfChildren, 500) {
                guard remaining > 0 else { break }
                if let child = node.child(at: index) { try visit(child, depth: depth + 1) }
            }
        }
        if let root = document.outlineRoot { try visit(root, depth: 0) }
        try check()
        return Snapshot(data: data, document: document, outline: outline)
    }
}
