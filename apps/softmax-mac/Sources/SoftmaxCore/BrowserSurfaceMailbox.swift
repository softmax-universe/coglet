import Foundation

// Runtime-neutral custody between the Softmax runtime (SDK control owner, S4a
// `browser.control` / `browser.sensitive`) and the native browser adapter.
//
// This file deliberately imports only Foundation: no CogletSurface / CogletTypes,
// no SwiftUI/AppKit, no SoftmaxBrowser. Arguments, results and events cross as
// deterministic-profile CBOR bytes so Runtime (producer) and the App's
// BrowserBridgeAdapter glue (native executor) share ONE type without either
// importing the other. The mailbox never executes anything and holds no
// confirmation state: it only fences, orders and reports. Every effect still
// goes through `BrowserBridgeAdapter.handle(...)`, which owns the unconditional
// native consent card for `browser.commit`. There is no path here that can
// approve, waive or bypass it.

/// Closed set of failure codes the SDK's `common::error-code` accepts. Anything
/// else (including the adapter's `unsupported`) would make an outcome invalid and
/// kill the whole surface session, so it is normalised BEFORE it reaches the SDK.
public enum BrowserSurfaceFailureCode {
    public static let wire: Set<String> = [
        "invalid_argument", "permission_denied", "not_found", "conflict", "resource_exhausted",
        "deadline_exceeded", "cancelled", "unavailable", "internal"
    ]
    public static func normalized(_ code: String) -> String {
        if wire.contains(code) { return code }
        return code == "unsupported" ? "unavailable" : "internal"
    }
}

public enum BrowserSurfaceResult: Sendable, Equatable {
    /// Deterministic-profile CBOR of the operation's closed output record.
    case succeeded([UInt8])
    case failed(code: String)
    case cancelled
}

/// Synchronous fences the native owner must honour. Delivered outside the
/// mailbox lock, never on the SDK owner while holding a lock, never awaiting.
public enum BrowserSurfaceFence: Sendable, Equatable {
    /// Runtime stop / Kill / disconnect / grant replacement: cancel every in-flight
    /// action, dismiss any native consent card, revoke commit authorisation.
    /// (`BrowserBridgeAdapter.kill(reason: "runtime_kill")`.)
    case stopAll
    /// The coglet's browser task is over (stop, kill, restart, termination,
    /// grant revocation): close non-kept task tabs.
    /// (`BrowserBridgeAdapter.endTask(cogletID:)` after any `stopAll`.)
    case endTask(owner: String, turn: UInt64)
}

public struct BrowserSurfaceReceipt: Sendable {
    public let operation: String
    public let owner: String
    public let id: String
    public let epoch: UInt64
    public let result: BrowserSurfaceResult
}

public struct BrowserSurfaceEvent: Sendable, Equatable {
    public let operation: String
    public let payload: [UInt8]
}

/// The exact, already-narrowed authority the runtime installed. Never widened here.
public struct BrowserSurfaceGrant: Sendable {
    public let owner: String
    public let operations: Set<String>
    public let expires: UInt64
    public init(owner: String, operations: Set<String>, expires: UInt64) {
        self.owner = owner; self.operations = operations; self.expires = expires
    }
}

/// Native scheduler capability. Not Codable and not constructible by guests,
/// extension messages, or callers outside the host mailbox. Object identity,
/// mailbox identity and turn are checked, not a caller-supplied task_id string.
public final class BrowserTaskLifetime: @unchecked Sendable {
    public let taskID: String
    public let schedulerTaskID: String
    public let attempt: UInt64
    fileprivate let turn: UInt64
    fileprivate weak var mailbox: BrowserSurfaceMailbox?
    fileprivate var terminalAccepted = false
    fileprivate var terminalSubmitted = false
    fileprivate var acknowledged = false
    public var isInputCurrent: Bool { mailbox?.isTaskInputCurrent(self) ?? false }
    fileprivate init(taskID: String = UUID().uuidString.lowercased(), schedulerTaskID: String,
                     attempt: UInt64, turn: UInt64, mailbox: BrowserSurfaceMailbox) {
        self.taskID = taskID; self.schedulerTaskID = schedulerTaskID
        self.attempt = attempt; self.turn = turn; self.mailbox = mailbox
    }
}

