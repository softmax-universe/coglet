import Darwin
import Foundation

/// One anonymous app↔hub channel, separate from the runtime's inherited fd4.
/// This reader never touches the runtime socket: RuntimeMCPControl remains its
/// sole serialized owner (including MCP statuses and failure/reap handling).
final class RuntimeWorkClockRelay: @unchecked Sendable {
    private let lock = NSLock()
    private var fd: Int32
    private let control: RuntimeMCPControl

    init(descriptor: Int32, control: RuntimeMCPControl) {
        fd = descriptor
        self.control = control
    }

    func start() {
        DispatchQueue.global(qos: .utility).async { [self] in
            defer { lock.withLock { if fd >= 0 { Darwin.close(fd); fd = -1 } } }
            do {
                while let descriptor = lock.withLock({ fd >= 0 ? fd : nil }) {
                    var ready = pollfd(fd: descriptor, events: Int16(POLLIN), revents: 0)
                    let result = Darwin.poll(&ready, 1, 100)
                    if result < 0 && errno == EINTR { continue }
                    guard result >= 0 else { throw HostFailure("Work clock relay poll failed") }
                    if result == 0 { continue }
                    let start = try runtimeContinuousMicros()
                    let length = try readExact(4, descriptor, start)
                    guard length == Data([0, 0, 0, 97]) else { throw HostFailure("Invalid Work clock relay frame") }
                    let frame = try readExact(97, descriptor, start)
                    guard frame.first == 84,
                          let request = String(data: frame.subdata(in: 1..<33), encoding: .utf8),
                          let pin = String(data: frame.subdata(in: 33..<97), encoding: .utf8) else {
                        throw HostFailure("Invalid Work clock relay binding")
                    }
                    let sample = try control.sampleWorkBinding(requestID: request, bindingSHA256: pin)
                    let response = try Self.response(sample)
                    guard try runtimeControlWrite(descriptor, response, from: 0) == response.count else {
                        throw HostFailure("Work clock relay stalled")
                    }
                }
            } catch { /* Unavailable metadata, never permission, fallback or replay. */ }
        }
    }

    private func readExact(_ count: Int, _ descriptor: Int32, _ start: UInt64) throws -> Data {
        var bytes = [UInt8](repeating: 0, count: count)
        var offset = 0
        while offset < count {
            let now = try runtimeContinuousMicros()
            guard now >= start, now - start < 1_000_000 else { throw HostFailure("Work clock relay request expired") }
            let received = try bytes.withUnsafeMutableBytes {
                try runtimeControlRead(descriptor, into: $0.baseAddress!.advanced(by: offset), count: count - offset)
            }
            offset += received
            if offset < count {
                var ready = pollfd(fd: descriptor, events: Int16(POLLIN), revents: 0)
                _ = Darwin.poll(&ready, 1, 10)
            }
        }
        return Data(bytes)
    }

    static func response(_ sample: RuntimeWorkBindingSample?) throws -> Data {
        guard let sample else { return Data([82]) }
        func hex(_ value: String) throws -> Data {
            guard value.utf8.count == 64, value.utf8.allSatisfy({ (48...57).contains($0) || (97...102).contains($0) }) else {
                throw HostFailure("Invalid Work clock identity")
            }
            let chars = Array(value)
            return Data(try stride(from: 0, to: chars.count, by: 2).map {
                guard let byte = UInt8(String(chars[$0...($0 + 1)]), radix: 16) else { throw HostFailure("Invalid Work clock identity") }
                return byte
            })
        }
        var response = Data([84]) + Data((sample.requestID + sample.bindingSHA256).utf8)
        response += try hex(sample.anchor)
        response += try hex(sample.instance)
        for value in [sample.clock.runtimeUS, sample.clock.continuousUS] {
            var big = value.bigEndian
            response += withUnsafeBytes(of: &big) { Data($0) }
        }
        guard response.count == 177 else { throw HostFailure("Invalid Work clock relay response") }
        return response
    }

    func close() {
        // shutdown wakes the reader; only the reader's defer closes its fd, so a
        // concurrent close cannot recycle a descriptor underneath poll/read.
        lock.withLock { if fd >= 0 { _ = Darwin.shutdown(fd, SHUT_RDWR) } }
    }
    deinit { if fd >= 0 { Darwin.close(fd) } }
}
