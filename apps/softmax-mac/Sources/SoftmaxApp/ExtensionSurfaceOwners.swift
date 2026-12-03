import Foundation
import CogletTypes
import SoftmaxRuntime

actor ScreenSurfaceOwner: ExtensionSurfaceHandler {
    nonisolated let adapter: ScreenCaptureAdapter
    nonisolated let namespacePrefix = "screen."
    nonisolated let readOperations: Set<String> = ["screen.active_window"]
    nonisolated let actionOperations: Set<String> = ["screen.capture", "screen.document"]
    nonisolated let eventOperations: Set<String> = ["screen.frame_ready", "screen.revoked"]
    nonisolated let exclusiveResource: String? = nil
    private var activeOwner: String?
    private var releasing = false

    init(adapter: ScreenCaptureAdapter) {
        self.adapter = adapter
    }

    func captureReadSnapshot(owner: String) async throws -> [String: CBORValue] {
        guard let result = try? await adapter.handleRead("screen.active_window", args: .map([])) else {
            return [:]
        }
        return ["screen.active_window": result]
    }

    func performAction(operation: String, args: CBORValue, owner: String, actionID: String) async throws -> CBORValue {
        guard activeOwner == owner, !releasing, !Task.isCancelled else { throw ExtensionSurfaceFailure.cancelled }
        do {
            return try await adapter.handleAction(operation, args: args, cogletID: owner, ownerID: owner, trigger: .action)
        } catch let error as ScreenPerceptionError {
            throw Self.mapError(error)
        }
    }

    func attachEvents(_ emit: (@Sendable (String, CBORValue) -> Void)?) async {
        await adapter.setEventHandler(emit)
    }

    func acquireResource(owner: String) async throws {
        guard !releasing else { throw ExtensionSurfaceFailure.unavailable }
        guard activeOwner == nil || activeOwner == owner else { throw ExtensionSurfaceFailure.conflict }
        activeOwner = owner
    }

    func releaseResource(owner: String) async {
        // Host teardown also calls this for overlay-only sessions. Only an
        // acquired screen session may revoke this adapter's screen opt-ins.
        guard activeOwner == owner, !releasing else { return }
        activeOwner = nil
        releasing = true
        defer { releasing = false }
        // A runtime session is also the lifetime of its private frame handles.
        // shutdown fences in-flight captures before purging the frame store;
        // stopping the mailbox alone does not revoke out-of-band dereferences.
        await adapter.shutdown()
        await adapter.documentReader.setGrantEnabled(false)
    }

    private static func mapError(_ error: ScreenPerceptionError) -> ExtensionSurfaceFailure {
        switch error {
        case .invalidArguments: return .invalidArguments
        case .permissionDenied: return .permissionDenied
        case .resourceExhausted: return .exhausted
        case .notFound: return .notFound
        case .unsupported: return .unsupported
        case .unavailable, .internalError: return .unavailable
        }
    }
}

final class OverlaySurfaceOwner: ExtensionSurfaceHandler, @unchecked Sendable {
    let namespacePrefix = "overlay."
    let readOperations: Set<String> = ["overlay.state"]
    let actionOperations: Set<String> = [
        "overlay.point", "overlay.highlight", "overlay.card",
        "overlay.pause", "overlay.resume", "overlay.clear"
    ]
    let eventOperations: Set<String> = ["overlay.action", "overlay.dismissed"]
    let exclusiveResource: String? = OverlayLimits.exclusiveResourceName

    private let adapterProvider: @MainActor () -> OverlayAdapter

    init(adapterProvider: @escaping @MainActor () -> OverlayAdapter) {
        self.adapterProvider = adapterProvider
    }

    func captureReadSnapshot(owner: String) async throws -> [String: CBORValue] {
        await MainActor.run {
            let adapter = adapterProvider()
            guard let snapshot = try? adapter.handleWireOperation("overlay.state", payload: .map([:]), owner: owner) else {
                return [:]
            }
            return ["overlay.state": Self.encodeSnapshot(snapshot)]
        }
    }

