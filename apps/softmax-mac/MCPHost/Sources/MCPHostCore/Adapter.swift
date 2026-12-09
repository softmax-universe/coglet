import Foundation
import CogletSurface
import CogletTypes

public final class MCPAdapterBackend: SurfaceNativeBackend, @unchecked Sendable {
    public typealias Confirm = @Sendable (MCPConsent, TimeInterval, MCPCancellationToken) throws -> Bool
    private struct Completion: Sendable { let owner: String; let id: String; let epoch: UInt64; let result: NativeSurfaceResult }
    private let lock = NSLock()
    private let queue = DispatchQueue(label: "com.softmax.mcp.calls")
    private let refreshQueue = DispatchQueue(label: "com.softmax.mcp.discovery")
    private let policy: MCPPolicy
    private let servers: [String: any MCPServerBackend]
    private let confirm: Confirm
    private let uptime: @Sendable () -> TimeInterval
    private let authorityClock: (@Sendable () -> UInt64)?
    private var completions: [Completion] = []
    private var changes: [MCPCatalogChange] = []
    // Owned exclusively by reconcile's serialized SurfaceSession control queue.
    // Closing an observation token discards its queued events, so keep custody
    // until the session invalidates it instead of opening/closing per event.
    private var catalogObservations: [String: ExtensionObservationToken] = [:]
    /// Authority of the current generation. `stop` swaps it and revokes the old one;
    /// the token (not a generation compare) is what reaches each effect boundary.
    private var token = MCPCancellationToken()
    private var pending = 0
    private var refreshing = false
    public convenience init(policy: MCPPolicy, servers: [any MCPServerBackend], confirm: @escaping Confirm) throws {
        try self.init(policy: policy, servers: servers, uptime: { ProcessInfo.processInfo.systemUptime }, authorityClock: nil, confirm: confirm)
    }
    /// Use the SAME monotonic origin as SurfaceSession; never translate an old
    /// session sample into a fresh uptime-relative authority window.
    public convenience init(policy: MCPPolicy, servers: [any MCPServerBackend], clock: @escaping @Sendable () -> UInt64, confirm: @escaping Confirm) throws {
        try self.init(policy: policy, servers: servers, uptime: { ProcessInfo.processInfo.systemUptime }, authorityClock: clock, confirm: confirm)
    }
    public init(policy: MCPPolicy, servers: [any MCPServerBackend], uptime: @escaping @Sendable () -> TimeInterval, authorityClock: (@Sendable () -> UInt64)?, confirm: @escaping Confirm) throws {
        guard servers.count <= 64, Set(servers.map(\.id)).count == servers.count else { throw MCPFailure("invalid_argument") }
        self.policy = policy; self.servers = Dictionary(uniqueKeysWithValues: servers.map { ($0.id, $0) }); self.confirm = confirm; self.uptime = uptime
        self.authorityClock = authorityClock
    }
    private func accountsByServer() -> [String: [MCPAccount]] { servers.mapValues { $0.accounts().1 } }
    private func actionParts(_ action: CBORValue) throws -> (String, String, String, String?, String, String?) {
        guard case .text(let op)? = action["capability"], let args = action["args"],
              case .text(let server)? = args["server"], case .text(let tool)? = args["tool"],
              case .text(let json)? = args["args_json"] else { throw MCPFailure("invalid_argument") }
        return (op, server, tool, args["account"]?.string, json, args["summary"]?.string)
    }
    public func preflight(action: CBORValue, now: UInt64) throws {
        do {
            let (op, server, tool, account, json, summary) = try actionParts(action)
            guard let backend = servers[server] else { throw MCPFailure("invalid_argument", "unknown server") }
            // The SDK checks the owner/operation grant before calling preflight.
            // Repeat effect checks here; a bridge grant never implies write.
            _ = try policy.authorize(operation: op, server: server, tool: tool, account: account, accounts: backend.accounts().1,
                                     argsJSON: json, summary: summary, permittedOperations: [op])
            lock.lock(); let full = pending >= 64; lock.unlock()
            if full { throw MCPFailure("resource_exhausted") }
        } catch { throw native(error) }
    }
    public func begin(action: CBORValue, epoch: UInt64, now: UInt64) throws -> NativeSurfaceResult? {
        guard case .unsigned(let deadline)? = action["deadline"] else { throw NativeSurfaceError("invalid_argument") }
        // Legacy direct backend calls have no SDK grant. Production session
        // entry always uses the authoritative overload below and requires clock.
        let start = uptime()
        return try enqueue(action: action, epoch: epoch, now: now, authorityExpires: deadline,
            clock: { [uptime] in now + UInt64(max(0, uptime() - start) * 1_000_000) })
    }
    public func begin(action: CBORValue, epoch: UInt64, now: UInt64, authorityExpires: UInt64) throws -> NativeSurfaceResult? {
        guard let authorityClock else { throw NativeSurfaceError("unavailable", message: "MCP requires the session authority clock") }
        return try enqueue(action: action, epoch: epoch, now: now, authorityExpires: authorityExpires, clock: authorityClock)
    }
    private func enqueue(action: CBORValue, epoch: UInt64, now: UInt64, authorityExpires: UInt64, clock: @escaping @Sendable () -> UInt64) throws -> NativeSurfaceResult? {
        let (op, server, tool, account, json, summary) = try actionParts(action)
        guard let backend = servers[server], case .text(let owner)? = action["coglet"],
              case .text(let id)? = action["id"], case .unsigned(let deadline)? = action["deadline"], deadline > now else {
            throw NativeSurfaceError("invalid_argument")
        }
        let bound = min(deadline, authorityExpires)
        let admittedNow = clock()
        guard bound > admittedNow else { throw NativeSurfaceError("deadline_exceeded") }
        lock.lock(); let captured = token; pending += 1; lock.unlock()
        let started = uptime()
        let remaining = Double(bound - admittedNow) / 1_000_000
        let timed = MCPCancellationToken {
            guard clock() < bound else { throw MCPFailure("deadline_exceeded") }
        }
        queue.async { [self] in
            let result: NativeSurfaceResult
            do {
                let (pin, selected, toolAuthority) = try policy.authorizeCall(operation: op, server: server, tool: tool, account: account,
                    accounts: backend.accounts().1, argsJSON: json, summary: summary, permittedOperations: [op])
                let scope = try MCPLinkedCancellation([captured, timed, toolAuthority])
                defer { scope.close() }
                let authority = scope.token
                if pin.effect == .write {
                    let consent = try policy.consent(pin: pin, account: selected, argsJSON: json, summary: summary!)
                    guard try confirm(consent, remaining, authority) else { throw MCPFailure("permission_denied", "person declined") }
                }
                // Account metadata can change while confirmation is visible. Keep
                // the exact account and tool authority used to obtain consent.
                let (_, currentAccount) = try policy.authorize(operation: op, server: server, tool: tool, account: account,
                    accounts: backend.accounts().1, argsJSON: json, summary: summary, permittedOperations: [op])
                guard selected.map({ Array($0.utf8) }) == currentAccount.map({ Array($0.utf8) }) else {
                    throw MCPFailure("permission_denied", "account selection changed")
                }
                try authority.check()
                let timeout = remaining - (uptime() - started)
                guard timeout > 0 else { throw MCPFailure("deadline_exceeded") }
                let bytes = try backend.call(tool: pin.tool, schemaSHA256: pin.schemaSHA256, account: selected,
                                             argsJSON: json, timeout: timeout, token: authority)
                let clean = try policy.outcome(bytes)
                let object = try JSONSerialization.jsonObject(with: Data(clean.utf8)) as? [String: Any]
                result = .succeeded(.record([("is_error", .boolean(object?["isError"] as? Bool ?? false)), ("result_json", .text(clean))]))
            } catch { result = .failed(native(error)) }
            lock.lock(); defer { lock.unlock() }
            pending -= 1
            if token === captured { completions.append(.init(owner: owner, id: id, epoch: epoch, result: result)) }
        }
        return nil
    }
    private func accountSnapshotJSON() throws -> Any {
        let list: [[String: Any]] = servers.values.sorted { $0.id < $1.id }.map { backend in
            let (status, accounts) = backend.accounts()
            return ["server": backend.id, "kind": backend.kind, "status": status.rawValue,
                    "accounts": accounts.map { ["id": $0.id, "label": $0.label] }]
        }
        return try policy.scrubber.json(["servers": list])
    }
    public func accountSnapshot() throws -> MCPAccountSnapshot {
        let snapshot = try JSONDecoder().decode(MCPAccountSnapshot.self, from: JSONSerialization.data(withJSONObject: accountSnapshotJSON()))
        try snapshot.validate()
        return snapshot
    }
    public func read(operation: String, args: CBORValue, owner: String, now: UInt64) throws -> CBORValue {
        do {
            if operation == "mcp.accounts" {
                return try cbor(accountSnapshotJSON())
            }
            guard operation == "mcp.catalog", case .unsigned(let limit)? = args["limit"] else { throw MCPFailure("invalid_argument") }
            return try cbor(policy.catalog(server: args["server"]?.string, cursor: args["cursor"]?.string, limit: Int(limit), accounts: accountsByServer()))
        } catch { throw native(error) }
    }
    /// Called on the serialized SurfaceSession control queue, never from workers.
    public func reconcile(_ session: SurfaceSession, owner: String) throws {
        lock.lock(); let finished = completions; completions = []; let events = changes; changes = []; lock.unlock()
        for item in finished { try session.complete(owner: item.owner, id: item.id, epoch: item.epoch, result: item.result) }
        for change in events {
            if let current = catalogObservations[owner], !session.extensionObservationIsCurrent(current) {
                catalogObservations[owner] = nil
            }
            if catalogObservations[owner] == nil {
                catalogObservations[owner] = try? session.openExtensionObservationSession(owner: owner, operation: "mcp.catalog_changed", epoch: session.grantEpoch)
            }
            guard let observation = catalogObservations[owner] else { continue }
            _ = try session.publishExtensionObservation(observation, payload: .record([
                ("server", .text(policy.scrubber.text(change.server))), ("revision", .unsigned(change.revision)),
                ("added_reads", .unsigned(UInt64(change.addedReads))), ("added_writes", .unsigned(UInt64(change.addedWrites)))
            ]))
        }
    }
    public func refresh(completion: @escaping @Sendable () -> Void = {}) {
        lock.lock(); guard !refreshing else { lock.unlock(); return }; refreshing = true; let captured = token; lock.unlock()
        refreshQueue.async { [self] in
            defer { lock.lock(); refreshing = false; lock.unlock(); completion() }
            for backend in servers.values {
                if captured.isRevoked { return }
                do {
                    let tools = try backend.discover(timeout: 5, token: captured)
                    let update = try captured.admit { (try policy.refresh(server: backend.id, tools: tools), {}) }
                    update.registration.release()
                    if let event = update.value {
                        lock.lock(); if token === captured && changes.count < 64 { changes.append(event) }; lock.unlock()
                    }
                } catch {
                    // A stopped generation must not wipe the live catalog. Failed
                    // discovery still invalidates live callability while this
                    // generation owns the adapter.
                    if captured.isRevoked || isCancellation(error) { return }
                    if let update = try? captured.admit({ (try policy.refresh(server: backend.id, tools: []), {}) }) {
                        update.registration.release()
                    }
                }
            }
        }
    }
    public func stop(owner: String?) {
        lock.lock(); let old = token; token = MCPCancellationToken(); completions = []; changes = []; lock.unlock()
        // Revocation is atomic with every backend effect boundary (spawn, request
        // write, URLSession resume) and never waits on IO or process reaping.
        old.revoke()
        for backend in servers.values { backend.stop() }
    }
    private func native(_ error: any Swift.Error) -> NativeSurfaceError {
        if let failure = error as? MCPFailure {
            let message = policy.scrubber.text(failure.message)
            // common::error requires a nonempty message; empty MCPFailure text
            // must not turn a routine refusal into a fatal protocol violation.
            return NativeSurfaceError(failure.code, message: message.isEmpty ? failure.code : message)
        }
        if let failure = error as? LocalStdioError {
            let code = failure.code == "timeout" ? "deadline_exceeded" : failure.code == "frame_too_large" ? "resource_exhausted"
                : failure.code == "stopped" ? "cancelled" : "unavailable"
            return NativeSurfaceError(code)
        }
        return NativeSurfaceError("unavailable")
    }
}

private extension CBORValue {
    var string: String? { if case .text(let s) = self { return s }; return nil }
}
private func cbor(_ value: Any) throws -> CBORValue {
    if let string = value as? String { return .text(string) }
    if let map = value as? [String: Any] { return .record(try map.map { ($0.key, try cbor($0.value)) }) }
    if let array = value as? [Any] { return .array(try array.map(cbor)) }
    if let number = value as? NSNumber, number.doubleValue >= 0, number.doubleValue.rounded() == number.doubleValue { return .unsigned(number.uint64Value) }
    throw MCPFailure("invalid_argument")
}
