import Darwin
import Foundation
import MCPHostCore

/// The parent endpoint never leaves the app. Source descriptors are kept above
/// the fixed child ABI (stdin/stdout/stderr, supervision lock 3, control 4).
final class RuntimeControlPair {
    let parent: Int32
    let child: Int32

    init() throws {
        var pair: [Int32] = [-1, -1]
        guard socketpair(AF_UNIX, SOCK_STREAM, 0, &pair) == 0 else {
            throw HostFailure("Cannot create app control socket")
        }
        defer { pair.forEach { _ = Darwin.close($0) } }
        guard fcntl(pair[0], F_SETFD, FD_CLOEXEC) == 0,
              fcntl(pair[1], F_SETFD, FD_CLOEXEC) == 0 else {
            throw HostFailure("Cannot protect app control socket")
        }
        let parent = fcntl(pair[0], F_DUPFD_CLOEXEC, 6)
        let child = fcntl(pair[1], F_DUPFD_CLOEXEC, 6)
        var yes: Int32 = 1
        guard parent >= 0, child >= 0,
              fcntl(parent, F_SETFL, O_NONBLOCK) == 0,
              setsockopt(parent, SOL_SOCKET, SO_NOSIGPIPE, &yes, socklen_t(MemoryLayout<Int32>.size)) == 0 else {
            if parent >= 0 { Darwin.close(parent) }
            if child >= 0 { Darwin.close(child) }
            throw HostFailure("Cannot configure app control socket")
        }
        self.parent = parent
        self.child = child
    }

    deinit { Darwin.close(parent); Darwin.close(child) }

    func retainParent() throws -> Int32 {
        let owned = fcntl(parent, F_DUPFD_CLOEXEC, 6)
        guard owned >= 0 else { throw HostFailure("Cannot retain app control socket") }
        return owned
    }
}

public struct RuntimeMCPRequest: Encodable, Sendable {
    let surface: String
    let owner: String
    let operations: [String]
    let catalog_pin: String
    let deadline_ns: UInt64
    let socket: String
    let token: [UInt8]

    public init(surface: String, owner: String, operations: [String], catalogPin: String,
                deadlineNS: UInt64, socket: String, token: [UInt8]) {
        self.surface = surface
        self.owner = owner
        self.operations = operations
        self.catalog_pin = catalogPin
        self.deadline_ns = deadlineNS
        self.socket = socket
        self.token = token
    }
}

/// Owned by the runtime child, independently of the executor actor. A failed
/// revoke shuts down the inherited channel and reaps that runtime before
/// Settings can close the MCP helper lifeline.
struct RuntimeWorkOriginSample {
    let actionID: String
    let actionSHA256: String
    let anchor: String
    let instance: String
    let clock: RuntimeWorkClockMapping
}

struct RuntimeWorkBindingSample {
    let requestID: String
    let bindingSHA256: String
    let anchor: String
    let instance: String
    let clock: RuntimeWorkClockMapping
}

public final class RuntimeMCPControl: @unchecked Sendable {
    public enum Status: Equatable { case pending, attached, off }

    private let lock = NSLock()
    private var fd: Int32
    private var active: UUID?
    private var deferredStatuses: [UInt8] = []
    // Track statuses when received, not when a deferred status is delivered.
    private var seenAttached = false
    private var seenOff = false
    private var onChannelFailure: (@Sendable () -> Void)?

    init(descriptor: Int32) { fd = descriptor }

    func setFailureHandler(_ handler: @escaping @Sendable () -> Void) {
        lock.withLock { onChannelFailure = handler }
    }