public enum BrowserTaskCleanupStatus: Sendable, Equatable {
    case rejected, pending, acknowledged
}

/// One admitted action. Opaque identity; query authority with `isCurrent` right
/// before any externally visible step (including after consent returns).
public final class BrowserSurfaceCommand: @unchecked Sendable {
    public let owner: String
    public let id: String
    public let operation: String
    public let epoch: UInt64
    /// Same monotonic microsecond clock as the SDK session.
    public let deadline: UInt64
    /// Deterministic-profile CBOR of the schema-validated args record.
    public let args: [UInt8]
    /// `browser.open` `task_label` only (already schema-bounded to 1..64).
    public let taskLabel: String?
    /// Native-only observation fence, pinned at admission (never guest CBOR).
    public let turnGeneration: UInt64
    public let taskID: String
    fileprivate let identity = UUID()
    fileprivate weak var mailbox: BrowserSurfaceMailbox?

    fileprivate init(owner: String, id: String, operation: String, epoch: UInt64, deadline: UInt64,
                     args: [UInt8], taskLabel: String?, turnGeneration: UInt64, mailbox: BrowserSurfaceMailbox) {
        self.owner = owner; self.id = id; self.operation = operation; self.epoch = epoch
        self.deadline = deadline; self.args = args; self.taskLabel = taskLabel; self.mailbox = mailbox
        self.turnGeneration = turnGeneration
        self.taskID = mailbox.lifetime!.taskID
    }

    /// False after stop/kill/revocation/expiry/deadline, after the person pressed
    /// Stop (control closed for this turn), or once this command has finished.
    /// Pass this to the adapter as its "authorized" gate between consent and the
    /// physical `browser.commit` so a Kill that lands during the card is never
    /// followed by an effect.
    public var isCurrent: Bool { mailbox?.isCurrent(self) ?? false }
}

/// Opaque fixed-read reservation. This never begins or resumes browser control.
public final class BrowserTabsRefresh: @unchecked Sendable {
    public let owner: String
    public let taskID: String
    fileprivate let identity = UUID()
    fileprivate let turn: UInt64
    fileprivate weak var mailbox: BrowserSurfaceMailbox?
    fileprivate init(owner: String, turn: UInt64, mailbox: BrowserSurfaceMailbox) {
        self.owner = owner; self.turn = turn; self.mailbox = mailbox
        self.taskID = mailbox.lifetime!.taskID
    }
    public var isCurrent: Bool { mailbox?.refreshIsCurrent(self) ?? false }
}

/// Thread-safe native entry fence and bounded mailbox. One incarnation per
/// instance; stop is terminal after activation (a successor gets a NEW mailbox,
/// so a stale callback can never touch it). Producer methods are called by the
/// serialized SDK control owner (Runtime); native methods by the App executor.
public final class BrowserSurfaceMailbox: @unchecked Sendable {
    public static let maxPending = 8
    public static let maxEvents = 32
    public static let maxEventPayloadBytes = 4_096
    public static let maxTabsBytes = 256 * 1024
    /// A `browser.tabs` read reflects the extension as of the last native publish.
    public static let tabsMaxAgeMicros: UInt64 = 10_000_000
    public static let eventOperations: Set<String> = ["browser.navigated", "browser.stopped"]
    /// Closed set of browser actions. There is deliberately no eval/script entry.
    public static let actionOperations: Set<String> = [
        "browser.open", "browser.snapshot", "browser.extract", "browser.batch", "browser.screenshot",
        "browser.keep", "browser.close", "browser.commit", "browser.downloads",
        "browser.bookmarks", "browser.history", "browser.cookies", "browser.query", "browser.edit", "browser.kept"
    ]

    private enum Stage { case queued, running, done }
    private struct Row {
        let command: BrowserSurfaceCommand
        let order: UInt64
        let turn: UInt64
        var stage: Stage = .queued
        var result: BrowserSurfaceResult?
        var receiptDelivered = false
        var task: Task<Void, Never>?
    }
    public struct Handlers: Sendable {
        public var wake: @Sendable () -> Void
        public var fence: @Sendable (BrowserSurfaceFence) -> Void
        public init(wake: @escaping @Sendable () -> Void, fence: @escaping @Sendable (BrowserSurfaceFence) -> Void) {
            self.wake = wake; self.fence = fence
        }
    }

