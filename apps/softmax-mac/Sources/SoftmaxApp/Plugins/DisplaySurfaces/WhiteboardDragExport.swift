import AppKit
import SoftmaxCore
import UniformTypeIdentifiers

/// One bounded, value-semantic snapshot per drag item. Neither registration nor an
/// abandoned drag draws anything. The worker never touches a session or live view.
final class WhiteboardDragExport: @unchecked Sendable {
    typealias Render = @Sendable (DisplayWhiteboard, Bool) -> Data?
    private typealias Completion = (Data?, Error?) -> Void
    private struct Request {
        let progress: Progress
        let completion: Completion
    }
    private let board: DisplayWhiteboard
    private let png: Bool
    private let render: Render
    // Protects every mutable field, including callbacks supplied by NSItemProvider.
    private let lock = NSLock()
    private var requests: [UUID: Request] = [:]
    private var worker: Task<Void, Never>?
    private var result: Result<Data, Error>?

    init(board: DisplayWhiteboard, png: Bool, render: @escaping Render = { board, png in
        png ? WhiteboardPainter.png(board) : WhiteboardExport.svg(board)
    }) {
        self.board = board; self.png = png; self.render = render
    }

    func provider() -> NSItemProvider {
        let provider = NSItemProvider()
        provider.suggestedName = png ? "Whiteboard.png" : "Whiteboard.svg"
        provider.registerDataRepresentation(forTypeIdentifier: png ? UTType.png.identifier : UTType.svg.identifier,
                                             visibility: .all) { [self] completion in
            load(completion)
        }
        return provider
    }

    /// Internal seam also exercises cancellation without relying on pasteboard timing.
    @discardableResult func load(_ completion: @escaping (Data?, Error?) -> Void) -> Progress {
        let id = UUID(), progress = Progress(totalUnitCount: 1)
        let immediate: Result<Data, Error>? = lock.withLock {
            if let result { return result }
            // Bound even hostile concurrent repeated requests, not just rendering.
            guard requests.count < 16 else { return .failure(CocoaError(.fileReadTooLarge)) }
            requests[id] = Request(progress: progress, completion: completion)
            if worker == nil {
                worker = Task.detached(priority: .utility) { [self] in
                    guard !Task.isCancelled else { finish(.failure(CocoaError(.userCancelled))); return }
                    let output: Result<Data, Error> = autoreleasepool {
                        do { try board.validate() }
                        catch { return .failure(error) }
                        guard !Task.isCancelled else { return .failure(CocoaError(.userCancelled)) }
                        guard let data = render(board, png) else { return .failure(CocoaError(.fileReadUnknown)) }
                        return .success(data)
                    }
                    finish(output)
                }
            }
            return nil
        }
        progress.cancellationHandler = { [weak self] in self?.cancel(id) }
        if let immediate { deliver(immediate, to: Request(progress: progress, completion: completion)) }
        return progress
    }

    private func cancel(_ id: UUID) {
        let request: Request? = lock.withLock {
            guard let request = requests.removeValue(forKey: id) else { return nil }
            if requests.isEmpty {
                // Cancellation is terminal: repeated requests cannot restart an item.
                result = .failure(CocoaError(.userCancelled))
                worker?.cancel()
            }
            return request
        }
        if let request { deliver(.failure(CocoaError(.userCancelled)), to: request) }
    }

    private func finish(_ output: Result<Data, Error>) {
        let pending: [Request] = lock.withLock {
            worker = nil
            guard result == nil else { return [] }
            result = output
            let pending = Array(requests.values)
            requests.removeAll()
            worker = nil
            return pending
        }
        pending.forEach { deliver(output, to: $0) }
    }

    private func deliver(_ output: Result<Data, Error>, to request: Request) {
        request.progress.cancellationHandler = nil
        request.progress.completedUnitCount = 1
        if request.progress.isCancelled {
            request.completion(nil, CocoaError(.userCancelled))
            return
        }
        switch output {
        case .success(let data): request.completion(data, nil)
        case .failure(let error): request.completion(nil, error)
        }
    }
}
