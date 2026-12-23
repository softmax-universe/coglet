import Foundation
import CogletSurface
import CogletTypes
import class SoftmaxCore.BrowserSurfaceMailbox
import class SoftmaxCore.BrowserTaskLifetime
import struct SoftmaxCore.BrowserSurfaceGrant
import enum SoftmaxCore.BrowserSurfaceResult
import enum SoftmaxCore.BrowserSurfaceFailureCode
import enum SoftmaxCore.BrowserSurfaceMailboxError

/// Serialized SDK control-owner backend for the trusted `browser` catalog.
/// Preflight records nothing and has no effect. `begin` runs only after durable SDK
/// admission and merely copies the already schema-validated action into the native
/// mailbox (returns nil = pending until the native executor reports a receipt).
/// This type never talks to a browser, never evaluates guest code and never
/// touches consent: execution happens in `BrowserBridgeAdapter`, whose person
/// confirmation for `browser.commit` is unconditional.
final class BrowserSurfaceBackend: SurfaceNativeBackend {
    let mailbox: BrowserSurfaceMailbox
    init(mailbox: BrowserSurfaceMailbox) { self.mailbox = mailbox }

    private func owner(_ action: CBORValue) throws -> (owner: String, operation: String) {
        guard case .text(let owner)? = action["coglet"], case .text(let operation)? = action["capability"] else {
            throw NativeSurfaceError("invalid_argument")
        }
        return (owner, operation)
    }
    private static func failure(_ error: any Swift.Error) -> NativeSurfaceError {
        if let native = error as? NativeSurfaceError { return native }
        if let mailbox = error as? BrowserSurfaceMailboxError { return NativeSurfaceError(mailbox.code) }
        return NativeSurfaceError("unavailable")
    }

    func preflight(action: CBORValue, now: UInt64) throws {
        do { let target = try owner(action); try mailbox.admit(owner: target.owner, operation: target.operation) }
        catch { throw Self.failure(error) }
    }
    func begin(action: CBORValue, epoch: UInt64, now: UInt64) throws -> NativeSurfaceResult? {
        try begin(action: action, epoch: epoch, now: now, expectedLifetime: nil)
    }
    /// Trusted-local original request capability, never decoded from action CBOR.
    /// Forward unchanged: reading mailbox.taskLifetime here would retarget work
    /// whose original turn ended while the caller was preparing the action.
    func begin(action: CBORValue, epoch: UInt64, now: UInt64,
               expectedLifetime: BrowserTaskLifetime?) throws -> NativeSurfaceResult? {
        do {
            let target = try owner(action)
            guard case .text(let id)? = action["id"], case .unsigned(let deadline)? = action["deadline"],
                  let args = action["args"] else { throw NativeSurfaceError("invalid_argument") }
            let encoded = try CogletTypes.CBORCodec.encodeProfile(args)
            var label: String?
            if target.operation == "browser.open", case .text(let text)? = args["task_label"] { label = text }
            try mailbox.enqueue(owner: target.owner, id: id, operation: target.operation, args: encoded,
                                taskLabel: label, epoch: epoch, deadline: deadline, expectedLifetime: expectedLifetime)
            return nil
        } catch { throw Self.failure(error) }
    }
    /// `browser.tabs` only. A read never blocks on the extension: it returns the last
    /// copy the native owner published (bounded age) or fails `unavailable`.
    func read(operation: String, args: CBORValue, owner: String, now: UInt64) throws -> CBORValue {
        guard operation == "browser.tabs" else { throw NativeSurfaceError("unavailable") }
        let cached: [UInt8]?
        do { cached = try mailbox.readTabs(owner: owner) } catch { throw Self.failure(error) }
        guard let bytes = cached else { throw NativeSurfaceError("unavailable") }
        do { return try CogletTypes.CBORCodec.decode(rule: "browser-tabs-result", bytes: bytes) } catch { throw NativeSurfaceError("unavailable") }
    }
    func stop(owner: String?) {
        if let owner { mailbox.cancelPending(owner: owner) } else { mailbox.stop() }
    }
    func reconcile(_ session: SurfaceSession) throws {
        for receipt in mailbox.drainReceipts() {
            try session.complete(owner: receipt.owner, id: receipt.id, epoch: receipt.epoch, result: Self.result(receipt.result, operation: receipt.operation))
        }
    }
    // Generated from the same CDDL as the pinned product catalog. Validate before
    // SurfaceSession.complete: malformed adapter output is an operation failure,
    // never a protocol fault that disconnects the whole runtime.
    private static let outputRules = [
        "browser.tabs": "browser-tabs-result", "browser.open": "browser-snapshot-result",
        "browser.snapshot": "browser-snapshot-result", "browser.extract": "browser-extract-result",
        "browser.batch": "browser-batch-result", "browser.screenshot": "browser-screenshot-result",
        "browser.keep": "browser-empty", "browser.close": "browser-empty", "browser.commit": "browser-commit-result",
        "browser.downloads": "browser-downloads-result", "browser.bookmarks": "browser-bookmarks-result",
        "browser.history": "browser-history-result", "browser.cookies": "browser-cookies-result",
        "browser.query": "browser-query-result", "browser.edit": "browser-edit-result",
        "browser.kept": "browser-kept-result"
    ]
    static func result(_ result: BrowserSurfaceResult, operation: String) -> NativeSurfaceResult {
        switch result {
        case .cancelled: return .cancelled
        case .failed(let code): return .failed(NativeSurfaceError(BrowserSurfaceFailureCode.normalized(code)))
        case .succeeded(let bytes):
            // An undecodable or schema-invalid result is an adapter fault.
            guard let rule = outputRules[operation],
                  let value = try? CogletTypes.CBORCodec.decode(rule: rule, bytes: bytes) else { return .failed(NativeSurfaceError("internal")) }
            return .succeeded(value)
        }
    }
}