    /// Startup-only clock metadata, before any MCP attachment. The anonymous
    /// inherited channel authenticates the actual child; no file/WAL/key copying.
    /// A failure retires the channel and helper, never falls back to install time.
    func sampleWorkClock() throws -> RuntimeWorkClockMapping {
        do {
            return try lock.withLock {
                guard active == nil, fd >= 0 else { throw HostFailure("Runtime clock control unavailable") }
                do {
                    let start = try runtimeContinuousMicros()
                    let frame = try runtimeControlFrame(Data([67]), maximum: 2048)
                    guard try runtimeControlWrite(fd, frame, from: 0) == frame.count else {
                        throw HostFailure("Runtime clock request stalled")
                    }
                    var response = [UInt8](repeating: 0, count: 17)
                    var count = 0
                    while count < response.count {
                        let now = try runtimeContinuousMicros()
                        guard now >= start, now - start < 1_000_000 else { throw HostFailure("Runtime clock reply expired") }
                        let received = try response.withUnsafeMutableBytes { bytes in
                            try runtimeControlRead(fd, into: bytes.baseAddress!.advanced(by: count), count: bytes.count - count)
                        }
                        count += received
                        if count < response.count {
                            var descriptor = pollfd(fd: fd, events: Int16(POLLIN), revents: 0)
                            _ = Darwin.poll(&descriptor, 1, 10)
                        }
                    }
                    let end = try runtimeContinuousMicros()
                    guard end >= start, end - start < 1_000_000, response[0] == 67 else {
                        throw HostFailure("Runtime clock reply invalid or late")
                    }
                    func uint64(_ range: Range<Int>) -> UInt64 {
                        response[range].reduce(0) { ($0 << 8) | UInt64($1) }
                    }
                    let mapping = RuntimeWorkClockMapping(runtimeUS: uint64(1..<9), continuousUS: uint64(9..<17))
                    guard mapping.continuousUS >= start, mapping.continuousUS <= end else {
                        throw HostFailure("Runtime clock reply is not a current same-host sample")
                    }
                    _ = try mapping.runtime(at: end)
                    return mapping
                } catch {
                    closeLocked()
                    throw ChannelFailure(reap: onChannelFailure)
                }
            }
        } catch let error as ChannelFailure {
            error.reap?()
            throw HostFailure("Runtime clock control lost")
        }
    }

    /// Request-bound native metadata, not execution/provider permission. Unlike
    /// startup `C`, this coexists with MCP; status bytes remain owned by poll().
    func sampleWorkOrigin(actionID: String, actionSHA256: String) throws -> RuntimeWorkOriginSample? {
        try sampleWorkPin(id: actionID, pin: actionSHA256, command: 87).map {
            RuntimeWorkOriginSample(actionID: $0.requestID, actionSHA256: $0.bindingSHA256,
                anchor: $0.anchor, instance: $0.instance, clock: $0.clock)
        }
    }

    /// Resolve the full immutable request/correlation pin without hashing a
    /// Surface-translated outer deadline as though it were the original action.
    func sampleWorkBinding(requestID: String, bindingSHA256: String) throws -> RuntimeWorkBindingSample? {
        try sampleWorkPin(id: requestID, pin: bindingSHA256, command: 84)
    }

    private func sampleWorkPin(id: String, pin: String, command: UInt8) throws -> RuntimeWorkBindingSample? {
        func isHex(_ value: String, _ count: Int) -> Bool {
            value.utf8.count == count && value.utf8.allSatisfy { (48...57).contains($0) || (97...102).contains($0) }
        }
        guard isHex(id, 32), isHex(pin, 64) else { throw HostFailure("Invalid original Work pin") }
        do {
            return try lock.withLock {
                guard fd >= 0 else { throw HostFailure("Runtime Work control unavailable") }
                do {
                    let start = try runtimeContinuousMicros()
                    let frame = try runtimeControlFrame(Data([command]) + Data("\(id)\(pin)".utf8), maximum: 2048)
                    guard try runtimeControlWrite(fd, frame, from: 0) == frame.count else { throw HostFailure("Runtime Work request stalled") }
                    func readExact(_ size: Int) throws -> [UInt8] {
                        var bytes = [UInt8](repeating: 0, count: size)
                        var count = 0
                        while count < size {
                            let now = try runtimeContinuousMicros()
                            guard now >= start, now - start < 1_000_000 else { throw HostFailure("Runtime Work reply expired") }
                            let received = try bytes.withUnsafeMutableBytes {
                                try runtimeControlRead(fd, into: $0.baseAddress!.advanced(by: count), count: size - count)
                            }
                            count += received
                            if count < size {
                                var descriptor = pollfd(fd: fd, events: Int16(POLLIN), revents: 0)
                                _ = Darwin.poll(&descriptor, 1, 10)
                            }
                        }
                        return bytes
                    }
                    var marker = try readExact(1)[0]
                    while marker == 65 || marker == 88 {
                        guard active != nil, deferredStatuses.count < 2 else { throw HostFailure("Unexpected MCP status during Work query") }
                        try receiveStatusLocked(marker)
                        deferredStatuses.append(marker)
                        marker = try readExact(1)[0]
                    }
                    if marker == 82 { return nil } // Missing/retired/expired original, never rebind.
                    guard marker == command else { throw HostFailure("Invalid runtime Work reply") }
                    let body = try readExact(176)
                    guard Data(body[0..<32]) == Data(id.utf8), Data(body[32..<96]) == Data(pin.utf8) else {
                        throw HostFailure("Runtime Work reply pin mismatch")
                    }
                    func uint64(_ range: Range<Int>) -> UInt64 { body[range].reduce(0) { ($0 << 8) | UInt64($1) } }
                    let mapping = RuntimeWorkClockMapping(runtimeUS: uint64(160..<168), continuousUS: uint64(168..<176))
                    let end = try runtimeContinuousMicros()
                    guard end >= start, end - start < 1_000_000, mapping.continuousUS >= start, mapping.continuousUS <= end else {
                        throw HostFailure("Runtime Work reply is not a current same-host sample")
                    }
                    _ = try mapping.runtime(at: end)
                    func hex(_ range: Range<Int>) -> String { body[range].map { String(format: "%02x", $0) }.joined() }
                    return RuntimeWorkBindingSample(requestID: id, bindingSHA256: pin,
                        anchor: hex(96..<128), instance: hex(128..<160), clock: mapping)
                } catch {
                    closeLocked()
                    throw ChannelFailure(reap: onChannelFailure)
                }
            }
        } catch let error as ChannelFailure {
            error.reap?()
            throw HostFailure("Runtime Work control lost")
        }
    }

