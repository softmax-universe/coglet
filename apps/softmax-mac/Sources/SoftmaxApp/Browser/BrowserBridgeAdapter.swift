import Foundation
import ImageIO
import CoreGraphics
import UniformTypeIdentifiers
import CogletTypes
#if canImport(SoftmaxBrowserKit)
import SoftmaxBrowserKit
#endif
#if canImport(SoftmaxScreen)
import SoftmaxScreen
#endif

/// Outbound byte sink to the connected extension (via the authenticated host socket).
public protocol BrowserBridgeTransport: Sendable {
    func send(_ data: Data) throws
    func close()
}

extension BrowserBridgeConnection: BrowserBridgeTransport {}

/// What the person sees on the unconditional consent card.
public struct BrowserConsentRequest: Sendable, Equatable {
    public let summary: String      // coglet-authored; shown as quoted, untrusted text
    public let origin: String       // resolved by the extension from the real tab
    public let target: String       // resolved control description
    public let action: String       // resolved action (click, submit, upload ...)
    public let taskLabel: String?
    public let cogletID: String
    /// One yes covers this kind of reading until the task ends. Never set for `browser.commit`.
    /// `summary` is then the app's own text on what the coglet can do, not the coglet's.
    public var coversTask = false
    /// The script that a yes runs on the page. The card shows all of it (ADR-0073).
    public var script: String?
}

public protocol BrowserConsentPresenting: Sendable {
    /// Returns true ONLY for an explicit per-call approval. Must be cancellable via `cancelAll()`.
    func requestConsent(_ request: BrowserConsentRequest) async -> Bool
    func cancelAll() async
}

/// Site rules and upload roots from Settings. An empty snapshot admits nothing. With
/// `allSites`, Chrome's own site permission, checked by the extension, is the only list.
public struct BrowserPolicySnapshot: Sendable, Equatable {
    /// Native-only revision; never serialized into the extension or guest wire.
    public var revision: UInt64
    public var allSites: Bool
    public var allowedOrigins: [String]
    public var blockedOrigins: [String]
    public var sensitiveOrigins: [String]
    public var uploadRoots: [String]

    public init(allSites: Bool = false, allowedOrigins: [String] = [], blockedOrigins: [String] = [],
                sensitiveOrigins: [String] = [], uploadRoots: [String] = [], revision: UInt64 = 0) {
        self.revision = revision
        self.allSites = allSites
        self.allowedOrigins = allowedOrigins
        self.blockedOrigins = blockedOrigins
        self.sensitiveOrigins = sensitiveOrigins
        self.uploadRoots = uploadRoots
    }

    public func blocks(_ origin: String) -> Bool { blockedOrigins.contains { BrowserOrigin.blocking($0, covers: origin) } }
    public func admits(_ origin: String) -> Bool { !blocks(origin) && (allSites || allowedOrigins.contains(origin)) }
}

/// What one reading card covered.
private enum BrowserReadAnswer {
    case declined
    case approved(BrowserReadScope)
}
private struct BrowserReadScope {
    let allSites: Bool
    let sites: [String]
    let blocked: [String]
    init(_ policy: BrowserPolicySnapshot) {
        allSites = policy.allSites
        blocked = policy.blockedOrigins
        sites = policy.allSites ? [] : policy.allowedOrigins.filter { !policy.blocks($0) }
    }
    var isEmpty: Bool { !allSites && sites.isEmpty }
    /// False when the person has since opened a site that was not on the card.
    func covers(_ now: BrowserReadScope) -> Bool {
        allSites ? Set(blocked).isSubset(of: now.blocked) : !now.allSites && Set(now.sites).isSubset(of: sites)
    }
    private static let everySite = "every site you allowed in Chrome"
    var title: String { allSites ? Self.everySite : sites.count == 1 ? sites[0] : "\(sites.count) allowed sites" }
    var detail: String {
        guard allSites else { return BrowserBridgeAdapter.siteList(sites) }
        return blocked.isEmpty ? Self.everySite : "\(Self.everySite), except \(BrowserBridgeAdapter.siteList(blocked))"
    }
}

/// Serializes the final synchronous transport send with Settings mutation. A snapshot check
/// followed by an unlocked send would leave a policy-revocation TOCTOU window.
public protocol BrowserPolicyAuthority: Sendable {
    func dispatch(ifCurrent snapshot: BrowserPolicySnapshot, _ send: () throws -> Void) throws
}

/// What the person did with the extension's toolbar icon.
public enum BrowserToolbarClick: Sendable { case stop, restart }

public typealias BrowserEventHandler = @Sendable (String, CBORValue) -> Void

/// Synchronous routing only; no native effects/consent or adapter state lives here.
/// A toolbar Stop must not wait behind a native work lane to find its mailbox.
private final class BrowserEventRelay: @unchecked Sendable {
    private let lock = NSLock()
    private var handler: BrowserEventHandler?
    private var scope: String?
    init(_ handler: BrowserEventHandler?) { self.handler = handler; self.scope = try? BrowserRandom.hex(bytes: 16) }
    func set(_ handler: BrowserEventHandler?) -> String? {
        let scope = try? BrowserRandom.hex(bytes: 16)
        return lock.withLock { self.handler = handler; self.scope = scope; return scope }
    }
    func emit(_ operation: String, _ payload: CBORValue, observationScope: String? = nil) {
        let handler = lock.withLock {
            operation == "browser.navigated" && (scope == nil || scope != observationScope) ? nil : self.handler
        }
        handler?(operation, payload)
    }
}