/// One negotiated browser product stream, confined to the same serialized owner as
/// its SDK session. Construct AFTER speech-token preparation, before MainActor
/// attaches the native executor or exposes any product payload.
final class BrowserSurfaceConnection {
    let incarnation: UInt64
    let epoch: UInt64
    let mailbox: BrowserSurfaceMailbox
    private let custody: UUID
    private let tokens: [String: ExtensionObservationToken]

    init(session: SurfaceSession, mailbox: BrowserSurfaceMailbox, grant: EffectiveSurfaceGrant,
         operations: [SurfaceOperation]) throws {
        self.mailbox = mailbox
        incarnation = try session.reserveSourceIncarnation()
        epoch = session.grantEpoch
        var opened: [String: ExtensionObservationToken] = [:]
        do {
            for operation in operations where operation.direction == .event && operation.name.hasPrefix("browser.") {
                opened[operation.name] = try session.openExtensionObservationSession(owner: grant.coglet,
                    operation: operation.name, epoch: epoch)
            }
            let operationsInGrant = grant.operations.filter { $0.hasPrefix("browser.") }
            try mailbox.activate(incarnation: incarnation, epoch: epoch,
                grant: BrowserSurfaceGrant(owner: grant.coglet, operations: operationsInGrant, expires: grant.expires))
        } catch {
            mailbox.stop()
            for token in opened.values { session.closeExtensionObservationSession(token) }
            throw error
        }
        tokens = opened; custody = session.egressCustody
    }
    func validate(_ session: SurfaceSession) throws {
        guard session.egressCustody == custody, session.grantEpoch == epoch, !session.isKilled,
              mailbox.isLive(incarnation: incarnation, epoch: epoch),
              tokens.values.allSatisfy({ session.extensionObservationIsCurrent($0) }) else {
            mailbox.stop(); throw NativeSurfaceError("unavailable")
        }
    }
    /// The extension is not trusted to shape events: operation and payload are
    /// re-validated here against the closed `browser.navigated` / `browser.stopped`
    /// records and DROPPED (never published, never fatal) if they do not conform or
    /// the operation was not granted. Publication of a nonconforming payload would
    /// otherwise be a protocol error that disconnects the whole surface.
    func publishEvents(_ session: SurfaceSession) throws {
        try validate(session)
        for event in mailbox.drainEvents() {
            guard let token = tokens[event.operation],
                  let payload = try? CogletTypes.CBORCodec.decodeProfile(event.payload),
                  Self.conforms(operation: event.operation, payload) else { continue }
            guard try session.publishExtensionObservation(token, payload: payload) else {
                mailbox.stop(); throw NativeSurfaceError("permission_denied")
            }
            try validate(session)
        }
    }
    /// The permit linearizes emission admission, not completion of the ABI pump.
    func emit<T>(session: SurfaceSession, _ attempt: () throws -> T) throws -> T {
        try validate(session)
        let permit = try mailbox.enterEmission(incarnation: incarnation, epoch: epoch)
        defer { mailbox.finishEmission(permit) }
        let result = try attempt()
        try validate(session)
        return result
    }

    static func conforms(operation: String, _ payload: CBORValue) -> Bool {
        guard case .map(let entries) = payload else { return false }
        func field(_ name: String) -> CBORValue? { entries.first { $0.key.utf8.elementsEqual(name.utf8) }?.value }
        switch operation {
        case "browser.navigated":
            guard entries.count == 3, case .unsigned(_)? = field("tab_id"), case .unsigned(_)? = field("nav_seq"),
                  case .text(let url)? = field("url"), (1...2048).contains(url.utf8.count),
                  url.hasPrefix("http://") || url.hasPrefix("https://") else { return false }
            return true
        case "browser.stopped":
            guard entries.count == 1, case .text(let reason)? = field("reason") else { return false }
            return ["user_toolbar_stop", "extension_disconnected", "browser_closed"].contains(reason)
        default: return false
        }
    }
}
