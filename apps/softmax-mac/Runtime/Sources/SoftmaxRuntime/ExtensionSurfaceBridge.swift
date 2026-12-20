import Foundation
import CogletSurface
import CogletTypes

public enum ExtensionSurfaceFailure: Swift.Error, Sendable {
    case permissionDenied
    case conflict
    case invalidArguments
    case exhausted
    case unsupported
    case notFound
    case cancelled
    case deadlineExceeded
    case unavailable

    func nativeError() -> NativeSurfaceError {
        switch self {
        case .permissionDenied: return NativeSurfaceError("permission_denied")
        case .conflict: return NativeSurfaceError("conflict")
        case .invalidArguments: return NativeSurfaceError("invalid_argument")
        case .exhausted: return NativeSurfaceError("resource_exhausted")
        case .unsupported: return NativeSurfaceError("unsupported")
        case .notFound: return NativeSurfaceError("not_found")
        case .cancelled: return NativeSurfaceError("cancelled")
        case .deadlineExceeded: return NativeSurfaceError("deadline_exceeded")
        case .unavailable: return NativeSurfaceError("unavailable")
        }
    }
}

/// Abstract host seam implemented by product adapters (such as `ScreenCaptureAdapter`
/// and `OverlayAdapter`) so `SoftmaxRuntime` stays decoupled from AppKit/ScreenCaptureKit
/// targets while enforcing identical SDK custody, grants, and lifecycle fencing.
public protocol ExtensionSurfaceHandler: AnyObject, Sendable {
    var namespacePrefix: String { get }
    var readOperations: Set<String> { get }
    var actionOperations: Set<String> { get }
    var eventOperations: Set<String> { get }
    var exclusiveResource: String? { get }

    func captureReadSnapshot(owner: String) async throws -> [String: CBORValue]
    func performAction(operation: String, args: CBORValue, owner: String, actionID: String) async throws -> CBORValue
    func attachEvents(_ emit: (@Sendable (String, CBORValue) -> Void)?) async
    func acquireResource(owner: String) async throws
    func releaseResource(owner: String) async
}

/// For actions that can wait for a person or enter a sequence of native effects,
/// recheck the original ticket and grant at the effect boundary.
public protocol ExtensionSurfaceAuthorizedHandler: ExtensionSurfaceHandler {
    func performAuthorizedAction(operation: String, args: CBORValue, owner: String, actionID: String,
                                 authorized: @escaping @Sendable () -> Bool) async throws -> CBORValue
}

/// Thread-safe action/read/event custody mailbox for a single extension surface
/// family (e.g. `screen.*` or `overlay.*`). Mirrors `AppSurfaceMailbox`'s exact
/// preflight -> durable begin -> authorized async execution -> receipt reconcile model.
public final class ExtensionSurfaceMailbox: @unchecked Sendable {
    public struct Ticket: Sendable {
        fileprivate let identity: UUID
        public let operation: String
        public let args: CBORValue
        public let owner: String
        public let id: String
        public let epoch: UInt64
        public let deadline: UInt64
    }

    public struct Receipt: Sendable {
        public let ticket: Ticket
        public let result: NativeSurfaceResult
    }

    private enum Stage { case queued, running, entered }
    private struct Pending {
        let ticket: Ticket
        var stage: Stage = .queued
        var result: NativeSurfaceResult?
        var task: Task<Void, Never>?
        var receiptDrained = false
    }

    private let lock = NSLock()
    private let clock: () -> UInt64
    private var active = false
    private var retired = false
    private var incarnation: UInt64 = 0
    private var epoch: UInt64 = 0
    private var grant: EffectiveSurfaceGrant?
    private var snapshots: [String: CBORValue] = [:]
    private var pending: [UUID: Pending] = [:]
    private var order: [UUID] = []
    private var events: [(operation: String, payload: CBORValue)] = []
    private var eventBytes = 0
    private var emissionPermit: UInt64 = 0
    private var activeEmission: UInt64?

    public init(clock: @escaping () -> UInt64 = { DispatchTime.now().uptimeNanoseconds / 1_000 }) {
        self.clock = clock
    }

    public func activate(incarnation: UInt64, epoch: UInt64, grant: EffectiveSurfaceGrant, snapshots: [String: CBORValue]) throws {
        lock.lock(); defer { lock.unlock() }
        guard !retired, !active else { throw NativeSurfaceError("unavailable") }
        self.incarnation = incarnation
        self.epoch = epoch
        self.grant = grant
        self.snapshots = snapshots
        self.active = true
    }