/// Native adapter for `browser.control` / `browser.sensitive` / `browser.history` /
/// `browser.cookies`. It speaks only to the
/// authenticated host connection and never evaluates guest code.
public actor BrowserBridgeAdapter {
    public static let requestTimeoutNs: UInt64 = 30_000_000_000
    /// The extension's file card closes by itself after two minutes, and reading the files takes a while.
    public static let fileCardNs: UInt64 = 140_000_000_000
    public static let maxFrameStoreOwners = 64

    private let policy: @Sendable () -> BrowserPolicySnapshot
    private let policyAuthority: (any BrowserPolicyAuthority)?
    private let consent: any BrowserConsentPresenting
    private let frameStore: PrivateFrameStore
    private let requestTimeoutNs: UInt64
    private let fileCardNs: UInt64
    private nonisolated let eventRelay: BrowserEventRelay
    private let toolbarHandler: (@Sendable (BrowserToolbarClick) -> Void)?

    private var transport: (any BrowserBridgeTransport)?
    private var transportGeneration: UInt64 = 0
    private var killGeneration: UInt64 = 0
    private var pending: [String: CheckedContinuation<BrowserJSON, Swift.Error>] = [:]
    private var pendingOperation: [String: String] = [:]
    private var disabledReasonRequests: Set<String> = []
    private var frames: [String: String] = [:]
    private var commitInFlight = false
    private var activeTasks: [String: String] = [:]
    private var localTaskIDs: [String: String] = [:]
    /// The person's answer to a reading card, by task token and operation. Never outlives its task or a Stop.
    private var readApprovals: [String: [String: BrowserReadAnswer]] = [:]

    public init(
        policy: @escaping @Sendable () -> BrowserPolicySnapshot,
        consent: any BrowserConsentPresenting,
        frameStore: PrivateFrameStore = PrivateFrameStore(),
        requestTimeoutNs: UInt64 = BrowserBridgeAdapter.requestTimeoutNs,
        fileCardNs: UInt64 = BrowserBridgeAdapter.fileCardNs,
        eventHandler: BrowserEventHandler? = nil,
        policyAuthority: (any BrowserPolicyAuthority)? = nil,
        toolbarHandler: (@Sendable (BrowserToolbarClick) -> Void)? = nil
    ) {
        self.toolbarHandler = toolbarHandler
        self.policy = policy
        self.policyAuthority = policyAuthority
        self.consent = consent
        self.frameStore = frameStore
        self.requestTimeoutNs = requestTimeoutNs
        self.fileCardNs = fileCardNs
        self.eventRelay = BrowserEventRelay(eventHandler)
    }

    @discardableResult
    public nonisolated func setEventHandler(_ handler: BrowserEventHandler?) -> String? { eventRelay.set(handler) }

    public var isConnected: Bool { transport != nil }
    // Module-local observation for deterministic replacement-custody tests.
    var connectionGeneration: UInt64 { transportGeneration }

    // MARK: Connection lifecycle

    /// Keeps a live connection while it owns work; otherwise the newest host wins.
    /// A refused candidate returns zero, which is never an attached generation.
    @discardableResult
    public func attach(_ newTransport: any BrowserBridgeTransport,
                       originalOwnerFence: (@Sendable () -> Void)? = nil) async -> UInt64 {
        // Admission and request/task custody share this actor: no gap for a
        // request to start between checking idleness and reserving replacement.
        if transport != nil && (!pending.isEmpty || !activeTasks.isEmpty || commitInFlight) {
            originalOwnerFence?()
            newTransport.close()
            return 0
        }
        // Reserve replacement identity before the first suspension. A second
        // attach may supersede this one while native cleanup is awaiting.
        transportGeneration &+= 1
        let generation = transportGeneration
        let old = transport; transport = nil
        fenceOriginalOwner()
        old?.close()
        let preceding = attachmentCleanup
        if old != nil || preceding != nil {
            let cleanup = Task {
                await preceding?.value
                await self.kill(reason: "extension_disconnected", notifyExtension: false)
            }
            attachmentCleanup = cleanup
            await cleanup.value
        }
        guard generation == transportGeneration else {
            originalOwnerFence?(); newTransport.close()
            return generation
        }
        attachmentCleanup = nil
        self.originalOwnerFence = originalOwnerFence
        transport = newTransport
        return generation
    }

    private var attachmentCleanup: Task<Void, Never>?

    public func transportClosed(generation: UInt64) async {
        guard generation == transportGeneration, transport != nil else { return }
        fenceOriginalOwner()
        transport = nil
        await kill(reason: "extension_disconnected", notifyExtension: false)
    }

    public func receive(_ data: Data, generation: UInt64) async {
        guard generation == transportGeneration else { return }
        let message: BrowserInbound
        do {
            let id = try BrowserJSON.parse(data, maxBytes: BrowserLimits.maxFromBrowserMessageBytes)["id"]?.stringValue
            message = try BrowserEnvelope.decodeInbound(data, disabledReasons: id.map { disabledReasonRequests.contains($0) } ?? false)
        } catch { return }   // drop malformed
        switch message {
        case .response(let id, let result):
            resume(id, .success(result))
        case .failure(let id, let error):
            resume(id, .failure(error))
        case .frame(let id, let dataURL):
            // Pixels are only accepted for an in-flight screenshot, once.
            guard pendingOperation[id] == "browser.screenshot", frames[id] == nil else { return }
            frames[id] = dataURL
        case .event(let operation, let payload, let scope):
            if operation == "browser.stopped", payload["reason"]?.stringValue == "user_toolbar_stop" {
                toolbarHandler?(.stop)
                await kill(reason: "user_toolbar_stop", notifyExtension: false)
            } else if let cbor = Self.cbor(from: payload) {
                eventRelay.emit(operation, cbor, observationScope: scope)
            }
        case .kill(let reason):
            if reason == "user_toolbar_stop" { toolbarHandler?(.stop) }
            await kill(reason: "user_toolbar_stop", notifyExtension: false)
        case .restart:
            toolbarHandler?(.restart)
        }
    }

    /// Kill semantics: cancel every in-flight action, dismiss consent, revoke commit authorization,
    /// tell the extension to stop, emit `browser.stopped`.
    public func kill(reason: String, notifyExtension: Bool = true, emitEvent: Bool = true) async {
        await kill(reason: reason, notifyExtension: notifyExtension, emitEvent: emitEvent, enableTimedOut: false)
    }

    private func kill(reason: String, notifyExtension: Bool, emitEvent: Bool, enableTimedOut: Bool) async {
        fenceOriginalOwner()
        killGeneration &+= 1
        let stopped = killGeneration
        let cancelSetup = extensionSetupCancelled
        // Keep observing explicit Stop/disconnect while the manual timeout notice is visible.
        if !enableTimedOut { extensionSetupCancelled = nil }
        if notifyExtension, let transport, let data = try? BrowserEnvelope.encodeKill(reason: reason) { try? transport.send(data) }
        readApprovals.removeAll()
        failAll(.cancelled)
        frames.removeAll()
        // Internal task cancellation already has a synchronous mailbox fence.
        // It must not masquerade as a person/connection Stop delivered later
        // into a newly opened turn (or a successor mailbox).
        if emitEvent {
            emit("browser.stopped", reason: reason == "user_toolbar_stop" ? "user_toolbar_stop" : (reason == "extension_disconnected" ? "extension_disconnected" : "browser_closed"))
        }
        if !enableTimedOut, let cancelSetup { await cancelSetup(.cancelled) }
        await consent.cancelAll()
        _ = await frameStore.purge(reason: .sessionClosed)
        // A person Stop or disconnect during cleanup wins over the timeout outcome.
        if enableTimedOut, stopped == killGeneration, let cancelSetup { await cancelSetup(.enableTimedOut) }
    }

    // Independent of the replaceable observation relay: native toolbar Stop
    // fences the original child before sends/cancellation/native cleanup.
    private var originalOwnerFence: (@Sendable () -> Void)?
    private func fenceOriginalOwner() {
        let fence = originalOwnerFence; originalOwnerFence = nil
        fence?()
    }

    public func shutdown() async {
        await kill(reason: "runtime_kill")
        transport?.close(); transport = nil
        _ = await frameStore.purge(reason: .sessionClosed)
    }

    // MARK: Task lifecycle (host-only operations)

    public func beginTask(cogletID: String, label: String?, taskID: String? = nil, observationScope: String? = nil,
                          canRestart: Bool = false) async throws {
        let token = taskID ?? UUID().uuidString.lowercased()
        let generation = killGeneration
        // Tokens differ across attempts/incarnations. Failed predecessor cleanup
        // must still block a fresh token (including after a grant owner change).
        for (oldToken, principal) in activeTasks.sorted(by: { $0.key < $1.key }) {
            guard await endTask(cogletID: principal, taskID: oldToken) else {
                throw BrowserBridgeError.unavailable("previous browser task cleanup is incomplete")
            }
        }
        guard generation == killGeneration, !Task.isCancelled else { throw BrowserBridgeError.cancelled }
        if taskID == nil { localTaskIDs[cogletID] = token }
        readApprovals[token] = nil
        activeTasks[token] = cogletID
        var begin = context(cogletID, label, taskID: token, observationScope: observationScope)
        begin.canRestart = canRestart
        _ = try await request("task.begin", args: .object([:]), context: begin)
    }

    /// Begins a task that a later Stop, disconnect or timeout ends for good. Pass the
    /// result to `perform(…unlessStoppedSince:)`, which refuses once any of them happened.
    func beginStoppableTask(cogletID: String, label: String?, taskID: String, canRestart: Bool = false) async throws -> UInt64 {
        let generation = killGeneration
        try await beginTask(cogletID: cogletID, label: label, taskID: taskID, canRestart: canRestart)
        guard generation == killGeneration else { throw BrowserBridgeError.cancelled }
        return generation
    }

    @discardableResult
    public func endTask(cogletID: String, taskID: String? = nil, observationScope: String? = nil) async -> Bool {
        let token = taskID ?? localTaskIDs[cogletID] ?? ""
        readApprovals[token] = nil // Before cleanup, which may fail and be retried.
        guard let principal = activeTasks[token] else { return true }
        do { _ = try await request("task.end", args: .object([:]), context: context(principal, nil, taskID: token, observationScope: observationScope)) }
        catch { return false } // Retain custody until cleanup is acknowledged.
        activeTasks[token] = nil
        if localTaskIDs[principal] == token { localTaskIDs[principal] = nil }
        _ = await frameStore.purgeOwner(principal)
        return true
    }

    // MARK: CBOR control-wire dispatch

    public func handle(_ operation: String, args: CBORValue, cogletID: String, taskLabel: String? = nil, taskID: String? = nil,
                       observationScope: String? = nil,
                       authorized: @escaping @Sendable () -> Bool = { true }) async throws -> CBORValue {
        guard let json = Self.json(from: args) else { throw BrowserBridgeError.invalidArgument("args") }
        let result = try await perform(operation, args: json, cogletID: cogletID, taskLabel: taskLabel, taskID: taskID, observationScope: observationScope, authorized: authorized)
        guard let out = Self.cbor(from: result) else { throw BrowserBridgeError.internalError("result") }
        return out
    }

    // MARK: Operations

    public func perform(_ operation: String, args: BrowserJSON, cogletID: String, taskLabel: String? = nil, taskID: String? = nil,
                        observationScope: String? = nil,
                        authorized: @escaping @Sendable () -> Bool = { true }) async throws -> BrowserJSON {
        guard authorized(), !Task.isCancelled else { throw BrowserBridgeError.cancelled }
        guard !commitInFlight else { throw BrowserBridgeError.conflict("native confirmation is pending") }
        let validated = try BrowserOperationPolicy.validateGuest(operation: operation, args: args)
        let snapshot = policy()
        let context = context(cogletID, taskLabel, snapshot, taskID: taskID, observationScope: observationScope)
        if operation == "browser.open" {
            try checkNavigable(url: validated["url"]?.stringValue ?? "", snapshot)
        }
        switch operation {
        case "browser.commit":
            return try await commit(validated, cogletID: cogletID, taskLabel: taskLabel, snapshot: snapshot, context: context,
                                    authorized: authorized)
        case "browser.history", "browser.cookies":
            return try await read(operation, validated, cogletID: cogletID, taskLabel: taskLabel, snapshot: snapshot,
                                  context: context, authorized: authorized)
        case "browser.screenshot":
            return try await screenshot(validated, cogletID: cogletID, context: context)
        default:
            let result = try await request(operation, args: validated, context: context)
            return try sanitize(operation, result)
        }
    }

    func stopped(since generation: UInt64) -> Bool { generation != killGeneration }

    func perform(_ operation: String, args: BrowserJSON, cogletID: String, taskLabel: String?, taskID: String,
                 unlessStoppedSince generation: UInt64, authorized: @escaping @Sendable () -> Bool) async throws -> BrowserJSON {
        guard generation == killGeneration else { throw BrowserBridgeError.cancelled }
        return try await perform(operation, args: args, cogletID: cogletID, taskLabel: taskLabel, taskID: taskID, authorized: authorized)
    }

    /// Host-only: brings a tab that is already open into the task and returns its page. Either
    /// the tab in front, or with `earlierTasks`, one that those finished tasks left open.
    /// `openedOnly` leaves out the person's own tabs among those.
    func join(earlierTasks: [String]? = nil, tabID: BrowserJSON? = nil, openedOnly: Bool = false,
              cogletID: String, taskLabel: String?, taskID: String,
              unlessStoppedSince generation: UInt64, authorized: @escaping @Sendable () -> Bool) async throws -> BrowserJSON {
        guard generation == killGeneration, authorized(), !Task.isCancelled else { throw BrowserBridgeError.cancelled }
        guard !commitInFlight else { throw BrowserBridgeError.conflict("native confirmation is pending") }
        guard activeTasks[taskID] == cogletID else { throw BrowserBridgeError.unavailable("no browser task is active") }
        let snapshot = policy()
        var args: [String: BrowserJSON] = [:]
        if let earlierTasks { args["tasks"] = .array(earlierTasks.map { .string($0) }) }
        if let tabID { args["tab_id"] = tabID }
        if earlierTasks != nil, openedOnly { args["opened_only"] = .bool(true) }
        let result = try await request(earlierTasks == nil ? "task.join_active" : "task.join_earlier", args: .object(args),
                                       context: context(cogletID, taskLabel, snapshot, taskID: taskID), dispatchPolicy: snapshot)
        // An extension from before this feature joins the tab but returns no page.
        guard result["tab_id"] != nil, let url = result["url"]?.stringValue else { throw BrowserBridgeError.unsupported(Self.cannotJoin) }
        try checkNavigable(url: url, snapshot)
        return try sanitize("browser.snapshot", result)
    }
    static let cannotJoin = "the extension cannot join an open tab"
    static let noScripts = "the extension cannot run scripts"

    /// Host-only operations that need no more than the site rules: the person's own tabs, a
    /// video in a task tab, and saving text. The extension checks the arguments, and leaves out
    /// tabs on sites that Softmax may not use.
    func hostOnly(_ operation: String, args: BrowserJSON, cogletID: String, taskLabel: String?, taskID: String,
                  unlessStoppedSince generation: UInt64, authorized: @escaping @Sendable () -> Bool) async throws -> BrowserJSON {
        guard !BrowserExtensionControl.operations.contains(operation) else { throw BrowserBridgeError.unsupported("native setup only") }
        guard generation == killGeneration, authorized(), !Task.isCancelled else { throw BrowserBridgeError.cancelled }
        guard !commitInFlight else { throw BrowserBridgeError.conflict("native confirmation is pending") }
        guard activeTasks[taskID] == cogletID else { throw BrowserBridgeError.unavailable("no browser task is active") }
        let snapshot = policy()
        let result = try await request(operation, args: args, context: context(cogletID, taskLabel, snapshot, taskID: taskID),
                                       dispatchPolicy: snapshot)
        guard operation == "task.list_tabs" || operation == "task.arrange_tabs" else { return try sanitize(operation, result) }
        guard case .object(var fields) = result, let tabs = fields["tabs"]?.arrayValue else { throw BrowserBridgeError.internalError("tabs") }
        fields["tabs"] = .array(tabs.filter { tab in
            guard let url = tab["url"]?.stringValue else { return false }
            return url == "chrome://newtab/" || (try? checkNavigable(url: url, snapshot)) != nil
        })
        return try sanitize(operation, .object(fields))
    }

    /// Host-only: runs a script on a task tab's page once, after the person saw its code and said
    /// yes (ADR-0073). It is no step of the guest's `browser.commit`, so no coglet can send one there.
    func addScript(_ args: BrowserJSON, cogletID: String, taskLabel: String?, taskID: String,
                   unlessStoppedSince generation: UInt64, authorized: @escaping @Sendable () -> Bool) async throws -> BrowserJSON {
        guard generation == killGeneration, authorized(), !Task.isCancelled else { throw BrowserBridgeError.cancelled }
        guard activeTasks[taskID] == cogletID else { throw BrowserBridgeError.unavailable("no browser task is active") }
        try BrowserOperationPolicy.validateScript(args)
        guard case .object(var fields) = args, let code = fields.removeValue(forKey: "code") else { throw BrowserBridgeError.invalidArgument("code") }
        fields["step"] = .object(["kind": .string("script"), "code": code])
        let snapshot = policy()
        return try await commit(.object(fields), cogletID: cogletID, taskLabel: taskLabel, snapshot: snapshot,
                                context: context(cogletID, taskLabel, snapshot, taskID: taskID), authorized: authorized)
    }

    private func commit(_ args: BrowserJSON, cogletID: String, taskLabel: String?, snapshot: BrowserPolicySnapshot,
                        context: BrowserTaskContext, authorized: @escaping @Sendable () -> Bool) async throws -> BrowserJSON {
        guard !commitInFlight else { throw BrowserBridgeError.resourceExhausted("another confirmation is pending") }
        commitInFlight = true
        defer { commitInFlight = false }
        let generation = killGeneration

        guard let tabID = args["tab_id"], let navSeq = args["nav_seq"], let step = args["step"],
              let summary = args["summary"]?.stringValue else { throw BrowserBridgeError.invalidArgument("commit") }

        if step["kind"]?.stringValue == "upload", let path = step["path"]?.stringValue {
            try checkUploadPath(path, roots: snapshot.uploadRoots)
        }
        // These steps act on their own address, not on the page in the tab.
        let addressField = ["download": "url", "bookmark": "url", "delete_cookies": "origin"][step["kind"]?.stringValue ?? ""]
        let stepURL: String? = addressField.map { step[$0]?.stringValue ?? "" }
        if let stepURL { try checkNavigable(url: stepURL, snapshot) }

        // Phase 1: private prepare — the extension resolves the real target and issues a one-shot nonce.
        let prepared = try await request("browser.prepare_commit",
                                         args: .object(["tab_id": tabID, "nav_seq": navSeq, "step": step]), context: context)
        guard case .object(let fields) = prepared,
              let origin = fields["origin"]?.stringValue, let originCanonical = BrowserOrigin.canonical(url: origin),
              let target = fields["target"]?.stringValue, target.utf8.count <= 256,
              let action = fields["action"]?.stringValue, action.utf8.count <= 128,
              let nonce = fields["nonce"]?.stringValue, (16...128).contains(nonce.utf8.count),
              nonce.utf8.allSatisfy({ ($0 >= 0x30 && $0 <= 0x39) || ($0 >= 0x41 && $0 <= 0x5a) || ($0 >= 0x61 && $0 <= 0x7a) || $0 == 0x2d || $0 == 0x5f }),
              fields["nav_seq"] == navSeq else {
            throw BrowserBridgeError.conflict("target could not be resolved; take a fresh snapshot")
        }
        try checkOriginAllowed(originCanonical, snapshot)
        // The card must name the origin of that address, not of the page.
        if let stepURL, BrowserOrigin.canonical(url: stepURL) != originCanonical {
            throw BrowserBridgeError.conflict("the origin does not match the step")
        }

        // An extension from before scripts prepares any step and refuses it only after the person's yes.
        let isScript = step["kind"]?.stringValue == "script"
        guard !isScript || target.hasPrefix("script of ") else { throw BrowserBridgeError.unsupported(Self.noScripts) }

        // Phase 2: mandatory native consent. No guest field can skip, waive or pre-answer it.
        var card = BrowserConsentRequest(summary: summary, origin: originCanonical, target: target, action: action,
                                         taskLabel: taskLabel, cogletID: cogletID)
        if isScript { card.script = step["code"]?.stringValue }
        let approved = await consent.requestConsent(card)
        guard generation == killGeneration, !Task.isCancelled else { throw BrowserBridgeError.cancelled }
        guard approved else { throw BrowserBridgeError.permissionDenied("the person declined this action") }
        // Kill / grant replacement / Stop during the card must win: never send the nonce.
        guard authorized() else { throw BrowserBridgeError.cancelled }

        // Revalidate after suspension, including upload-root revocation. Revision equality
        // prevents remove/re-add from resurrecting an older consent authorization.
        guard policy() == snapshot else { throw BrowserBridgeError.permissionDenied("browser policy changed during confirmation") }
        try checkOriginAllowed(originCanonical, policy())

        // Phase 3: execute with the host-only authorization nonce. The production authority
        // holds the Settings lock through send, not just this preflight check.
        let result = try await request("browser.commit", args: .object([
            "tab_id": tabID, "nav_seq": navSeq, "step": step, "summary": .string(summary),
            "authorization_nonce": .string(nonce)
        ]), context: context, dispatchPolicy: snapshot)
        let page = try sanitize("browser.commit", result)
        guard card.script != nil else { return page }
        // What a script returned, or its error, is the page's word for all we know.
        guard case .object(var fields) = page, case .bool(let ok)? = result["script"]?["ok"],
              let text = result["script"]?["text"]?.stringValue, text.utf8.count <= 4_096 else {
            throw BrowserBridgeError.internalError("script result")
        }
        fields["script"] = .object(["ok": .bool(ok), "text": .string(text)])
        return .object(fields)
    }

    /// Reading the person's own browser data: a native card once per task and operation.
    private func read(_ operation: String, _ args: BrowserJSON, cogletID: String, taskLabel: String?,
                      snapshot: BrowserPolicySnapshot, context: BrowserTaskContext,
                      authorized: @escaping @Sendable () -> Bool) async throws -> BrowserJSON {
        let token = context.taskID
        guard activeTasks[token] == cogletID else { throw BrowserBridgeError.unavailable("no browser task is active") }
        let scope = BrowserReadScope(snapshot)
        guard !scope.isEmpty else { throw BrowserBridgeError.permissionDenied("no site is allowed") }
        let cookieOrigin = operation == "browser.cookies" ? (args["origin"]?.stringValue ?? "") : nil
        if let cookieOrigin {
            // An exact origin, not a longer address.
            guard BrowserOrigin.canonicalOrigin(cookieOrigin) == cookieOrigin else { throw BrowserBridgeError.permissionDenied("the site is not allowed") }
            try checkOriginAllowed(cookieOrigin, snapshot)
        }
        var covered = false
        switch readApprovals[token]?[operation] {
        case .declined?: throw BrowserBridgeError.permissionDenied("the person declined this for the task")
        // Sites the person allowed after the card were not on it, so ask again.
        case .approved(let card)?: covered = card.covers(scope)
        case nil: break
        }
        if !covered {
            commitInFlight = true
            defer { commitInFlight = false }
            let generation = killGeneration
            // Fails without a card when the person has not turned this on in the extension.
            var probe: [String: BrowserJSON] = ["operation": .string(operation)]
            if let cookieOrigin { probe["origin"] = .string(cookieOrigin) }
            _ = try await request("browser.prepare_read", args: .object(probe), context: context)
            guard authorized(), generation == killGeneration, !Task.isCancelled else { throw BrowserBridgeError.cancelled }
            let approved = await consent.requestConsent(BrowserConsentRequest(
                summary: cookieOrigin == nil ? "search page titles, addresses and visit times"
                    : "see cookie names, expiry times and flags, but never their values,",
                origin: scope.title, target: scope.detail, action: cookieOrigin == nil ? "search your browsing history" : "list your cookies",
                taskLabel: taskLabel, cogletID: cogletID, coversTask: true))
            // A Stop, a new owner or the end of the task during the card must win.
            guard generation == killGeneration, !Task.isCancelled, activeTasks[token] == cogletID else {
                throw BrowserBridgeError.cancelled
            }
            // The answer is for the task. The card can outlast this one request's
            // deadline, so keep the answer even when the request may no longer run.
            readApprovals[token, default: [:]][operation] = approved ? .approved(scope) : .declined
            guard approved else { throw BrowserBridgeError.permissionDenied("the person declined this for the task") }
            guard authorized() else { throw BrowserBridgeError.cancelled }
        }
        let result = try await request(operation, args: args, context: context, dispatchPolicy: snapshot)
        guard var fields = result.objectValue else { throw BrowserBridgeError.internalError("result") }
        // The extension already filters. Drop anything it should not have sent.
        if let cookieOrigin {
            guard let cookies = fields["cookies"]?.arrayValue, let truncated = fields["truncated"] else {
                throw BrowserBridgeError.internalError("result")
            }
            let kept = cookies.compactMap { Self.cookie($0, host: URLComponents(string: cookieOrigin)?.host ?? "") }
            return try sanitize(operation, .object(["cookies": .array(kept), "truncated": truncated]))
        }
        guard let visits = fields["visits"]?.arrayValue else { throw BrowserBridgeError.internalError("result") }
        fields["visits"] = .array(visits.filter { visit in
            guard let url = visit["url"]?.stringValue, let origin = BrowserOrigin.canonical(url: url) else { return false }
            return snapshot.admits(origin) && !url.contains("?") && !url.contains("#")
        })
        return try sanitize(operation, .object(fields))
    }

    /// Copies only the public fields, so a value could not pass even if the extension sent one.
    static func cookie(_ row: BrowserJSON, host: String) -> BrowserJSON? {
        guard let name = row["name"]?.stringValue, BrowserOperationPolicy.isCookieName(name),
              let domain = row["domain"]?.stringValue, !host.isEmpty, domain == host || domain == ".\(host)",
              case .bool(let secure)? = row["secure"], case .bool(let httpOnly)? = row["http_only"] else { return nil }
        var fields: [String: BrowserJSON] = ["name": .string(name), "domain": .string(domain), "secure": .bool(secure), "http_only": .bool(httpOnly)]
        if let expires = row["expires_ms"]?.intValue, expires >= 0 { fields["expires_ms"] = .int(expires) }
        return .object(fields)
    }

    /// The first sites by name, then how many more there are.
    static func siteList(_ sites: [String]) -> String {
        let shown = sites.prefix(5).map { BrowserLimits.truncate($0, maxBytes: 80) }.joined(separator: ", ")
        return sites.count > 5 ? "\(shown) and \(sites.count - 5) more" : shown
    }

    private func screenshot(_ args: BrowserJSON, cogletID: String, context: BrowserTaskContext) async throws -> BrowserJSON {
        let generation = killGeneration
        let (id, result) = try await requestKeepingID("browser.screenshot", args: args, context: context)
        defer { frames[id] = nil; pendingOperation[id] = nil }
        _ = result   // the extension's own result carries no pixels; the frame message does
        guard generation == killGeneration, let dataURL = frames[id] else {
            throw BrowserBridgeError.unavailable("screenshot frame missing")
        }
        let image = try BrowserScreenshotDecoder.decode(dataURL: dataURL)
        let rect = try RectPx(displayID: 0, x: 0, y: 0, width: image.width, height: image.height, scaleMilli: 1_000)
        let handle: StoredFrameHandle
        do {
            handle = try await frameStore.store(imageData: image.data, mime: image.mime, widthPx: image.width,
                                                heightPx: image.height, bounds: rect, ownerID: cogletID)
        } catch { throw BrowserBridgeError.resourceExhausted("screenshot cache rejected frame") }
        guard generation == killGeneration else {
            _ = await frameStore.purgeOwner(cogletID)
            throw BrowserBridgeError.cancelled
        }
        return .object([
            "frame_id": .string(handle.frameID), "sha256": .string(handle.sha256), "mime": .string(handle.mime.rawValue),
            "width_px": .int(Int64(handle.widthPx)), "height_px": .int(Int64(handle.heightPx)),
            "expires_ms": .int(Int64(handle.expiresMs))
        ])
    }

    /// Out-of-band, owner-checked frame access for vision gateways (same contract as screen frames).
    public func dereferenceFrame(frameID: String, ownerID: String) async throws -> DereferencedFrame {
        try await frameStore.dereference(frameID: frameID, ownerID: ownerID)
    }

    /// Host-only (ADR-0063): turns the extension's notes about where the person is looking on
    /// or off, and returns them. A fixed read: it starts no task, undoes no Stop, and a
    /// timeout stops nothing. An older extension answers without them.
    public func attention(_ on: Bool) async throws -> BrowserJSON? {
        var asking = context("softmax.setup", nil)
        asking.attention = on
        let result = try sanitize("browser.tabs", try await request("browser.tabs", args: .object([:]), context: asking))
        return on ? result["attention"] : nil
    }

    public enum ExtensionSetupCancellation: Sendable { case cancelled, enableTimedOut }
    private var extensionSetupCancelled: (@MainActor @Sendable (ExtensionSetupCancellation) -> Void)?
    public func observeExtensionSetupCancellation(_ handler: @escaping @MainActor @Sendable (ExtensionSetupCancellation) -> Void) {
        extensionSetupCancelled = handler
    }

    // Native setup is separate from both guest and paired-router tool dispatch.
    func extensionSetupRequest(_ operation: String, args: BrowserJSON) async throws -> BrowserJSON {
        try await request(operation, args: args, context: BrowserTaskContext(taskID: "softmax.setup"))
    }

    func confirmExtensionEnable() async throws {
        guard !commitInFlight else { throw BrowserBridgeError.conflict("native confirmation is pending") }
        commitInFlight = true
        defer { commitInFlight = false }
        let stopped = killGeneration, connection = transportGeneration, snapshot = policy()
        let enabled = try await extensionStatus()
        guard stopped == killGeneration, connection == transportGeneration, !Task.isCancelled else {
            throw BrowserBridgeError.cancelled
        }
        guard !enabled else { return }
        let approved = await consent.requestConsent(BrowserConsentRequest(
            summary: "Turn Softmax on in the extension. Stopped tasks stay stopped.",
            origin: "Browser extension", target: "Softmax extension switch", action: "turn on the extension",
            taskLabel: nil, cogletID: "softmax.setup"))
        guard stopped == killGeneration, connection == transportGeneration, !Task.isCancelled else {
            throw BrowserBridgeError.cancelled
        }
        guard approved else { throw BrowserBridgeError.permissionDenied("the person declined this action") }
        guard policy() == snapshot else { throw BrowserBridgeError.permissionDenied("browser policy changed during confirmation") }
        let result = try await request("extension.enable", args: .object(["user_gesture": .bool(true)]),
                                       context: BrowserTaskContext(taskID: "softmax.setup"), dispatchPolicy: snapshot)
        guard try BrowserExtensionControl.validateResult(result) else {
            throw BrowserBridgeError.unavailable("extension stayed off")
        }
        guard stopped == killGeneration, connection == transportGeneration else { throw BrowserBridgeError.cancelled }
    }

    // MARK: Policy

    private func context(_ cogletID: String, _ label: String?, _ snapshot: BrowserPolicySnapshot? = nil,
                         taskID: String? = nil, observationScope: String? = nil) -> BrowserTaskContext {
        let snap = snapshot ?? policy()
        if taskID == nil, localTaskIDs[cogletID] == nil { localTaskIDs[cogletID] = UUID().uuidString.lowercased() }
        var asking = BrowserTaskContext(
            taskID: taskID ?? localTaskIDs[cogletID]!,
            taskLabel: label.map { BrowserLimits.truncate($0, maxBytes: 64) },
            allSites: snap.allSites,
            allowedOrigins: Array(snap.allowedOrigins.prefix(BrowserLimits.maxOriginsPerList)),
            blockedOrigins: Array(snap.blockedOrigins.prefix(BrowserLimits.maxOriginsPerList)),
            sensitiveOrigins: Array(snap.sensitiveOrigins.prefix(BrowserLimits.maxOriginsPerList)),
            observationScope: observationScope)
        asking.disabledReasons = true
        return asking
    }

    func checkOriginAllowed(_ origin: String, _ snapshot: BrowserPolicySnapshot) throws {
        guard !snapshot.blocks(origin) else { throw BrowserBridgeError.permissionDenied("origin is blocked") }
        guard snapshot.admits(origin) else { throw BrowserBridgeError.permissionDenied("origin is not on the allowlist") }
    }

    var allowsEverySite: Bool { policy().allSites }

    /// Whether the pictured page is still one that Softmax may use at all (ADR-0081). Sensitive
    /// sites are: the person's rules for them are about actions, not about looking.
    func mayPicture(url: String) -> Bool {
        (try? checkNavigable(url: url, policy())) != nil
    }

    /// True for a site the person could add in Settings: a web address on neither list.
    /// Never when every site is allowed.
    func needsAllowing(url: String) -> Bool {
        guard let origin = BrowserOrigin.canonical(url: url) else { return false }
        let snapshot = policy()
        return !snapshot.admits(origin) && !snapshot.blocks(origin)
    }

    func checkNavigable(url: String, _ snapshot: BrowserPolicySnapshot) throws {
        guard let origin = BrowserOrigin.canonical(url: url) else {
            throw BrowserBridgeError.permissionDenied("only http(s) URLs are allowed")
        }
        try checkOriginAllowed(origin, snapshot)
    }

    /// False when `browser.open` with these arguments would be refused. Needs no connection.
    func mayOpen(_ args: BrowserJSON) -> Bool {
        guard let validated = try? BrowserOperationPolicy.validateGuest(operation: "browser.open", args: args) else { return false }
        return (try? checkNavigable(url: validated["url"]?.stringValue ?? "", policy())) != nil
    }

    func checkUploadPath(_ path: String, roots: [String]) throws {
        guard path.hasPrefix("/"), !path.contains("\0") else { throw BrowserBridgeError.permissionDenied("upload path") }
        let resolved = URL(fileURLWithPath: path).resolvingSymlinksInPath().standardizedFileURL.path
        for root in roots {
            let r = URL(fileURLWithPath: root).resolvingSymlinksInPath().standardizedFileURL.path
            if r != "/" && (resolved == r || resolved.hasPrefix(r + "/")) { return }
        }
        throw BrowserBridgeError.permissionDenied("upload path is outside user-authorized folders")
    }

    private func sanitize(_ operation: String, _ result: BrowserJSON) throws -> BrowserJSON {
        guard case .object(let fields) = result else { throw BrowserBridgeError.internalError("result") }
        if operation == "browser.commit" {
            // Closed outcome: {tab_id, nav_seq, url}.
            guard let tab = fields["tab_id"], let nav = fields["nav_seq"], let url = fields["url"]?.stringValue,
                  BrowserOrigin.canonical(url: url) != nil, url.utf8.count <= BrowserLimits.maxURLBytes else {
                throw BrowserBridgeError.internalError("commit result")
            }
            return .object(["tab_id": tab, "nav_seq": nav, "url": .string(url)])
        }
        guard let size = try? result.serialized().count, size <= BrowserLimits.maxResultBytes else {
            throw BrowserBridgeError.resourceExhausted("result too large")
        }
        return result
    }

    // MARK: Request plumbing

    private func request(_ operation: String, args: BrowserJSON, context: BrowserTaskContext, dispatchPolicy: BrowserPolicySnapshot? = nil) async throws -> BrowserJSON {
        try await requestKeepingID(operation, args: args, context: context, dispatchPolicy: dispatchPolicy).1
    }

    private func requestKeepingID(_ operation: String, args: BrowserJSON, context: BrowserTaskContext, dispatchPolicy: BrowserPolicySnapshot? = nil) async throws -> (String, BrowserJSON) {
        guard let transport else { throw BrowserBridgeError.unavailable("browser extension is not connected") }
        let id = try BrowserRandom.hex(bytes: 16)
        let data = try BrowserEnvelope.encodeRequest(id: id, operation: operation, args: args, context: context)
        // Fixed-read refreshes share the native execution lane with effects.
        // Never hold physical control behind a 30-second cache request.
        let timeout: UInt64
        switch operation {
<<<<<<< a513671b41866057b191a5fbb8dcaaa331762a8e
        case "browser.tabs": timeout = min(requestTimeoutNs, 500_000_000)
        // The answer waits for this picture, so it gives up early (ADR-0081).
        case "task.look": timeout = min(requestTimeoutNs, 3_000_000_000)
=======
        case "browser.tabs", "extension.status": timeout = min(requestTimeoutNs, 500_000_000)
>>>>>>> 807839282206ca75f4e2485a7f2158cdbedb8db0
        // The person looks for a file while this waits (ADR-0075).
        case "task.attach_file": timeout = requestTimeoutNs + fileCardNs
        default: timeout = requestTimeoutNs
        }
        let result: BrowserJSON = try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<BrowserJSON, Swift.Error>) in
                pending[id] = continuation
                pendingOperation[id] = operation
                if context.disabledReasons { disabledReasonRequests.insert(id) }
                if Task.isCancelled { resume(id, .failure(.cancelled)); return }
                do {
                    if let dispatchPolicy, let policyAuthority {
                        try policyAuthority.dispatch(ifCurrent: dispatchPolicy) { try transport.send(data) }
                    } else {
                        if let dispatchPolicy, policy() != dispatchPolicy {
                            throw BrowserBridgeError.permissionDenied("browser policy changed during confirmation")
                        }
                        try transport.send(data)
                    }
                } catch let error as BrowserBridgeError {
                    resume(id, .failure(error)); return
                } catch { resume(id, .failure(.unavailable("send failed"))); return }
                Task { [weak self] in
                    try? await Task.sleep(nanoseconds: timeout)
                    await self?.timeoutRequest(id)
                }
                if operation == "task.attach_file", let dispatchPolicy {
                    Task { [weak self] in await self?.endRequest(id, unlessPolicyStays: dispatchPolicy) }
                }
            }
        } onCancel: {
            Task { [weak self] in await self?.cancelRequest(id) }
        }
        return (id, result)
    }

    private func timeoutRequest(_ id: String) async {
        guard pending[id] != nil else { return }
<<<<<<< a513671b41866057b191a5fbb8dcaaa331762a8e
        if pendingOperation[id] == "browser.tabs" || pendingOperation[id] == "task.look" {
=======
        if pendingOperation[id] == "browser.tabs" || pendingOperation[id] == "extension.status" {
>>>>>>> 807839282206ca75f4e2485a7f2158cdbedb8db0
            // An optional, fixed read has no physical effects to revoke. Its
            // failure must not stop an otherwise live task.
            resume(id, .failure(.deadlineExceeded))
            return
        }
        let cleanup = pendingOperation[id] == "task.end"
        let enableTimedOut = pendingOperation[id] == "extension.enable"
        // Revoke subsequent steps before reporting timeout. An already dispatched effect
        // cannot be undone; cancellation is not a rollback guarantee.
        if let transport, let data = try? BrowserEnvelope.encodeKill(reason: "runtime_kill") { try? transport.send(data) }
        resume(id, .failure(.deadlineExceeded))
        await kill(reason: "runtime_kill", notifyExtension: true, emitEvent: !cleanup, enableTimedOut: enableTimedOut)
    }
    /// The file card stays open for minutes. A site that the person blocks meanwhile gets no file.
    private func endRequest(_ id: String, unlessPolicyStays snapshot: BrowserPolicySnapshot) async {
        while pending[id] != nil {
            guard policy() == snapshot else { return await kill(reason: "runtime_kill") }
            try? await Task.sleep(nanoseconds: 200_000_000)
        }
    }
    private func cancelRequest(_ id: String) async {
        guard pending[id] != nil else { return }
        if pendingOperation[id] == "browser.tabs" || pendingOperation[id] == "extension.status" {
            resume(id, .failure(.cancelled))
            return
        }
        await kill(reason: "runtime_kill", emitEvent: false)
    }

    private func resume(_ id: String, _ result: Result<BrowserJSON, BrowserBridgeError>) {
        guard let continuation = pending.removeValue(forKey: id) else { return }
        disabledReasonRequests.remove(id)
        // Keep pendingOperation/frames for screenshot handling until the caller's defer runs.
        var failed = false
        if case .failure = result { failed = true; frames[id] = nil }
        if failed || pendingOperation[id] != "browser.screenshot" { pendingOperation[id] = nil }
        continuation.resume(with: result.mapError { $0 as Swift.Error })
    }

    private func failAll(_ error: BrowserBridgeError) {
        for id in Array(pending.keys) { resume(id, .failure(error)) }
    }

    private func emit(_ operation: String, reason: String) {
        eventRelay.emit(operation, .map([CBORMapEntry("reason", .text(reason))]))
    }

    // MARK: JSON <-> CBOR

    static func json(from value: CBORValue) -> BrowserJSON? {
        switch value {
        case .unsigned(let v): return v <= UInt64(Int64.max) ? .int(Int64(v)) : nil
        case .negative(let v): return .int(v)
        case .text(let s): return .string(s)
        case .boolean(let b): return .bool(b)
        case .null: return .null
        case .array(let items):
            var out: [BrowserJSON] = []
            for item in items { guard let j = json(from: item) else { return nil }; out.append(j) }
            return .array(out)
        case .map(let entries):
            var out: [String: BrowserJSON] = [:]
            for entry in entries {
                guard out[entry.key] == nil, let j = json(from: entry.value) else { return nil }
                out[entry.key] = j
            }
            return .object(out)
        }
    }

    static func cbor(from value: BrowserJSON) -> CBORValue? {
        switch value {
        case .null: return .null
        case .bool(let b): return .boolean(b)
        case .int(let v): return v >= 0 ? .unsigned(UInt64(v)) : .negative(v)
        case .string(let s): return .text(s)
        case .array(let items):
            var out: [CBORValue] = []
            for item in items { guard let c = cbor(from: item) else { return nil }; out.append(c) }
            return .array(out)
        case .object(let fields):
            var out: [CBORMapEntry] = []
            for key in fields.keys.sorted() {
                guard let c = cbor(from: fields[key]!) else { return nil }
                out.append(CBORMapEntry(key, c))
            }
            return .map(out)
        }
    }
}

