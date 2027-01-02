import Foundation
import Darwin
import SoftmaxCore

/// Lock-guarded plugin tool catalog written on the main actor and read by the registration lane.
final class AgentToolSnapshot: @unchecked Sendable {
    private let lock = NSLock()
    private var tools: [[String: Any]] = []
    func store(_ value: [[String: Any]]) { lock.lock(); tools = value; lock.unlock() }
    func load() -> [[String: Any]] { lock.lock(); defer { lock.unlock() }; return tools }
}

/// Browser and unknown calls run one at a time in the order they came, and so do calls that change
/// the screen, on a lane of their own. Everything else runs beside them. A `cancel` frame cancels the
/// calls of its turn. Shutdown wakes blocked reads and writes; each reconnect registers anew.
final class ComputerDomainBridge: @unchecked Sendable {
    /// Wire objects are plain JSON values built and consumed on one lane at a time.
    struct Payload: @unchecked Sendable { let value: [String: Any] }
    /// Plugin tool catalog entries (plain JSON values) handed to the registration lane.
    struct Payloads: @unchecked Sendable { let value: [[String: Any]] }
    typealias Handler = @MainActor @Sendable (Payload) async -> Payload
    private struct Call: Sendable { let id: String; let request: Payload }
    /// Which calls have to wait for each other.
    enum Lane: Hashable, Sendable {
        case ordered, gui, concurrent
        private static let concurrentPrefixes = ["shell.", "fs.", "screen.", "applescript.", "files.", "web.",
            "media.", "reminders.", "calendar.", "system.", "music.", "slack.", "github.", "gmail.", "google", "clipboard."]
        private static let concurrentTools: Set<String> = ["context.now", "overlay.clear", "macos.ax_tree",
            "macos.ax_query", "macos.spotlight", "apps.list", "window.list"]
        private static let guiPrefixes = ["macos.", "overlay.", "display.", "apps.", "window.", "screen_share."]
        /// An unknown capability stays in order.
        init(_ capability: String) {
            if Self.concurrentTools.contains(capability)
                || Self.concurrentPrefixes.contains(where: { capability.hasPrefix($0) }) { self = .concurrent }
            else if Self.guiPrefixes.contains(where: { capability.hasPrefix($0) }) { self = .gui }
            else { self = .ordered }
        }
    }
    /// The calls of one connection that have not finished.
    private final class InFlight: @unchecked Sendable {
        private let lock = NSLock()
        private var calls: [UUID: (turn: String?, task: Task<Void, Never>)] = [:]
        private var tails: [Lane: Task<Void, Never>] = [:]
        /// False when too many calls are waiting. A call cancelled while it waits never starts.
        func start(turn: String?, lane: Lane, _ work: @escaping @Sendable () async -> Void) -> Bool {
            lock.withLock {
                guard calls.count < ComputerDomainBridge.maximumWaitingCalls else { return false }
                let key = UUID()
                let previous = lane == .concurrent ? nil : tails[lane]
                let task = Task {
                    await previous?.value
                    if !Task.isCancelled { await work() }
                    self.finished(key)
                }
                calls[key] = (turn, task)
                if lane != .concurrent { tails[lane] = task }
                return true
            }
        }
        private func finished(_ key: UUID) { lock.withLock { calls[key] = nil } }
        func cancel(turn: String) {
            lock.withLock { calls.values.filter { $0.turn == turn }.forEach { $0.task.cancel() } }
        }
        /// Cancels every call and hands them back, to be waited for.
        func cancelAll() -> [Task<Void, Never>] {
            lock.withLock {
                let tasks = calls.values.map(\.task)
                tasks.forEach { $0.cancel() }
                return tasks
            }
        }
    }
    /// Set once a connection is over, so that a call still waiting for it never starts.
    private final class Ended: @unchecked Sendable {
        private let lock = NSLock()
        private var ended = false
        func end(_ fd: Int32) {
            lock.lock(); defer { lock.unlock() }
            guard !ended else { return }
            ended = true
            shutdown(fd, SHUT_RDWR)
        }
        var isSet: Bool { lock.lock(); defer { lock.unlock() }; return ended }
    }
    private static let maximumWaitingCalls = 64
    /// Registration and the blocking reads.
    private let socketQueue = DispatchQueue(label: "com.softmax.app.computer-domain.socket")
    /// Results, one whole frame at a time, while the next read is blocked.
    private let writeQueue = DispatchQueue(label: "com.softmax.app.computer-domain.write")
    private let lock = NSLock()
    private var descriptor: Int32 = -1
    private var pendingUIEvents = 0
    /// Set once the hub acknowledged `descriptor`; no observation is written before that.
    private var acknowledged = false
    private let writeEvent: @Sendable (Payload, Int32) throws -> Void
    private var epoch: UInt64 = 0
    private var activeTarget: (rootPath: String, device: String)?
    private var worker: Task<Void, Never>?
    private let handler: Handler
    private let currentTurn: @MainActor @Sendable () -> String?
    private let registrationTimeout: TimeInterval
    /// Extra catalog entries (enabled plugin tools), read at every registration. Not part of the frozen surface catalog.
    private let pluginCatalog: @Sendable () -> Payloads
    /// Whether the router's coglets do whole Chrome tasks, read at every registration.
    private let wholeBrowserTasks: @Sendable () -> Bool
    private var registeredPluginTools: [String] = []
    @MainActor var onRegistrationChanged: (@MainActor @Sendable (Bool) -> Void)?
    init(registrationTimeout: TimeInterval = 2,
         pluginCatalog: @escaping @Sendable () -> Payloads = { Payloads(value: []) },
         wholeBrowserTasks: @escaping @Sendable () -> Bool = { true },
         currentTurn: @escaping @MainActor @Sendable () -> String? = { nil },
         writeEvent: @escaping @Sendable (Payload, Int32) throws -> Void = {
             try ComputerDomainBridge.write($0.value, fd: $1, nonblocking: true)
         },
         handler: @escaping Handler) {
        self.writeEvent = writeEvent
        self.registrationTimeout = registrationTimeout
        self.pluginCatalog = pluginCatalog
        self.wholeBrowserTasks = wholeBrowserTasks
        self.handler = handler
        self.currentTurn = currentTurn
    }