    private let lock = NSLock()
    private let clock: @Sendable () -> UInt64
    private var lastClock: UInt64?
    private var active = false, everActive = false, retired = false
    private var incarnation: UInt64?
    private var epoch: UInt64 = 0
    private var grant: BrowserSurfaceGrant?
    private var rows: [UUID: Row] = [:]
    private var sequence: UInt64 = 0
    private var taskOwners: Set<String> = []
    fileprivate var lifetime: BrowserTaskLifetime?
    public let schedulerBound: Bool
    private var endingLifetimes: [String: BrowserTaskLifetime] = [:]
    // A task-end boundary revokes authority synchronously. No new task may
    // begin until native cleanup acknowledges this exact owner's end.
    private var turn: UInt64 = 0
    private var endingOwners: Set<String> = []
    /// Person pressed Stop / extension disconnected: no further browser action in
    /// this turn. Reopened ONLY by the host at the next user turn (`openTurn`),
    /// never by a wire message or the coglet.
    private var controlClosed = false
    private var events: [BrowserSurfaceEvent] = []
    private var tabs: (bytes: [UInt8], at: UInt64)?
    private var refresh: BrowserTabsRefresh?
    private var refreshRequested = false
    private var lastRefreshAttempt: UInt64?
    public static let tabsRefreshRetryMicros: UInt64 = 1_000_000
    private var emission: UUID?
    private var stopNotified = false
    private var handlers: Handlers?
    private let originalOwnerFence: (@Sendable () -> Void)?
    private var originalOwnerFenced = false

    /// Must use the SAME monotonic microsecond clock/epoch as the SDK session.
    public init(schedulerTaskID: String? = nil, attempt: UInt64 = 1,
                originalOwnerFence: (@Sendable () -> Void)? = nil,
                clock: @escaping @Sendable () -> UInt64 = { DispatchTime.now().uptimeNanoseconds / 1_000 }) {
        self.clock = clock
        self.originalOwnerFence = originalOwnerFence
        self.schedulerBound = schedulerTaskID != nil
        lifetime = BrowserTaskLifetime(schedulerTaskID: schedulerTaskID ?? ("local-turn-" + UUID().uuidString.lowercased()),
                                       attempt: attempt, turn: 0, mailbox: self)
    }

    private func sampleLocked() -> UInt64? {
        let now = clock()
        if let lastClock, now < lastClock { _ = fenceLocked(retire: true); return nil }
        lastClock = now
        return now
    }

    // MARK: Native owner (App) API

    /// The finite installed composition binds this at creation, before native
    /// attachment/activation. It must synchronously reap ONLY its original child,
    /// never enqueue work or re-enter this mailbox. Invocation under the private
    /// admission lock prevents another native command crossing the fence.
    private func fenceOriginalOwnerLocked() {
        guard !originalOwnerFenced else { return }
        originalOwnerFenced = true
        originalOwnerFence?()
    }

    public func setHandlers(_ handlers: Handlers?) {
        lock.lock(); self.handlers = handlers; lock.unlock()
    }

    /// Next command to execute, strictly FIFO and strictly one at a time, so a
    /// `browser.commit` consent card can never interleave with another effect.
    /// Re-checks authority at the linearization point; unauthorised queued rows
    /// become terminal failures. `startsTask` is true exactly once per owner and
    /// incarnation: call `adapter.beginTask` (best effort) before executing.
    public func nextRunnable() -> (command: BrowserSurfaceCommand, startsTask: Bool)? {
        lock.lock(); defer { lock.unlock() }
        guard active, let now = sampleLocked(), endingOwners.isEmpty else { return nil }
        if rows.values.contains(where: { $0.stage == .running }) { return nil }
        for row in rows.values.sorted(by: { $0.order < $1.order }) where row.stage == .queued && row.result == nil {
            let id = row.command.identity
            if let verdict = authorityLocked(row.command, now: now) {
                rows[id]?.result = verdict; rows[id]?.stage = .done
                continue
            }
            rows[id]?.stage = .running
            let starts = taskOwners.insert(row.command.taskID).inserted
            return (row.command, starts)
        }
        return nil
    }

