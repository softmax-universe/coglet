import Darwin
import Foundation

/// Trusted native administrator's sole fd7 owner. Separate from browser events,
/// media and original speech control. Never pass this object to a guest, provider
/// codec, Native Messaging helper or adapter. No assignment/payload is accepted.
/// Positive acknowledgement means the SAME child supervisor applied a decision,
/// not that an effect or publication completed. Uncertain replies reap that child;
/// a request is never retried, reconnected or adopted by a replacement owner.
final class RuntimeBrowserAdministrator: @unchecked Sendable {
    enum Decision: String, Encodable { case execution, disclosure }
    struct Pending: Decodable, Equatable {
        let execution: [String]
        let disclosure: [String]
    }
    private struct Request: Encodable {
        let op: String
        let request: String?
        let allow: Bool?
    }
    private struct Reply<T: Decodable>: Decodable {
        let ok: Bool
        let result: T?
        let error: String?
    }
    private struct Null: Decodable {
        init(from decoder: any Decoder) throws {
            guard try decoder.singleValueContainer().decodeNil() else {
                throw HostFailure("Browser administrator reply invalid")
            }
        }
    }
    private let lock = NSLock()
    private var fd: Int32
    private let reap: @Sendable () -> Void
    private var until: UInt64?

    init(descriptor: Int32, reap: @escaping @Sendable () -> Void) {
        fd = descriptor; self.reap = reap
    }
    private static func valid(_ id: String) -> Bool {
        id.utf8.count == 32 && id.utf8.allSatisfy { (48...57).contains($0) || (97...102).contains($0) }
    }
    func pending() throws -> Pending {
        let reply: Reply<Pending> = try exchange(Request(op: "pending", request: nil, allow: nil))
        guard reply.ok else { throw HostFailure("Browser administrator request refused") }
        guard let pending = reply.result,
              pending.execution.count <= 4, pending.disclosure.count <= 4,
              [pending.execution, pending.disclosure].allSatisfy({ ids in
                  Set(ids).count == ids.count && ids.allSatisfy(Self.valid)
              }) else {
            close(); throw HostFailure("Browser administrator pending metadata invalid")
        }
        return pending
    }
    /// Independent explicit native decisions only. Browser opt-in, grants, setup,
    /// speech input and polling MUST NOT invoke this automatically.
    func decide(_ decision: Decision, request: String, allow: Bool) throws {
        guard Self.valid(request) else { throw HostFailure("Browser administrator request invalid") }
        let reply: Reply<Null> = try exchange(Request(op: decision.rawValue, request: request, allow: allow))
        guard reply.ok else { throw HostFailure("Browser administrator decision refused") }
    }
    private func exchange<T: Decodable>(_ request: Request) throws -> Reply<T> {
        do {
            return try lock.withLock {
                guard fd >= 0 else { throw HostFailure("Browser administrator closed") }
                let start = try runtimeContinuousMicros()
                // Original finite lifetime is never renewed by polling/decisions.
                if until == nil {
                    let (end, overflow) = start.addingReportingOverflow(30_000_000)
                    guard !overflow else { throw HostFailure("Browser administrator clock overflow") }
                    until = end
                }
                func check() throws {
                    let now = try runtimeContinuousMicros()
                    guard now >= start, now - start < 1_000_000, let until, now < until else {
                        throw HostFailure("Browser administrator acknowledgement expired")
                    }
                }
                var bytes = [UInt8](try JSONEncoder().encode(request))
                guard !bytes.isEmpty, bytes.count <= 1024 else { throw HostFailure("Browser administrator request invalid") }
                bytes.append(10)
                let frame = Data(bytes)
                var cursor = 0
                while cursor < bytes.count {
                    try check()
                    cursor = try runtimeControlWrite(fd, frame, from: cursor)
                    if cursor < bytes.count {
                        var p = pollfd(fd: fd, events: Int16(POLLOUT), revents: 0)
                        _ = Darwin.poll(&p, 1, 5)
                    }
                }
                var reply: [UInt8] = []
                while reply.count <= 8192 {
                    try check()
                    var byte: UInt8 = 0
                    let count = try runtimeControlRead(fd, into: &byte, count: 1)
                    if count == 0 {
                        var p = pollfd(fd: fd, events: Int16(POLLIN), revents: 0)
                        _ = Darwin.poll(&p, 1, 5)
                    } else if byte == 10 {
                        try check()
                        let data = Data(reply)
                        let decoded = try JSONDecoder().decode(Reply<T>.self, from: data)
                        guard let fields = try JSONSerialization.jsonObject(with: data) as? [String: Any],
                              Set(fields.keys) == (decoded.ok ? ["ok", "result"] : ["ok", "error"]) else {
                            throw HostFailure("Browser administrator reply invalid")
                        }
                        guard decoded.ok ? decoded.error == nil : decoded.error == "refused" && decoded.result == nil else {
                            throw HostFailure("Browser administrator reply invalid")
                        }
                        return decoded // Actual same-supervisor application ack.
                    } else { reply.append(byte) }
                }
                throw HostFailure("Browser administrator reply exceeded bound")
            }
        } catch {
            close()
            throw HostFailure("Browser administrator control lost")
        }
    }
    func close() {
        lock.withLock {
            if fd >= 0 { _ = shutdown(fd, SHUT_RDWR); _ = Darwin.close(fd); fd = -1 }
        }
        // Also on missing ack: revoke possibly-applied consent before returning.
        reap()
    }
    deinit { close() }
}