    public func attach(_ request: RuntimeMCPRequest) throws -> UUID {
        let lengthPrefixed = try runtimeControlFrame(Data([65]) + JSONEncoder().encode(request), maximum: 2048)
        do {
            return try lock.withLock {
                guard active == nil, fd >= 0 else { throw HostFailure("MCP runtime control unavailable") }
                resetStatusesLocked()
                let attempt = UUID()
                active = attempt
                do {
                    guard try runtimeControlWrite(fd, lengthPrefixed, from: 0) == lengthPrefixed.count else {
                        throw HostFailure("MCP control send stalled")
                    }
                } catch {
                    closeLocked()
                    throw ChannelFailure(reap: onChannelFailure)
                }
                return attempt
            }
        } catch let error as ChannelFailure {
            error.reap?()
            throw HostFailure("MCP runtime control lost")
        }
    }

    public func poll(_ attempt: UUID) throws -> Status {
        do {
            return try lock.withLock {
                guard fd >= 0, active == attempt else { return .off }
                do {
                    var byte: UInt8 = 0
                    if deferredStatuses.isEmpty {
                        let count = try runtimeControlRead(fd, into: &byte, count: 1)
                        if count == 0 { return .pending }
                        try receiveStatusLocked(byte)
                    } else { byte = deferredStatuses.removeFirst() }
                    switch byte {
                    case 65: return .attached
                    case 88: active = nil; resetStatusesLocked(); return .off
                    default: throw HostFailure("Invalid MCP runtime acknowledgement")
                    }
                } catch {
                    closeLocked()
                    throw ChannelFailure(reap: onChannelFailure)
                }
            }
        } catch let error as ChannelFailure {
            error.reap?()
            throw HostFailure("MCP runtime control lost")
        }
    }

    private func receiveStatusLocked(_ byte: UInt8) throws {
        guard active != nil, !seenOff else { throw HostFailure("Unexpected MCP runtime status") }
        switch byte {
        case 65:
            guard !seenAttached else { throw HostFailure("Duplicate MCP runtime attachment") }
            seenAttached = true
        case 88: seenOff = true
        default: throw HostFailure("Invalid MCP runtime acknowledgement")
        }
    }

    private func resetStatusesLocked() {
        deferredStatuses.removeAll()
        seenAttached = false
        seenOff = false
    }

    public func revoke(_ attempt: UUID) {
        revoke(matching: attempt)
    }

    func revokeActive() {
        revoke(matching: nil)
    }

    private func revoke(matching attempt: UUID?) {
        let reap: (() -> Void)? = lock.withLock {
            guard fd >= 0, let active, attempt == nil || attempt == active else { return nil }
            do {
                let frame = try runtimeControlFrame(Data([68]), maximum: 2048)
                guard try runtimeControlWrite(fd, frame, from: 0) == frame.count else {
                    throw HostFailure("MCP revoke send stalled")
                }
                let until = clock_gettime_nsec_np(CLOCK_UPTIME_RAW) + 1_000_000_000
                while clock_gettime_nsec_np(CLOCK_UPTIME_RAW) < until {
                    var byte: UInt8 = 0
                    if try runtimeControlRead(fd, into: &byte, count: 1) == 1 {
                        if byte == 68 { self.active = nil; self.resetStatusesLocked(); return nil }
                        try receiveStatusLocked(byte)
                    }
                    var descriptor = pollfd(fd: fd, events: Int16(POLLIN), revents: 0)
                    _ = Darwin.poll(&descriptor, 1, 10)
                }
            } catch {}
            closeLocked()
            return onChannelFailure
        }
        reap?()
    }

    private struct ChannelFailure: Error {
        let reap: (@Sendable () -> Void)?
    }

    func close() { lock.withLock { closeLocked() } }