    public func isLive(incarnation: UInt64, epoch: UInt64) -> Bool {
        lock.lock(); defer { lock.unlock() }
        return active && !retired && self.incarnation == incarnation && self.epoch == epoch
    }

    public func updateSnapshots(_ snapshots: [String: CBORValue]) {
        lock.lock(); defer { lock.unlock() }
        guard active, !retired else { return }
        self.snapshots = snapshots
    }

    public func readSnapshot(operation: String, owner: String, allowedReads: Set<String>) throws -> CBORValue {
        lock.lock(); defer { lock.unlock() }
        let now = clock()
        guard active, !retired, let grant, grant.coglet == owner, grant.expires > now,
              grant.operations.contains(operation), allowedReads.contains(operation),
              let value = snapshots[operation] else {
            throw NativeSurfaceError("unavailable")
        }
        return value
    }

    public func checkCapacity(operation: String, allowedActions: Set<String>) throws {
        lock.lock(); defer { lock.unlock() }
        let now = clock()
        guard active, !retired, let grant, grant.expires > now,
              grant.operations.contains(operation), allowedActions.contains(operation) else {
            throw NativeSurfaceError("unavailable")
        }
        guard pending.count < 16 else {
            throw NativeSurfaceError("resource_exhausted")
        }
    }

    public func enqueue(operation: String, args: CBORValue, action: CBORValue, epoch: UInt64) throws {
        guard case .text(let owner)? = action["coglet"],
              case .text(let id)? = action["id"],
              case .unsigned(let deadline)? = action["deadline"] else {
            throw NativeSurfaceError("invalid_argument")
        }
        lock.lock(); defer { lock.unlock() }
        let now = clock()
        guard active, !retired, self.epoch == epoch, let grant,
              grant.coglet == owner, grant.expires > now, deadline > now,
              grant.operations.contains(operation) else {
            throw NativeSurfaceError("unavailable")
        }
        guard pending.count < 16 else {
            throw NativeSurfaceError("resource_exhausted")
        }
        let ticket = Ticket(identity: UUID(), operation: operation, args: args, owner: owner, id: id, epoch: epoch, deadline: deadline)
        pending[ticket.identity] = Pending(ticket: ticket)
        order.append(ticket.identity)
    }

    public func queuedTickets() -> [Ticket] {
        lock.lock(); defer { lock.unlock() }
        guard active, !retired else { return [] }
        var claimed: [Ticket] = []
        for id in order {
            guard var row = pending[id], row.stage == .queued, row.result == nil else { continue }
            row.stage = .running
            pending[id] = row
            claimed.append(row.ticket)
        }
        return claimed
    }

    public func authorize(_ ticket: Ticket) -> Bool {
        lock.lock(); defer { lock.unlock() }
        let now = clock()
        return active && !retired && epoch == ticket.epoch && grant?.coglet == ticket.owner &&
            (grant?.expires ?? 0) > now && ticket.deadline > now &&
            pending[ticket.identity]?.stage == .running && pending[ticket.identity]?.result == nil
    }

    public func attachTask(_ task: Task<Void, Never>, for ticket: Ticket) {
        lock.lock()
        pending[ticket.identity]?.task = task
        let cancel = pending[ticket.identity]?.result != nil || !active || retired
        lock.unlock()
        if cancel { task.cancel() }
    }

    public func finish(_ ticket: Ticket, result: NativeSurfaceResult) {
        lock.lock(); defer { lock.unlock() }
        guard var row = pending[ticket.identity] else { return }
        row.task = nil
        row.stage = .entered
        if row.result == nil { row.result = result }
        pending[ticket.identity] = row.receiptDrained ? nil : row
        if row.receiptDrained { order.removeAll { $0 == ticket.identity } }
    }