    /// Custody for cancellation. A fence that already happened cancels at once.
    public func attach(task: Task<Void, Never>, to command: BrowserSurfaceCommand) {
        lock.lock()
        let fenced = rows[command.identity].map { $0.result != nil || !active || $0.turn != turn } ?? true
        if !fenced { rows[command.identity]?.task = task }
        lock.unlock()
        if fenced { task.cancel() }
    }

    /// Exactly one terminal report per command. An already-recorded fence result
    /// (queued cancellation) wins; an entered effect keeps its actual result.
    public func finish(_ command: BrowserSurfaceCommand, _ result: BrowserSurfaceResult) {
        lock.lock(); defer { lock.unlock() }
        guard var row = rows[command.identity] else { return }
        row.task = nil; row.stage = .done
        if row.turn == turn {
            tabs = nil
            refreshRequested = grant?.operations.contains("browser.tabs") ?? false
        }
        if row.result == nil {
            if case .failed(let code) = result { row.result = .failed(code: BrowserSurfaceFailureCode.normalized(code)) }
            else { row.result = result }
        }
        rows[command.identity] = row.receiptDelivered ? nil : row
    }

    /// Bounded copy of the latest `browser.tabs` result, published by the native
    /// owner after asking the extension. Reads never block on the extension.
    @discardableResult
    public func publishTabs(_ cbor: [UInt8], expectedTurn: UInt64? = nil) -> Bool {
        guard cbor.count <= Self.maxTabsBytes else { return false }
        lock.lock(); defer { lock.unlock() }
        guard active, let now = sampleLocked(), expectedTurn == nil || expectedTurn == turn else { return false }
        tabs = (cbor, now)
        return true
    }

    public var turnGeneration: UInt64 { lock.withLock { turn } }
    /// Native-only issued capability. Never encoded on the guest wire.
    public var taskLifetime: BrowserTaskLifetime { lock.withLock { lifetime! } }

    /// Host-only check for arming a waiting observer. Cleanup after Stop,
    /// retirement or grant expiry may release tabs but cannot retain observers.
    public func allowsObservation(expectedTurn: UInt64) -> Bool {
        lock.withLock {
            guard active, !controlClosed, expectedTurn == turn, let now = sampleLocked(),
                  let grant, grant.expires > now else { return false }
            return true
        }
    }

    private var observationGeneration: UInt64 = 0
    /// A turn may move from execution to waiting and back without a new user
    /// input. Scope rotation must also fence callbacks already copied by native
    /// routing, and discard events queued by the previous custody phase.
    public func rotateObservation() -> UInt64 {
        lock.withLock {
            observationGeneration &+= 1
            events.removeAll { $0.operation == "browser.navigated" }
            return observationGeneration
        }
    }

    /// Adapter event callback. Only `browser.navigated` / `browser.stopped` of a
    /// bounded size from an active incarnation are retained; everything else is
    /// dropped (the extension is not trusted to choose operations). Any
    /// `browser.stopped` closes control for the current turn immediately, before
    /// the next pump, so queued actions cannot start behind the person's Stop.
    public func observe(operation: String, payload: [UInt8], expectedTurn: UInt64? = nil,
                        expectedObservation: UInt64? = nil) {
        guard Self.eventOperations.contains(operation), payload.count <= Self.maxEventPayloadBytes else { return }
        var tasks: [Task<Void, Never>] = []
        lock.lock()
        guard active else { lock.unlock(); return }
        // Check under the same lock that advances the turn. The native relay
        // can have copied a callback just before its handler/scope is replaced.
        // Stop is intentionally global and never depends on a navigation turn.
        if operation == "browser.navigated" {
            guard expectedTurn == turn, !controlClosed, let now = sampleLocked(),
                  expectedObservation == nil || expectedObservation == observationGeneration,
                  let grant, grant.expires > now else { lock.unlock(); return }
        }
        if operation == "browser.stopped" {
            fenceOriginalOwnerLocked()
            controlClosed = true
            tasks = cancelAllLocked()
            events.removeAll { $0.operation == "browser.stopped" }
            events.append(.init(operation: operation, payload: payload))
        } else if events.count < Self.maxEvents {
            events.append(.init(operation: operation, payload: payload))
        }
        if events.count > Self.maxEvents { events.removeFirst(events.count - Self.maxEvents) }
        lock.unlock()
        for task in tasks { task.cancel() }
    }