// MARK: - Screenshot decoding (host-private cache input)

public struct DecodedScreenshot: Sendable {
    public let data: Data
    public let mime: ScreenImageMime
    public let width: UInt64
    public let height: UInt64
}

public enum BrowserScreenshotDecoder {
    /// Accepts `data:image/(jpeg|png);base64,...`, verifies magic bytes match the declared type,
    /// decodes through ImageIO, and downscales to the private cache's 2560 px edge cap.
    public static func decode(dataURL: String) throws -> DecodedScreenshot {
        let mime: ScreenImageMime
        let prefix: String
        if dataURL.hasPrefix("data:image/jpeg;base64,") { mime = .jpeg; prefix = "data:image/jpeg;base64," }
        else if dataURL.hasPrefix("data:image/png;base64,") { mime = .png; prefix = "data:image/png;base64," }
        else { throw BrowserBridgeError.invalidArgument("screenshot must be a jpeg or png data URL") }
        guard dataURL.utf8.count <= BrowserLimits.maxScreenshotBytes * 2,
              let raw = Data(base64Encoded: String(dataURL.dropFirst(prefix.count))),
              raw.count <= BrowserLimits.maxScreenshotBytes, raw.count > 8 else {
            throw BrowserBridgeError.resourceExhausted("screenshot too large or malformed")
        }
        let isJPEG = raw.starts(with: [0xff, 0xd8, 0xff]), isPNG = raw.starts(with: [0x89, 0x50, 0x4e, 0x47])
        guard (mime == .jpeg && isJPEG) || (mime == .png && isPNG) else {
            throw BrowserBridgeError.invalidArgument("screenshot content does not match its type")
        }
        guard let source = CGImageSourceCreateWithData(raw as CFData, nil),
              let properties = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
              let w = (properties[kCGImagePropertyPixelWidth] as? NSNumber)?.uint64Value,
              let h = (properties[kCGImagePropertyPixelHeight] as? NSNumber)?.uint64Value,
              (1...8_192).contains(w), (1...8_192).contains(h) else {
            throw BrowserBridgeError.invalidArgument("screenshot is not a decodable image")
        }
        let cap = PrivateFrameStore.maxEdgePxCap
        if w <= cap && h <= cap { return DecodedScreenshot(data: raw, mime: mime, width: w, height: h) }
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: Int(cap)
        ]
        guard let thumb = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary) else {
            throw BrowserBridgeError.internalError("screenshot downscale failed")
        }
        let out = NSMutableData()
        guard let dest = CGImageDestinationCreateWithData(out, UTType.jpeg.identifier as CFString, 1, nil) else {
            throw BrowserBridgeError.internalError("screenshot encode failed")
        }
        CGImageDestinationAddImage(dest, thumb, [kCGImageDestinationLossyCompressionQuality: 0.85] as CFDictionary)
        guard CGImageDestinationFinalize(dest) else { throw BrowserBridgeError.internalError("screenshot encode failed") }
        return DecodedScreenshot(data: out as Data, mime: .jpeg, width: UInt64(thumb.width), height: UInt64(thumb.height))
    }
}
