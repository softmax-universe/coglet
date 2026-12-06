import Foundation
import CogletSurface
import CogletTypes
import class SoftmaxCore.BrowserSurfaceMailbox

/// Serialized SDK clock fence. Expiry/rollback can be discovered INSIDE tick or
/// a save callback's continuation, not only at pump entry. Fence native custody
/// immediately and leave SDK time at its last valid sample, so tick cannot
/// auto-install a survivor grant snapshot/epoch. The enclosing call then closes
/// the original stream; a fenced sample never authorizes output or native work.
private final class InstalledBrowserStreamClock {
    let source: () -> UInt64
    let deadline: UInt64
    let mailbox: BrowserSurfaceMailbox
    var last: UInt64
    private(set) var fenced = false
    init(source: @escaping () -> UInt64, deadline: UInt64,
         mailbox: BrowserSurfaceMailbox, initial: UInt64) {
        self.source = source; self.deadline = deadline
        self.mailbox = mailbox; last = initial
    }
    func now() -> UInt64 {
        guard !fenced else { return last }
        let current = source()
        guard current >= last, current < deadline else {
            fenced = true; mailbox.retire(); return last
        }
        last = current
        return current
    }
}

/// One original, OS-authenticated executor socket, confined to the installed
/// host's serialized control owner. This is NOT enrollment, WorkRouter identity
/// verification, browser-private execution consent or provider-disclosure authority.
/// The installer must supply its actual identity/catalog/grant/store and an
/// already-authenticated .surface02 transport; no defaults manufacture authority.
///
/// All SDK output (including private open snapshots) stays on this socket. The
/// SDK queues bytes: emit guards each flush/wake, NOT each underlying send poll.
/// This class therefore does not implement the contract's final provider writer
/// or qualify browser-private authority. Bytes already accepted by the kernel
/// cannot be recalled. There is no reconnect, transport replacement or raw drain.
final class InstalledBrowserSurfaceStream {
    static let operationNames: Set<String> = ["browser.open", "browser.keep", "browser.stopped"]
    static let maximumFrames = 1_024
    static let framesPerPump = 16

    private let transport: SurfaceSocketTransport
    private let mailbox: BrowserSurfaceMailbox
    private let backend: BrowserSurfaceBackend
    private let session: SurfaceSession
    private let grant: EffectiveSurfaceGrant
    private let operations: [SurfaceOperation]
    private let clock: InstalledBrowserStreamClock
    private let deadline: UInt64
    private let epoch: UInt64
    private let initialCustody: UUID

    private var connection: BrowserSurfaceConnection?
    private var receivedFrames = 0
    private(set) var isClosed = false
    var isReady: Bool { !isClosed && connection != nil }

    /// Ownership of transport transfers even on construction failure. `deadline`
    /// bounds the entire original stream, not a renewable idle timeout. The
    /// mailbox must be fresh and use the SAME monotonic microsecond clock.
    init(transport: SurfaceSocketTransport, identity: String,
         catalog: TrustedExtensionCatalog, grant: EffectiveSurfaceGrant,
         store: any SurfaceLedgerStore, mailbox: BrowserSurfaceMailbox,
         deadline: UInt64, clock: @escaping () -> UInt64) throws {
        self.transport = transport; self.mailbox = mailbox
        // Native command checks run independently of pump wakes. Narrow their
        // grant too, so no queued command survives the original stream lifetime.
        let streamGrant = EffectiveSurfaceGrant(coglet: grant.coglet, operations: grant.operations,
                                               resources: grant.resources, expires: deadline)
        self.grant = streamGrant; self.deadline = deadline
        backend = BrowserSurfaceBackend(mailbox: mailbox)
        do {
            let now = clock()
            guard catalog.contractProfile == .surface02,
                  catalog.pin == BrowserSurfaceProvisioning.catalogPin,
                  grant.operations == Self.operationNames, grant.resources.isEmpty,
                  now < deadline, deadline <= grant.expires else {
                throw NativeSurfaceError("permission_denied")
            }
            operations = catalog.operations.filter { Self.operationNames.contains($0.name) }
            guard Set(operations.map(\.name)) == Self.operationNames else {
                throw NativeSurfaceError("permission_denied")
            }
            let checkedClock = InstalledBrowserStreamClock(source: clock, deadline: deadline,
                mailbox: mailbox, initial: now)
            self.clock = checkedClock
            session = try SurfaceSession(identity: identity, boundCoglets: [grant.coglet],
                operations: operations, store: store, backend: backend,
                contractProfile: .surface02, trustedCatalog: catalog,
                initialGrants: [streamGrant], clock: { checkedClock.now() })
            epoch = session.grantEpoch; initialCustody = session.egressCustody
        } catch {
            mailbox.retire(); transport.close(); throw error
        }
        do { try validate(); try session.start(); try validate() }
        catch { close(); throw error }
    }