    // MARK: Runtime (SDK control owner) API

    /// Activate ONLY after the SDK durably installed this exact epoch/grant and
    /// reserved the source incarnation. Never constructs or widens a grant.
    public func activate(incarnation: UInt64, epoch: UInt64, grant: BrowserSurfaceGrant) throws {
        lock.lock(); defer { lock.unlock() }
        guard !everActive, !retired, let now = sampleLocked(), grant.expires > now else { throw BrowserSurfaceMailboxError.unavailable }
        self.incarnation = incarnation; self.epoch = epoch; self.grant = grant
        everActive = true; active = true
        refreshRequested = grant.operations.contains("browser.tabs")
    }

    /// Side-effect-free admission precheck (SDK preflight). No reservation.
    public func admit(owner: String, operation: String) throws {
        lock.lock(); defer { lock.unlock() }
        guard Self.actionOperations.contains(operation) else { throw BrowserSurfaceMailboxError.permissionDenied }
        guard active, let now = sampleLocked(), let grant, grant.expires > now else { throw BrowserSurfaceMailboxError.unavailable }
        guard grant.owner == owner, grant.operations.contains(operation), !controlClosed, lifetime?.terminalAccepted == false else { throw BrowserSurfaceMailboxError.permissionDenied }
        guard rows.count < Self.maxPending else { throw BrowserSurfaceMailboxError.resourceExhausted }
    }

    /// With an expected lifetime, admission and identity/turn validation share
    /// the insertion lock. A retained request can never acquire successor
    /// authority, even when wake synchronously starts execution before return.
    /// Omitting the expectation preserves current-turn admission for SDK callers.
    public func enqueue(owner: String, id: String, operation: String, args: [UInt8], taskLabel: String?,
                        epoch: UInt64, deadline: UInt64, expectedLifetime: BrowserTaskLifetime? = nil) throws {
        let wake: (@Sendable () -> Void)?
        do {
            lock.lock(); defer { lock.unlock() }
            if let expectedLifetime {
                guard active, !controlClosed, expectedLifetime.mailbox === self,
                      lifetime === expectedLifetime, expectedLifetime.turn == turn,
                      !expectedLifetime.terminalAccepted else { throw BrowserSurfaceMailboxError.staleLifetime }
            }
            guard Self.actionOperations.contains(operation) else { throw BrowserSurfaceMailboxError.permissionDenied }
            guard active, let now = sampleLocked(), self.epoch == epoch, let grant, grant.expires > now else { throw BrowserSurfaceMailboxError.unavailable }
            guard grant.owner == owner, grant.operations.contains(operation), !controlClosed, lifetime?.terminalAccepted == false, deadline > now else {
                throw BrowserSurfaceMailboxError.permissionDenied
            }
            guard rows.count < Self.maxPending else { throw BrowserSurfaceMailboxError.resourceExhausted }
            let command = BrowserSurfaceCommand(owner: owner, id: id, operation: operation, epoch: epoch, deadline: deadline,
                                                args: args, taskLabel: taskLabel, turnGeneration: turn, mailbox: self)
            sequence &+= 1
            rows[command.identity] = Row(command: command, order: sequence, turn: turn)
            wake = handlers?.wake
        }
        wake?()
    }

    public func drainReceipts() -> [BrowserSurfaceReceipt] {
        lock.lock(); defer { lock.unlock() }
        var out: [BrowserSurfaceReceipt] = []
        for row in rows.values.sorted(by: { $0.order < $1.order }) where !row.receiptDelivered {
            guard let result = row.result else { continue }
            out.append(.init(operation: row.command.operation, owner: row.command.owner, id: row.command.id, epoch: row.command.epoch, result: result))
            rows[row.command.identity]?.receiptDelivered = true
            // A running (non-cooperative) effect keeps its slot until it reports.
            if row.stage != .running { rows[row.command.identity] = nil }
        }
        return out
    }