    /// Plugin tool names offered in the current registration (empty until registered).
    var offeredPluginTools: [String] { lock.lock(); defer { lock.unlock() }; return registeredPluginTools }

    /// Re-registers so the hub sees the current plugin tool set. The hub keeps one peer per
    /// domain, so this reconnects the session (`stop` then `start`); a no-op when not started.
    @MainActor
    func refreshCatalog() {
        lock.lock(); let target = activeTarget; lock.unlock()
        guard let target else { return }
        stop()
        start(root: URL(fileURLWithPath: target.rootPath, isDirectory: true), device: target.device)
    }

    @MainActor
    func start(root: URL, device: String) {
        let root = root.standardizedFileURL
        lock.lock()
        let sameTarget = activeTarget?.rootPath == root.path && activeTarget?.device == device
        lock.unlock()
        guard !sameTarget else { return }
        stop()
        lock.lock()
        activeTarget = (root.path, device)
        let ticket = epoch
        worker = Task.detached { [weak self] in
            var delay: UInt64 = 150_000_000
            while !Task.isCancelled {
                guard let self, self.current(ticket) else { return }
                do {
                    if try await self.session(root: root, device: device, ticket: ticket) {
                        delay = 150_000_000
                    }
                } catch { }
                await self.publishRegistration(false, ticket: ticket)
                do { try await Task.sleep(nanoseconds: delay) } catch { return }
                delay = min(5_000_000_000, delay * 2)
            }
        }
        lock.unlock()
    }
    @MainActor
    func stop() {
        lock.lock()
        epoch &+= 1
        activeTarget = nil
        // Shutdown while holding the descriptor lock: session cleanup must not
        // close/reuse this fd before shutdown has woken its blocked read.
        if descriptor >= 0 { shutdown(descriptor, SHUT_RDWR) }
        descriptor = -1
        acknowledged = false
        worker?.cancel(); worker = nil
        lock.unlock()
        onRegistrationChanged?(false)
    }
    /// Best-effort bounded observations on the existing authenticated domain connection.
    /// Never reconnects or replays an interaction into a new session. A write that fails may
    /// have left part of a frame behind, so it ends that session and the worker reconnects.
    func sendUIEvent(surface: SurfaceID, event: DisplayUIEvent) {
        lock.lock()
        guard descriptor >= 0, acknowledged, pendingUIEvents < 32 else { lock.unlock(); return }
        let fd = dup(descriptor), ticket = epoch
        guard fd >= 0 else { lock.unlock(); return }
        pendingUIEvents += 1
        lock.unlock()
        let payload = Payload(value: ["kind": "proactive", "event": ["type": "display.ui_interaction",
            "payload": ["kind": "display.ui_interaction", "surface_id": surface.uuidString,
                        "event": event.name, "value": event.payload.object]]])
        writeQueue.async { [self] in
            defer {
                close(fd)
                lock.lock(); pendingUIEvents -= 1; lock.unlock()
            }
            guard current(ticket) else { return }
            // Shut down before the next queued frame can follow a partial one.
            do { try writeEvent(payload, fd) } catch { _ = shutdown(fd, SHUT_RDWR) }
        }
    }