    private func closeLocked() {
        if fd >= 0 { _ = Darwin.shutdown(fd, SHUT_RDWR); Darwin.close(fd); fd = -1 }
        active = nil
        resetStatusesLocked()
    }

    deinit { close() }
}

func runtimeControlFrame(_ body: Data, maximum: Int) throws -> Data {
    guard !body.isEmpty, body.count <= maximum else { throw HostFailure("App control frame exceeds bounds") }
    var length = UInt32(body.count).bigEndian
    return withUnsafeBytes(of: &length) { Data($0) } + body
}

/// Nonblocking socket IO. A closed or broken channel is always an error.
func runtimeControlRead(_ fd: Int32, into bytes: UnsafeMutableRawPointer, count: Int) throws -> Int {
    let readCount = Darwin.recv(fd, bytes, count, 0)
    if readCount > 0 { return readCount }
    if readCount < 0 && (errno == EAGAIN || errno == EINTR) { return 0 }
    throw HostFailure("App control channel closed")
}

func runtimeControlWrite(_ fd: Int32, _ data: Data, from start: Int) throws -> Int {
    var offset = start
    while offset < data.count {
        let count = data.withUnsafeBytes { Darwin.send(fd, $0.baseAddress!.advanced(by: offset), data.count - offset, 0) }
        if count < 0 && (errno == EAGAIN || errno == EINTR) { break }
        guard count > 0 else { throw HostFailure("App control write failed") }
        offset += count
    }
    return offset
}

private final class MCPHelperExit: @unchecked Sendable {
    private let lock = NSLock()
    private var exited = false

    var observed: Bool { lock.withLock { exited } }
    func record() { lock.withLock { exited = true } }
}

/// MCP helper startup and parent lifeline share an inherited socket. The
/// reviewed launch config and the readiness bearer never go through files.
@MainActor public final class RuntimeMCPHelper {
    private var accountDecoder = MCPAccountSnapshotDecoder()

    public func pollAccounts() throws -> [MCPAccountSnapshot] {
        guard isAlive else { throw HostFailure("MCP helper stopped") }
        var bytes = [UInt8](repeating: 0, count: 4096)
        let count = try bytes.withUnsafeMutableBytes {
            try runtimeControlRead(lifeline.fileDescriptor, into: $0.baseAddress!, count: $0.count)
        }
        return try accountDecoder.append(Array(bytes.prefix(count)))
    }
    private let child: RuntimeHelperProcess
    private let lifeline: FileHandle
    private let exit: MCPHelperExit
    private var closed = false

    // Observing NOTE_EXIT does not reap. Reap in stop(), after runtime revocation.
    public var isAlive: Bool { !closed && !exit.observed }

    public init(executable: URL, root: URL) throws {
        let sockets = try RuntimeControlPair()
        let lifeline = FileHandle(fileDescriptor: try sockets.retainParent(), closeOnDealloc: true)
        self.lifeline = lifeline
        let exit = MCPHelperExit()
        self.exit = exit
        child = try RuntimeHelperProcess.spawn(executable: executable, arguments: ["--app-control"],
            root: root, log: URL(fileURLWithPath: "/dev/null"), lockFD: nil,
            stdinFD: sockets.child, onExit: { _ in exit.record() })
    }

    public func ready(configuration: Data, deadlineNS: UInt64) async throws -> (token: [UInt8], catalogPin: String) {
        let frame = try runtimeControlFrame(configuration, maximum: 1_048_576)
        let until = min(deadlineNS, clock_gettime_nsec_np(CLOCK_UPTIME_RAW) + 5_000_000_000)
        var offset = 0
        var response = [UInt8](repeating: 0, count: 96)
        var received = 0
        while isAlive && clock_gettime_nsec_np(CLOCK_UPTIME_RAW) < until {
            try Task.checkCancellation()
            if offset < frame.count {
                offset = try runtimeControlWrite(lifeline.fileDescriptor, frame, from: offset)
            } else {
                let count = try response.withUnsafeMutableBytes {
                    try runtimeControlRead(lifeline.fileDescriptor, into: $0.baseAddress!.advanced(by: received),
                                           count: $0.count - received)
                }
                received += count
                if received == response.count {
                    guard let pin = String(bytes: response.suffix(64), encoding: .ascii) else {
                        throw HostFailure("Invalid MCP helper catalog pin")
                    }
                    return (Array(response.prefix(32)), pin)
                }
            }
            try await Task.sleep(for: .milliseconds(10))
        }
        throw HostFailure("MCP helper readiness expired")
    }

    public func stop() {
        guard !closed else { return }
        closed = true
        _ = Darwin.shutdown(lifeline.fileDescriptor, SHUT_RDWR)
        try? lifeline.close()
        child.terminate()
    }
}