    public func execute(_ handler: any ExtensionSurfaceHandler, ticket: Ticket) {
        guard authorize(ticket) else {
            finish(ticket, result: .failed(NativeSurfaceError("cancelled")))
            return
        }
        let task = Task { [weak self, handler] in
            guard let self else { return }
            let result: NativeSurfaceResult
            do {
                guard self.authorize(ticket) else {
                    self.finish(ticket, result: .failed(NativeSurfaceError("cancelled")))
                    return
                }
                let value: CBORValue
                if let scoped = handler as? any ExtensionSurfaceAuthorizedHandler {
                    value = try await scoped.performAuthorizedAction(operation: ticket.operation, args: ticket.args,
                        owner: ticket.owner, actionID: ticket.id, authorized: { [weak self] in
                            self?.authorize(ticket) == true
                        })
                } else {
                    value = try await handler.performAction(operation: ticket.operation, args: ticket.args,
                                                            owner: ticket.owner, actionID: ticket.id)
                }
                result = .succeeded(value)
            } catch {
                result = .failed(Self.failure(error))
            }
            self.finish(ticket, result: result)
        }
        attachTask(task, for: ticket)
    }

    public func observe(operation: String, payload: CBORValue) throws {
        let encoded = try CBORCodec.encodeProfile(payload)
        lock.lock(); defer { lock.unlock() }
        guard active, !retired, let grant, grant.operations.contains(operation), grant.expires > clock() else { return }
        guard events.count < 256, eventBytes + encoded.count <= 524_288 else {
            throw NativeSurfaceError("resource_exhausted")
        }
        events.append((operation, payload))
        eventBytes += encoded.count
    }

    public func drainEvents() -> [(operation: String, payload: CBORValue)] {
        lock.lock(); defer { lock.unlock() }
        let out = events
        events = []
        eventBytes = 0
        return out
    }

    public func drainReceipts() -> [Receipt] {
        lock.lock(); defer { lock.unlock() }
        let completed = order.compactMap { id -> Receipt? in
            guard let row = pending[id], !row.receiptDrained, let result = row.result else { return nil }
            return Receipt(ticket: row.ticket, result: result)
        }
        for receipt in completed {
            let id = receipt.ticket.identity
            if pending[id]?.stage == .running {
                pending[id]?.receiptDrained = true
            } else {
                pending[id] = nil
                order.removeAll { $0 == id }
            }
        }
        return completed
    }

    public func enterEmission(incarnation: UInt64, epoch: UInt64) throws -> UInt64 {
        lock.lock(); defer { lock.unlock() }
        guard active, !retired, self.incarnation == incarnation, self.epoch == epoch, activeEmission == nil else {
            throw NativeSurfaceError("unavailable")
        }
        emissionPermit &+= 1
        activeEmission = emissionPermit
        return emissionPermit
    }

    public func finishEmission(_ permit: UInt64) {
        lock.lock(); defer { lock.unlock() }
        if activeEmission == permit { activeEmission = nil }
    }

    public func cancelPending(owner: String) {
        lock.lock()
        var tasks: [Task<Void, Never>] = []
        for id in order where pending[id]?.ticket.owner == owner && pending[id]?.stage != .entered && pending[id]?.result == nil {
            pending[id]?.result = .failed(NativeSurfaceError("cancelled"))
            if let task = pending[id]?.task { tasks.append(task) }
        }
        lock.unlock()
        for task in tasks { task.cancel() }
    }

    public func stop() {
        lock.lock()
        let tasks = stopLocked()
        lock.unlock()
        for task in tasks { task.cancel() }
    }

    public func retire() {
        lock.lock()
        retired = true
        let tasks = stopLocked()
        lock.unlock()
        for task in tasks { task.cancel() }
    }

    private func stopLocked() -> [Task<Void, Never>] {
        active = false
        snapshots = [:]
        events = []
        eventBytes = 0
        if incarnation != 0 { retired = true }
        var tasks: [Task<Void, Never>] = []
        for id in order {
            if pending[id]?.stage != .entered && pending[id]?.result == nil {
                pending[id]?.result = .failed(NativeSurfaceError("cancelled"))
            }
            if let task = pending[id]?.task { tasks.append(task) }
        }
        return tasks
    }

    public static func failure(_ error: any Swift.Error) -> NativeSurfaceError {
        if let native = error as? NativeSurfaceError { return native }
        if let ext = error as? ExtensionSurfaceFailure { return ext.nativeError() }
        return NativeSurfaceError("unavailable")
    }
}

public final class ExtensionSurfaceBackend: SurfaceNativeBackend {
    public let mailbox: ExtensionSurfaceMailbox
    private let readOperations: Set<String>
    private let actionOperations: Set<String>
    private var prepared: (action: CBORValue, operation: String, args: CBORValue)?