    func performAction(operation: String, args: CBORValue, owner: String, actionID: String) async throws -> CBORValue {
        let wire = try Self.wireValue(from: args)
        let state = PendingOutcomeBox()
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                Task { @MainActor in
                    let stillPending = state.setContinuationIfPending(continuation)
                    guard stillPending else { return }
                    let adapter = adapterProvider()
                    do {
                        if ["overlay.pause", "overlay.resume", "overlay.clear"].contains(operation) {
                            _ = try adapter.handleWireOperation(operation, payload: wire, owner: owner, actionID: actionID, completion: nil)
                            state.resume(with: .success(.map([])))
                            return
                        }
                        _ = try adapter.handleWireOperation(operation, payload: wire, owner: owner, actionID: actionID) { outcome in
                            switch outcome {
                            case .succeeded: state.resume(with: .success(.map([])))
                            case .cancelled: state.resume(with: .failure(ExtensionSurfaceFailure.cancelled))
                            case .failed(let error): state.resume(with: .failure(Self.mapError(error)))
                            }
                        }
                    } catch let error as OverlayError {
                        state.resume(with: .failure(Self.mapError(error)))
                    } catch {
                        state.resume(with: .failure(ExtensionSurfaceFailure.unavailable))
                    }
                }
            }
        } onCancel: {
            // Latch cancellation synchronously, before enqueueing MainActor work.
            // A child Task does not inherit this task's cancellation; checking
            // Task.isCancelled inside that child cannot fence delayed entry.
            if state.resume(with: .failure(ExtensionSurfaceFailure.cancelled)) {
                // Entry and registration run synchronously on MainActor. If
                // entry already won the lock, this cleanup runs after it.
                Task { @MainActor in
                    adapterProvider().completePendingAction(actionID: actionID, outcome: .cancelled)
                }
            }
        }
    }

    func attachEvents(_ emit: (@Sendable (String, CBORValue) -> Void)?) async {
        await MainActor.run {
            let adapter = adapterProvider()
            guard let emit else {
                adapter.onEvent = nil
                return
            }
            adapter.onEvent = { event in
                emit(event.operationName, Self.encodeEvent(event))
            }
        }
    }

    func acquireResource(owner: String) async throws {
        try await MainActor.run {
            do {
                try adapterProvider().acquireExclusiveResource(owner: owner)
            } catch let error as OverlayError {
                throw Self.mapError(error)
            }
        }
    }

    func releaseResource(owner: String) async {
        await MainActor.run {
            try? adapterProvider().releaseExclusiveResource(owner: owner, reason: .kill)
        }
    }

    private static func mapError(_ error: OverlayError) -> ExtensionSurfaceFailure {
        switch error {
        case .invalidArgument: return .invalidArguments
        case .conflict: return .conflict
        case .permissionDenied: return .permissionDenied
        case .resourceExhausted: return .exhausted
        case .notFound: return .notFound
        case .unsupported: return .unsupported
        }
    }

    private static func wireValue(from cbor: CBORValue) throws -> OverlayWireValue {
        switch cbor {
        case .null: return .null
        case .boolean(let value): return .bool(value)
        case .unsigned(let value): return .uint(value)
        case .negative(let value): return .int(value)
        case .text(let value): return .string(value)
        case .array(let items): return .array(try items.map(wireValue(from:)))
        case .map(let entries):
            var result: [String: OverlayWireValue] = [:]
            for entry in entries {
                guard result[entry.key] == nil else { throw ExtensionSurfaceFailure.invalidArguments }
                result[entry.key] = try wireValue(from: entry.value)
            }
            return .map(result)
        }
    }

    private static func encodeSnapshot(_ snapshot: OverlayStateSnapshot) -> CBORValue {
        let items: [CBORValue] = snapshot.items.map { item in
            let rect = CBORValue.map([
                CBORMapEntry("display_id", .unsigned(item.bounds.displayID)),
                CBORMapEntry("x", item.bounds.x >= 0 ? .unsigned(UInt64(item.bounds.x)) : .negative(item.bounds.x)),
                CBORMapEntry("y", item.bounds.y >= 0 ? .unsigned(UInt64(item.bounds.y)) : .negative(item.bounds.y)),
                CBORMapEntry("width", .unsigned(item.bounds.width)),
                CBORMapEntry("height", .unsigned(item.bounds.height)),
                CBORMapEntry("scale_milli", .unsigned(item.bounds.scaleMilli)),
            ])
            return .map([
                CBORMapEntry("id", .text(item.id)),
                CBORMapEntry("kind", .text(item.kind.rawValue)),
                CBORMapEntry("display_id", .unsigned(item.displayID)),
                CBORMapEntry("bounds", rect),
                CBORMapEntry("part_count", .unsigned(item.partCount)),
            ])
        }
        return .map([
            CBORMapEntry("visible", .boolean(snapshot.visible)),
            CBORMapEntry("paused", .boolean(snapshot.paused)),
            CBORMapEntry("display_ids", .array(snapshot.displayIDs.map(CBORValue.unsigned))),
            CBORMapEntry("items", .array(items)),
        ])
    }

    private static func encodeEvent(_ event: OverlayEvent) -> CBORValue {
        switch event {
        case .action(let action):
            return .map([
                CBORMapEntry("id", .text(action.id)),
                CBORMapEntry("action_id", .text(action.actionID)),
            ])
        case .dismissed(let dismissed):
            var entries: [CBORMapEntry] = [CBORMapEntry("reason", .text(dismissed.reason.rawValue))]
            if let id = dismissed.id {
                entries.insert(CBORMapEntry("id", .text(id)), at: 0)
            }
            return .map(entries)
        }
    }
}

final class PendingOutcomeBox: @unchecked Sendable {
    private let lock = NSLock()
    private var continuation: CheckedContinuation<CBORValue, any Swift.Error>?
    private var settled: Result<CBORValue, any Swift.Error>?

    func setContinuationIfPending(_ continuation: CheckedContinuation<CBORValue, any Swift.Error>) -> Bool {
        lock.lock()
        if let settled {
            lock.unlock()
            continuation.resume(with: settled)
            return false
        }
        self.continuation = continuation
        lock.unlock()
        return true
    }

    /// Returns true only when this settlement won after native entry was claimed.
    /// Retain the terminal result permanently: a late callback must not undo a
    /// pre-entry cancellation or settle a continuation twice.
    @discardableResult
    func resume(with result: Result<CBORValue, any Swift.Error>) -> Bool {
        lock.lock()
        guard settled == nil else { lock.unlock(); return false }
        settled = result
        let continuation = self.continuation
        self.continuation = nil
        lock.unlock()
        continuation?.resume(with: result)
        return continuation != nil
    }
}