    private func current(_ ticket: UInt64) -> Bool { lock.lock(); defer { lock.unlock() }; return epoch == ticket }
    @MainActor
    private func publishRegistration(_ registered: Bool, ticket: UInt64) {
        // Check on the delivery actor, not before enqueueing a callback. An old
        // session's queued disconnect must never overwrite its replacement.
        guard current(ticket) else { return }
        onRegistrationChanged?(registered)
    }
    private func closeSession(_ fd: Int32, ticket: UInt64) {
        lock.lock(); defer { lock.unlock() }
        if epoch == ticket { descriptor = -1; acknowledged = false }
        close(fd)
    }
    private func install(_ fd: Int32, ticket: UInt64) -> Bool {
        lock.lock(); defer { lock.unlock() }
        guard epoch == ticket else { return false }
        descriptor = fd; return true
    }
    private func run<T: Sendable>(on queue: DispatchQueue, ticket: UInt64,
                                  _ work: @escaping @Sendable () throws -> T) async throws -> T {
        try await withCheckedThrowingContinuation { continuation in
            queue.async {
                guard self.current(ticket) else {
                    continuation.resume(throwing: CancellationError())
                    return
                }
                continuation.resume(with: Result { try work() })
            }
        }
    }
    /// Connects to the hub's private `domains.sock`, only if the folder and socket are this user's own.
    static func connect(_ fd: Int32, root: URL) throws {
        var info = stat()
        guard lstat(root.path, &info) == 0, info.st_uid == geteuid(), info.st_mode & S_IFMT == S_IFDIR,
              info.st_mode & 0o777 == 0o700 else { throw WireError.invalid }
        let path = root.appendingPathComponent("domains.sock").path
        guard path.utf8.count < 104 else { throw WireError.invalid }
        var socketInfo = stat()
        guard lstat(path, &socketInfo) == 0, socketInfo.st_uid == geteuid(), socketInfo.st_mode & S_IFMT == S_IFSOCK else { throw WireError.invalid }
        var noSignal: Int32 = 1
        setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &noSignal, socklen_t(MemoryLayout<Int32>.size))
        var timeout = timeval(tv_sec: 20, tv_usec: 0)
        setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &timeout, socklen_t(MemoryLayout<timeval>.size))
        var address = sockaddr_un(); address.sun_family = sa_family_t(AF_UNIX)
        address.sun_len = UInt8(MemoryLayout<sockaddr_un>.size)
        withUnsafeMutableBytes(of: &address.sun_path) { buffer in
            buffer.initializeMemory(as: UInt8.self, repeating: 0)
            _ = path.utf8.withContiguousStorageIfAvailable { buffer.copyBytes(from: $0) }
        }
        let connected = withUnsafePointer(to: &address) { pointer in
            pointer.withMemoryRebound(to: sockaddr.self, capacity: 1) { Darwin.connect(fd, $0, socklen_t(MemoryLayout<sockaddr_un>.size)) }
        }
        guard connected == 0 else { throw WireError.invalid }
    }
    private func register(fd: Int32, root: URL, device: String, ticket: UInt64) throws {
        guard install(fd, ticket: ticket) else { throw WireError.invalid }
        try Self.connect(fd, root: root)
        guard current(ticket) else { throw WireError.invalid }
        let plugin = Self.admissiblePluginTools(pluginCatalog().value)
        try Self.write(["kind": "register", "domain": "computer", "device": device,
                        "match_rules": [],
                        "catalog": Self.catalog + BrowserTurnTools.catalog(wholeTasks: wholeBrowserTasks()) + plugin], fd: fd)
        lock.lock(); registeredPluginTools = plugin.compactMap { $0["name"] as? String }; lock.unlock()
        let ack = try Self.read(fd: fd, deadline: Date().addingTimeInterval(registrationTimeout))
        guard ack["kind"] as? String == "registered", ack["domain"] as? String == "computer" else { throw WireError.invalid }
        lock.lock(); if epoch == ticket { acknowledged = true }; lock.unlock()
    }
    private func session(root: URL, device: String, ticket: UInt64) async throws -> Bool {
        let fd = Darwin.socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else { throw WireError.invalid }
        defer { closeSession(fd, ticket: ticket) }
        try await run(on: socketQueue, ticket: ticket) {
            try self.register(fd: fd, root: root, device: device, ticket: ticket)
        }
        await publishRegistration(true, ticket: ticket)
        // The socket is read all the time, so that no call or `cancel` waits behind a slow one.
        let running = InFlight()
        let ended = Ended()
        do {
            while current(ticket), !Task.isCancelled {
                let request = try await run(on: socketQueue, ticket: ticket) { Payload(value: try Self.read(fd: fd)) }
                let frame = request.value
                if frame["kind"] as? String == "cancel" {
                    guard let turn = frame["turn_id"] as? String else { throw WireError.invalid }
                    running.cancel(turn: turn)
                    continue
                }
                guard frame["kind"] as? String == "tool_call", let id = frame["id"] as? String,
                      id.utf8.count == 32, id.utf8.allSatisfy({ (48...57).contains($0) || (97...102).contains($0) }),
                      frame["arguments"] is [String: Any] else { throw WireError.invalid }
                let call = Call(id: id, request: request)
                let lane = Lane(frame["capability"] as? String ?? "")
                guard running.start(turn: frame["turn_id"] as? String, lane: lane, {
                    await self.answer(call, fd: fd, ticket: ticket, ended: ended)
                }) else { throw WireError.invalid }
            }
        } catch { /* A registered session ended; reset the retry delay. */ }
        end(fd, ended)
        // Returns after every call, so nothing reads or writes `fd` when it is closed.
        for task in running.cancelAll() { await task.value }
        return true
    }
    /// Runs one call and sends its result, unless it was cancelled meanwhile.
    private func answer(_ call: Call, fd: Int32, ticket: UInt64, ended: Ended) async {
        guard let payload = await dispatch(call.request, ticket: ticket, ended: ended),
              current(ticket), !Task.isCancelled, !ended.isSet else { return }
        do {
            try await run(on: writeQueue, ticket: ticket) {
                guard !ended.isSet else { throw CancellationError() }
                do { try Self.write(["kind": "tool_result", "id": call.id, "result": payload.value], fd: fd) }
                catch { ended.end(fd); throw error }
            }
        } catch { end(fd, ended) }
    }
    /// No waiting call starts after this, and a blocked read or write returns.
    private func end(_ fd: Int32, _ ended: Ended) {
        ended.end(fd)
    }
    @MainActor
    private func dispatch(_ call: Payload, ticket: UInt64, ended: Ended) async -> Payload? {
        guard current(ticket), !Task.isCancelled, !ended.isSet else { return nil }
        if let name = call.value["capability"] as? String, MediaGenerationCore.toolNames.contains(name) {
            let deadline = (call.value["expires_at"] as? Double).flatMap {
                $0.isFinite ? Date(timeIntervalSince1970: $0) : nil
            }
            return await MediaTurnCall.run(turn: call.value["turn_id"] as? String, deadline: deadline,
                currentTurn: { [self] in
                    current(ticket) && !ended.isSet ? currentTurn() : nil
                }, operation: { [handler] in await handler(call) })
                ?? Payload(value: ["error": "cancelled"])
        }
        return await handler(call)
    }
    enum WireError: Error { case invalid }
    static let maximumFrame = 1_048_576
    static func read(fd: Int32, deadline: Date? = nil) throws -> [String: Any] {
        let header = try exact(fd, count: 4, deadline: deadline)
        let length = header.reduce(0) { ($0 << 8) | Int($1) }
        guard (1...maximumFrame).contains(length) else { throw WireError.invalid }
        let data = try exact(fd, count: length, deadline: deadline)
        guard String(data: data, encoding: .utf8) != nil,
              let value = try JSONSerialization.jsonObject(with: data) as? [String: Any] else { throw WireError.invalid }
        return value
    }
    private static func exact(_ fd: Int32, count: Int, deadline: Date?) throws -> Data {
        var data = Data(count: count)
        try data.withUnsafeMutableBytes { bytes in
            var offset = 0
            while offset < count {
                if let deadline {
                    let remaining = deadline.timeIntervalSinceNow
                    guard remaining > 0 else { throw WireError.invalid }
                    var ready = pollfd(fd: fd, events: Int16(POLLIN), revents: 0)
                    let result = Darwin.poll(&ready, 1, Int32(min(remaining * 1000 + 1, Double(Int32.max))))
                    if result < 0 && errno == EINTR { continue }
                    guard result > 0 else { throw WireError.invalid }
                }
                let n = Darwin.read(fd, bytes.baseAddress!.advanced(by: offset), count - offset)
                if n < 0 && errno == EINTR { continue }
                guard n > 0 else { throw WireError.invalid }
                offset += n
            }
        }
        return data
    }
    // Per-send readiness, never O_NONBLOCK/SO_SNDTIMEO: dup shares the socket with
    // tool results. An observation must fail promptly on backpressure without
    // changing their blocking policy. The caller shuts down on any partial frame.
    static func write(_ object: [String: Any], fd: Int32, nonblocking: Bool = false) throws {
        let body = try JSONSerialization.data(withJSONObject: object)
        guard (1...maximumFrame).contains(body.count) else { throw WireError.invalid }
        let size = UInt32(body.count)
        var frame = Data([UInt8(size >> 24), UInt8((size >> 16) & 255), UInt8((size >> 8) & 255), UInt8(size & 255)])
        frame.append(body)
        // The serial write queue is the only writer. POLLOUT promises room for
        // SO_SNDLOWAT, not an entire frame. Bound both each send and the whole
        // observation without changing flags shared with tool-result descriptors.
        var lowWater: Int32 = 0
        var optionSize = socklen_t(MemoryLayout<Int32>.size)
        if nonblocking {
            guard getsockopt(fd, SOL_SOCKET, SO_SNDLOWAT, &lowWater, &optionSize) == 0,
                  lowWater > 0 else { throw WireError.invalid }
        }
        let deadline = ContinuousClock.now.advanced(by: .milliseconds(100))
        try frame.withUnsafeBytes { bytes in
            var offset = 0
            while offset < bytes.count {
                if nonblocking {
                    guard ContinuousClock.now < deadline else { throw WireError.invalid }
                    var ready = pollfd(fd: fd, events: Int16(POLLOUT), revents: 0)
                    let found = Darwin.poll(&ready, 1, 0)
                    if found < 0 && errno == EINTR { continue }
                    guard found == 1, ready.revents == Int16(POLLOUT) else { throw WireError.invalid }
                }
                let count = nonblocking ? min(Int(lowWater), bytes.count - offset) : bytes.count - offset
                let n = Darwin.send(fd, bytes.baseAddress!.advanced(by: offset), count,
                                    nonblocking ? MSG_DONTWAIT : 0)
                if n < 0 && errno == EINTR { continue }
                guard n > 0 else { throw WireError.invalid }
                offset += n
            }
        }
    }
    /// Only the known plugin tools, each at most once, so a bad provider can never exceed the hub's limit.
    static func admissiblePluginTools(_ tools: [[String: Any]]) -> [[String: Any]] {
        var seen = Set<String>()
        return tools.filter { tool in
            guard let name = tool["name"] as? String, AgentToolName.handles(name), seen.insert(name).inserted else { return false }
            return true
        }
    }
    nonisolated(unsafe) static let catalog: [[String: Any]] = [
        // The router asks for this itself before it plans. It is never offered to the model.
        tool("context.now", "What the person is looking at", [:]),
        tool("screen.active_window", "Read metadata for the user-enabled current window", [:]),
        tool("overlay.card", "Show a text card", ["id": text, "title": text, "markdown": text,
            "display_id": display, "x_milli": coordinate, "y_milli": coordinate, "pinnable": boolean],
            required: ["id", "title", "markdown", "display_id", "x_milli", "y_milli", "pinnable"]),
        tool("overlay.image", "Show a local image or PDF from a user folder", ["id": text, "title": text,
            "path": text, "caption": text, "display_id": display, "pinnable": boolean,
            "anchor": ["type": "object", "properties": ["id": text, "display_id": display,
                "x_milli": coordinate, "y_milli": coordinate,
                "duration_ms": ["type": "integer", "minimum": 500, "maximum": 30000]],
                "required": ["id", "display_id", "x_milli", "y_milli", "duration_ms"], "additionalProperties": false]],
            required: ["id", "title", "path", "anchor"]),
        tool("overlay.clear", "Clear computer overlays", ["id": text]),
        tool("macos.open_file", "Open or reveal a safe local document", ["path": text, "reveal_in_finder": boolean], required: ["path", "reveal_in_finder"])
    ]
    private nonisolated(unsafe) static let coordinate: [String: Any] = ["type": "integer", "minimum": 0, "maximum": 10000]
    private nonisolated(unsafe) static let display: [String: Any] = ["type": "integer", "minimum": 0]
    private nonisolated(unsafe) static let boolean: [String: Any] = ["type": "boolean"]
    private nonisolated(unsafe) static let text: [String: Any] = ["type": "string", "maxLength": 1024]
    private static func tool(_ name: String, _ description: String, _ properties: [String: Any], required: [String] = []) -> [String: Any] {
        ["name": name, "description": description, "parameters": ["type": "object", "properties": properties, "required": required, "additionalProperties": false]]
    }
}
