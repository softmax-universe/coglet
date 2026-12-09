import CogletSurface
import Darwin
import Foundation

/// Parent's sole reader of a dedicated inherited browser-control socketpair.
/// Never shares/duplicates the MCP fd4 reader. Construction is private to the
/// trusted spawn owner; this cannot attach to a pathname or adopt a provider.
final class RuntimeBrowserControl: @unchecked Sendable {
    private let lock = NSLock()
    private var fd: Int32
    private var claimed = false
    private let reap: @Sendable () -> Void

    init(descriptor: Int32, reap: @escaping @Sendable () -> Void) {
        fd = descriptor; self.reap = reap
    }
    func makePeer() throws -> NativeBrowserRustControlPeer {
        try lock.withLock {
            guard !claimed, fd >= 0 else { throw HostFailure("Original browser control unavailable") }
            claimed = true
        }
        return NativeBrowserRustControlPeer(childRequest: { [self] bytes in
            try request(bytes)
        }, fence: { [self] in fence() })
    }
    func request(_ original: [UInt8]) throws -> [UInt8] {
        guard !original.isEmpty, original.count <= 1_048_576 else { fence(); throw HostFailure("Original browser request refused") }
        return try exchange([82] + original)
    }
    private func closeLocked() {
        if fd >= 0 { _ = shutdown(fd, SHUT_RDWR); _ = Darwin.close(fd); fd = -1 }
    }
    private func exchange(_ payload: [UInt8]) throws -> [UInt8] {
        do {
            return try lock.withLock {
                guard fd >= 0, !payload.isEmpty, payload.count <= 1_048_577 else {
                    throw HostFailure("Original browser control closed")
                }
                do {
                    let start = try runtimeContinuousMicros()
                    func check() throws {
                        let now = try runtimeContinuousMicros()
                        guard now >= start, now - start < 1_000_000 else { throw HostFailure("Original browser acknowledgement expired") }
                    }
                    let frame = try runtimeControlFrame(Data(payload), maximum: 1_048_577)
                    var cursor = 0
                    while cursor < frame.count {
                        try check()
                        cursor = try runtimeControlWrite(fd, frame, from: cursor)
                        if cursor < frame.count {
                            var p = pollfd(fd: fd, events: Int16(POLLOUT), revents: 0)
                            _ = Darwin.poll(&p, 1, 5)
                        }
                    }
                    func readExact(_ size: Int) throws -> [UInt8] {
                        var bytes = [UInt8](repeating: 0, count: size), count = 0
                        while count < size {
                            try check()
                            count += try bytes.withUnsafeMutableBytes {
                                try runtimeControlRead(fd, into: $0.baseAddress!.advanced(by: count), count: size - count)
                            }
                            if count < size {
                                var p = pollfd(fd: fd, events: Int16(POLLIN), revents: 0)
                                _ = Darwin.poll(&p, 1, 5)
                            }
                        }
                        return bytes
                    }
                    let header = try readExact(4)
                    let length = header.reduce(0) { ($0 << 8) | Int($1) }
                    guard (1...16_384).contains(length) else { throw HostFailure("Original browser reply refused") }
                    let reply = try readExact(length)
                    try check()
                    return reply // actual Rust recipient reply, not socket-send success
                } catch { closeLocked(); throw error }
            }
        } catch {
            // Never leave an unknown original publication alive behind SDK
            // teardown. This callback must synchronously terminate AND reap the
            // exact original child; it is not an actor Task or a reconnect.
            reap()
            throw HostFailure("Original browser control lost")
        }
    }
    func fence() {
        let open = lock.withLock { fd >= 0 }
        if open { _ = try? exchange([70]) }
        lock.withLock { closeLocked() }
        // F acknowledges the provider/session fence. Reaping also fences the
        // child-owned router/effect driver before actuator/SDK teardown, including
        // uncertainty or a blocked driver. Restart must recover as unknown.
        reap()
    }
    deinit { fence() }
}