    public func drainEvents() -> [BrowserSurfaceEvent] {
        lock.lock(); defer { lock.unlock() }
        guard active else { events = []; return [] }
        if sampleLocked().map({ (grant?.expires ?? 0) <= $0 }) ?? true {
            events.removeAll { $0.operation == "browser.navigated" }
        }
        let out = events; events = []; return out
    }

    /// Latest tabs result, or nil when none/stale: the read then fails
    /// `unavailable` rather than presenting an old list as current.
    public func tabsSnapshot() -> [UInt8]? {
        lock.lock(); defer { lock.unlock() }
        guard active, let now = sampleLocked(), let tabs, now >= tabs.at, now - tabs.at <= Self.tabsMaxAgeMicros else { return nil }
        return tabs.bytes
    }

    /// Runtime read admission. A miss queues one bounded asynchronous fixed read;
    /// the SDK control owner never waits for the extension. Unauthorized callers
    /// cannot read the cache or cause a refresh. Initial activation also primes it.
    public func readTabs(owner: String) throws -> [UInt8]? {
        lock.lock()
        guard let now = sampleLocked(), tabsAuthorityLocked(owner: owner, now: now) else {
            lock.unlock(); throw BrowserSurfaceMailboxError.permissionDenied
        }
        if let tabs, now >= tabs.at, now - tabs.at <= Self.tabsMaxAgeMicros {
            lock.unlock(); return tabs.bytes
        }
        refreshRequested = true
        let wake = handlers?.wake
        lock.unlock(); wake?()
        return nil
    }

    public func nextTabsRefresh() -> BrowserTabsRefresh? {
        lock.lock(); defer { lock.unlock() }
        guard refreshRequested, refresh == nil, let now = sampleLocked(), let grant,
              tabsAuthorityLocked(owner: grant.owner, now: now), endingOwners.isEmpty,
              lastRefreshAttempt == nil || now - lastRefreshAttempt! >= Self.tabsRefreshRetryMicros else { return nil }
        let token = BrowserTabsRefresh(owner: grant.owner, turn: turn, mailbox: self)
        refresh = token; refreshRequested = false; lastRefreshAttempt = now
        return token
    }

    /// Completion and publication share one lock, including owner/grant/turn and
    /// Stop checks. A late callback cannot revive ended or successor state.
    public func finishTabsRefresh(_ token: BrowserTabsRefresh, bytes: [UInt8]?) {
        lock.lock(); defer { lock.unlock() }
        guard refresh === token else { return }
        defer { refresh = nil }
        guard let now = sampleLocked(), token.turn == turn,
              tabsAuthorityLocked(owner: token.owner, now: now),
              let bytes, bytes.count <= Self.maxTabsBytes else { return }
        tabs = (bytes, now)
        refreshRequested = false
    }

    fileprivate func refreshIsCurrent(_ token: BrowserTabsRefresh) -> Bool {
        lock.lock(); defer { lock.unlock() }
        guard refresh === token, token.turn == turn, let now = sampleLocked() else { return false }
        return tabsAuthorityLocked(owner: token.owner, now: now)
    }

    private func tabsAuthorityLocked(owner: String, now: UInt64) -> Bool {
        active && !controlClosed && grant?.owner == owner &&
        (grant?.operations.contains("browser.tabs") ?? false) && (grant?.expires ?? 0) > now
    }

    /// Host-only. Called when a NEW user turn is delivered; reopens browser
    /// control after a Stop. A coglet cannot reach this.
    public func openTurn() {
        if schedulerBound {
            lock.lock()
            controlClosed = true
            let cleanup = endTasksLocked()
            lock.unlock()
            dispatchCleanup(cleanup)
            return
        }
        // A new user turn supersedes any interrupted task. In particular, Stop
        // suspends extension authority; merely reopening this Boolean would let
        // the next action skip the required fresh task.begin.
        endTasks()
        lock.lock(); defer { lock.unlock() }
        if active {
            lifetime = BrowserTaskLifetime(schedulerTaskID: "local-turn-" + UUID().uuidString.lowercased(),
                                           attempt: 1, turn: turn, mailbox: self)
            controlClosed = false
        }
    }