    deinit { close() }

    /// Terminal for stop, revoke, owner removal, shutdown and any failure. Fence
    /// native work FIRST, then discard SDK output, then discard socket queues.
    /// The installed owner must call this on lifecycle changes; never rebind it.
    func close() {
        guard !isClosed else { return }
        isClosed = true
        mailbox.retire()
        session.disconnect()
        transport.close()
        connection = nil
    }

    private func validate() throws {
        guard !isClosed else { throw SurfaceFailure.closed }
        let now = clock.now()
        guard !clock.fenced, now < deadline, now < grant.expires,
              session.grantEpoch == epoch, !session.isKilled else {
            throw NativeSurfaceError("unavailable")
        }

        if let connection { try connection.validate(session) }
        else if session.egressCustody != initialCustody { throw NativeSurfaceError("unavailable") }
    }

    private func flush() throws {
        try validate()
        if let connection {
            _ = try connection.emit(session: session) { try transport.flush() }
        } else {
            // Only the public hello can be queued before negotiation/activation.
            _ = try transport.flush()
        }
        try validate()
    }

    private func sendOutput() throws {
        try validate()
        for bytes in session.drain() {
            try validate()
            try transport.enqueue(bytes)
        }
        try flush()
    }

    /// A bounded nonblocking wake; caller schedules subsequent wakes on the SAME
    /// serialized owner. No Task/dispatch callback retains an autonomous writer.
    /// Expiry is checked before SDK tick: no host grant install/renewal occurs.
    /// Any SDK custody/epoch change is terminal, never adopted by this stream.
    func pump() throws {
        do {
            try validate()
            try sendOutput()
            for _ in 0..<Self.framesPerPump {
                try validate()
                guard let bytes = try transport.receive() else { break }
                receivedFrames += 1
                guard receivedFrames <= Self.maximumFrames else { throw SurfaceFailure.exhausted }
                if connection == nil {
                    // The SDK also checks original hello correlation and shape.
                    // Refuse fallback rather than silently advertising a 0.1 subset.
                    let message = try SurfaceWire.decode(bytes, from: .runtime)
                    guard message["type"] == .text("hello_reply"),
                          message["body"]?["selection"]?["version"] == .text("0.2") else {
                        throw NativeSurfaceError("permission_denied")
                    }
                    try session.receive(bytes)
                    try validate()
                    connection = try BrowserSurfaceConnection(session: session, mailbox: mailbox,
                                                              grant: grant, operations: operations)
                } else {
                    let message = try SurfaceWire.decode(bytes, from: .runtime, contractProfile: .surface02)
                    if message["type"] == .text("act"), let action = message["body"]?["action"],
                       try session.retainedAdmittedActions().contains(where: {
                           $0["capability"] == .text("browser.open") &&
                           $0["coglet"] == action["coglet"] && $0["id"] == action["id"]
                       }) {
                        // Generic SDK retries can replay retained private snapshots
                        // before current grants. This bounded stream refuses them,
                        // including after reset/reopen; local dedup/evidence stays.
                        throw NativeSurfaceError("unavailable")
                    }
                    try session.receive(bytes)
                }
                try validate()
                // Receipt bytes are reconciled only while original custody lives.
                try backend.reconcile(session)
                try connection?.publishEvents(session)
                try sendOutput()
            }
            try validate()
            try backend.reconcile(session)
            try connection?.publishEvents(session)
            try validate()
            try session.tick()
            try validate()
            try sendOutput()
        } catch {
            close()
            throw error
        }
    }
}