    public init(mailbox: ExtensionSurfaceMailbox, handler: any ExtensionSurfaceHandler) {
        self.mailbox = mailbox
        self.readOperations = handler.readOperations
        self.actionOperations = handler.actionOperations
    }

    public func preflight(action: CBORValue, now: UInt64) throws {
        prepared = nil
        guard case .text(let operation)? = action["capability"],
              actionOperations.contains(operation),
              let args = action["args"] else {
            throw NativeSurfaceError("unsupported")
        }
        try mailbox.checkCapacity(operation: operation, allowedActions: actionOperations)
        prepared = (action, operation, args)
    }

    public func begin(action: CBORValue, epoch: UInt64, now: UInt64) throws -> NativeSurfaceResult? {
        defer { prepared = nil }
        guard let prepared, prepared.action == action else { throw NativeSurfaceError("conflict") }
        try mailbox.enqueue(operation: prepared.operation, args: prepared.args, action: action, epoch: epoch)
        return nil
    }

    public func read(operation: String, args: CBORValue, owner: String, now: UInt64) throws -> CBORValue {
        try mailbox.readSnapshot(operation: operation, owner: owner, allowedReads: readOperations)
    }

    public func stop(owner: String?) {
        prepared = nil
        if let owner { mailbox.cancelPending(owner: owner) } else { mailbox.stop() }
    }

    public func reconcile(_ session: SurfaceSession) throws {
        for receipt in mailbox.drainReceipts() {
            try session.complete(owner: receipt.ticket.owner, id: receipt.ticket.id,
                                 epoch: receipt.ticket.epoch, result: receipt.result)
        }
    }
}

public final class ExtensionSurfaceConnection {
    public let incarnation: UInt64
    public let epoch: UInt64
    public let mailbox: ExtensionSurfaceMailbox
    private var custody: UUID
    private var custodyAdopted = false
    private let tokens: [String: ExtensionObservationToken]

    public init(session: SurfaceSession, mailbox: ExtensionSurfaceMailbox, grant: EffectiveSurfaceGrant,
                operations: [SurfaceOperation], prefix: String, snapshots: [String: CBORValue]) throws {
        self.mailbox = mailbox
        incarnation = try session.reserveSourceIncarnation()
        epoch = session.grantEpoch
        var opened: [String: ExtensionObservationToken] = [:]
        do {
            for operation in operations where operation.direction == .event && operation.name.hasPrefix(prefix) {
                opened[operation.name] = try session.openExtensionObservationSession(owner: grant.coglet,
                                                                                     operation: operation.name,
                                                                                     epoch: epoch)
            }
            try mailbox.activate(incarnation: incarnation, epoch: epoch, grant: grant, snapshots: snapshots)
        } catch {
            mailbox.stop()
            for token in opened.values { session.closeExtensionObservationSession(token) }
            throw error
        }
        self.tokens = opened
        self.custody = session.egressCustody
    }

    /// Latches the session's final setup `egressCustody` once all sibling
    /// extension connections for the same startup have opened their tokens.
    public func adoptSetupCustody(from session: SurfaceSession) throws {
        guard !custodyAdopted, session.grantEpoch == epoch, !session.isKilled,
              mailbox.isLive(incarnation: incarnation, epoch: epoch),
              tokens.values.allSatisfy({ session.extensionObservationIsCurrent($0) }) else {
            mailbox.stop()
            throw NativeSurfaceError("unavailable")
        }
        custodyAdopted = true
        custody = session.egressCustody
    }

    public func validate(_ session: SurfaceSession) throws {
        guard session.egressCustody == custody, session.grantEpoch == epoch, !session.isKilled,
              mailbox.isLive(incarnation: incarnation, epoch: epoch),
              tokens.values.allSatisfy({ session.extensionObservationIsCurrent($0) }) else {
            mailbox.stop()
            throw NativeSurfaceError("unavailable")
        }
    }

    public func publishEvents(_ session: SurfaceSession) throws {
        try validate(session)
        for event in mailbox.drainEvents() {
            guard let token = tokens[event.operation],
                  try session.publishExtensionObservation(token, payload: event.payload) else {
                mailbox.stop()
                throw NativeSurfaceError("permission_denied")
            }
            try validate(session)
        }
    }
}