    public var isControlClosed: Bool { lock.lock(); defer { lock.unlock() }; return controlClosed }

    /// SDK owner-local action expiry/stop: fence not-yet-started commands of that
    /// owner and cancel its running one. Does NOT retire the incarnation.
    public func cancelPending(owner: String) {
        var tasks: [Task<Void, Never>] = []
        lock.lock()
        for (id, row) in rows where row.command.owner == owner && row.stage != .done && row.result == nil {
            if row.stage == .queued { rows[id]?.result = .cancelled; rows[id]?.stage = .done }
            else if let task = row.task { tasks.append(task) }
        }
        lock.unlock()
        for task in tasks { task.cancel() }
    }

    /// Host-only explicit task end (the surface protocol carries no turn-end signal):
    /// asks the native owner to close this incarnation's non-kept task tabs while
    /// refusing further effects until a new host turn. Revokes the old turn before cancelling; a late
    /// consent callback cannot dispatch. New work waits for native cleanup.
    public func endTasks() {
        lock.lock()
        let cleanup = endTasksLocked()
        lock.unlock()
        dispatchCleanup(cleanup)
    }

    fileprivate func isTaskInputCurrent(_ token: BrowserTaskLifetime) -> Bool {
        lock.lock(); defer { lock.unlock() }
        return active && !controlClosed && lifetime === token && token.turn == turn && !token.terminalAccepted
    }

    public func admitTaskInput(_ token: BrowserTaskLifetime) throws {
        lock.lock(); defer { lock.unlock() }
        guard active, !controlClosed, lifetime === token, token.turn == turn,
              !token.terminalAccepted else { throw BrowserSurfaceMailboxError.unavailable }
    }

    /// The authenticated in-process terminal-event endpoint. Possession of the
    /// exact issued, nonserializable capability authenticates its native caller;
    /// this is not a remote Factory transport or a guest completion operation.
    /// Replays only read the original acknowledgement and cannot affect a successor.
    public func terminal(_ token: BrowserTaskLifetime) -> BrowserTaskCleanupStatus {
        lock.lock()
        guard token.mailbox === self else { lock.unlock(); return .rejected }
        if token.terminalSubmitted {
            let status: BrowserTaskCleanupStatus = token.acknowledged ? .acknowledged : .pending
            lock.unlock(); return status
        }
        guard active, lifetime === token, token.turn == turn, !token.terminalAccepted else { lock.unlock(); return .rejected }
        token.terminalSubmitted = true
        let cleanup = endTasksLocked()
        let status: BrowserTaskCleanupStatus = token.acknowledged ? .acknowledged : .pending
        lock.unlock()
        dispatchCleanup(cleanup)
        return status
    }

    private typealias Cleanup = (tasks: [Task<Void, Never>], owners: Set<String>, handlers: Handlers?, turn: UInt64)
    private func dispatchCleanup(_ cleanup: Cleanup) {
        for task in cleanup.tasks { task.cancel() }
        for owner in cleanup.owners.sorted() { cleanup.handlers?.fence(.endTask(owner: owner, turn: cleanup.turn)) }
    }
    private func endTasksLocked() -> Cleanup {
        fenceOriginalOwnerLocked()
        let owners = active ? taskOwners : []
        if let lifetime, !lifetime.terminalAccepted {
            lifetime.terminalAccepted = true
            lifetime.acknowledged = owners.isEmpty
            if !owners.isEmpty { endingLifetimes[lifetime.taskID] = lifetime }
        }
        turn &+= 1
        let endedTurn = turn
        events.removeAll { $0.operation == "browser.navigated" }
        let tasks = cancelAllLocked()
        tabs = nil
        refreshRequested = grant?.operations.contains("browser.tabs") ?? false
        taskOwners = []
        endingOwners.formUnion(owners)
        return (tasks, owners, self.handlers, endedTurn)
    }

    /// Native-only acknowledgement after endTask has finished. A retired
    /// mailbox stays retired; acknowledgement never grants authority.
    public func didEndTask(owner: String) {
        lock.lock()
        endingOwners.remove(owner)
        endingLifetimes.removeValue(forKey: owner)?.acknowledged = true
        let wake = active && endingOwners.isEmpty ? handlers?.wake : nil
        lock.unlock()
        wake?()
    }

    /// SDK global stop (Kill, disconnect, grant replacement, runtime stop).
    /// Never waits on native code. Terminal after activation.
    public func stop() { fence(retire: false) }
    /// Product lifecycle: also permanently refuses a not-yet-activated startup.
    public func retire() { fence(retire: true) }

    private func fence(retire shouldRetire: Bool) {
        lock.lock()
        let (tasks, owners, handlers) = fenceLocked(retire: shouldRetire)
        let endedTurn = turn
        let notify = everActive && !stopNotified
        if notify { stopNotified = true }
        lock.unlock()
        for task in tasks { task.cancel() }
        guard notify, let handlers else { return }
        handlers.fence(.stopAll)
        for owner in owners.sorted() { handlers.fence(.endTask(owner: owner, turn: endedTurn)) }
    }

    @discardableResult
    private func fenceLocked(retire shouldRetire: Bool) -> ([Task<Void, Never>], Set<String>, Handlers?) {
        // SDK initialization stops a never-active backend; product retire still fences pending startup.
        if everActive || shouldRetire { fenceOriginalOwnerLocked() }
        active = false; grant = nil; events = []; tabs = nil
        if everActive || shouldRetire { retired = true }
        let tasks = cancelAllLocked()
        let owners = taskOwners; taskOwners = []
        return (tasks, owners, handlers)
    }

    /// Queued rows become cancelled; running rows' tasks are returned for cancel.
    private func cancelAllLocked() -> [Task<Void, Never>] {
        var tasks: [Task<Void, Never>] = []
        for (id, row) in rows where row.stage != .done && row.result == nil {
            if row.stage == .queued { rows[id]?.result = .cancelled; rows[id]?.stage = .done }
            else if let task = row.task { tasks.append(task) }
        }
        return tasks
    }

    // MARK: Liveness / emission fence (mirrors the app surface connection)

    public func isLive(incarnation: UInt64, epoch: UInt64) -> Bool {
        lock.lock(); defer { lock.unlock() }
        guard let now = sampleLocked() else { return false }
        return active && self.incarnation == incarnation && self.epoch == epoch && (grant?.expires ?? 0) > now
    }
    public func enterEmission(incarnation: UInt64, epoch: UInt64) throws -> UUID {
        lock.lock(); defer { lock.unlock() }
        guard let now = sampleLocked(), active, self.incarnation == incarnation, self.epoch == epoch,
              let grant, grant.expires > now, emission == nil else { throw BrowserSurfaceMailboxError.unavailable }
        let permit = UUID(); emission = permit; return permit
    }
    public func finishEmission(_ permit: UUID) {
        lock.lock(); defer { lock.unlock() }
        if emission == permit { emission = nil }
    }

    fileprivate func isCurrent(_ command: BrowserSurfaceCommand) -> Bool {
        lock.lock(); defer { lock.unlock() }
        guard let now = sampleLocked(), let row = rows[command.identity], row.result == nil, row.stage == .running else { return false }
        return authorityLocked(command, now: now) == nil
    }

    /// nil = still authorised, otherwise the terminal result for this command.
    private func authorityLocked(_ command: BrowserSurfaceCommand, now: UInt64) -> BrowserSurfaceResult? {
        guard rows[command.identity]?.turn == turn,
              active, epoch == command.epoch, let grant, grant.owner == command.owner,
              grant.operations.contains(command.operation), grant.expires > now else { return .cancelled }
        if controlClosed || lifetime?.terminalAccepted != false { return .failed(code: "permission_denied") }
        if command.deadline <= now { return .failed(code: "deadline_exceeded") }
        return nil
    }
}

public enum BrowserSurfaceMailboxError: Swift.Error, Equatable, Sendable {
    case unavailable, permissionDenied, resourceExhausted, staleLifetime
    /// SDK-visible failure code.
    public var code: String {
        switch self {
        // Typed native refusal; no new guest wire error code.
        case .unavailable, .staleLifetime: return "unavailable"
        case .permissionDenied: return "permission_denied"
        case .resourceExhausted: return "resource_exhausted"
        }
    }
}
