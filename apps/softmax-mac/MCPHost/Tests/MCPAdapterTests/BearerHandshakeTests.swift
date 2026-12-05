import XCTest
import Foundation
#if canImport(Darwin)
import Darwin
#else
import Glibc
#endif
@testable import MCPHostCore

final class MCPBearerHandshakeTests: MCPHostTestCase {
    private func sockets() throws -> [Int32] {
        var fds: [Int32] = [-1, -1]
        #if canImport(Darwin)
        let type = SOCK_STREAM
        #else
        let type = Int32(SOCK_STREAM.rawValue)
        #endif
        guard socketpair(AF_UNIX, type, 0, &fds) == 0 else { throw MCPFailure("unavailable") }
        return fds
    }
    private func send(_ bytes: [UInt8], to descriptor: Int32) {
        XCTAssertEqual(bytes.withUnsafeBytes { write(descriptor, $0.baseAddress, $0.count) }, bytes.count)
    }
    func testEmptyPollIsNonblockingAndPartialBytesCannotExtendDeadline() throws {
        let fds = try sockets(); defer { fds.forEach { _ = close($0) } }
        let token = [UInt8](repeating: 17, count: 32)
        let handshake = try MCPBearerHandshake(token: token, now: 10)
        let start = ProcessInfo.processInfo.systemUptime
        XCTAssertFalse(try handshake.poll(descriptor: fds[0], now: 10))
        XCTAssertLessThan(ProcessInfo.processInfo.systemUptime - start, 0.1)
        for i in 0..<31 {
            send([17], to: fds[1])
            XCTAssertFalse(try handshake.poll(descriptor: fds[0], now: 10 + Double(i) / 32))
        }
        send([17], to: fds[1])
        XCTAssertThrowsError(try handshake.poll(descriptor: fds[0], now: 11)) { XCTAssertEqual(($0 as? MCPFailure)?.code, "unauthenticated") }
    }
    func testCompletesWithoutConsumingFollowingProtocolBytes() throws {
        let fds = try sockets(); defer { fds.forEach { _ = close($0) } }
        let token = [UInt8](0..<32)
        let handshake = try MCPBearerHandshake(token: token, now: 10)
        send(Array(token.prefix(7)), to: fds[1])
        XCTAssertFalse(try handshake.poll(descriptor: fds[0], now: 10.1))
        send(Array(token.dropFirst(7)) + [99, 100], to: fds[1])
        XCTAssertTrue(try handshake.poll(descriptor: fds[0], now: 10.2))
        var next: [UInt8] = [0, 0]
        XCTAssertEqual(read(fds[0], &next, 2), 2); XCTAssertEqual(next, [99, 100])
    }
    func testWrongTokenAndPeerEOFRefused() throws {
        for eof in [false, true] {
            let fds = try sockets(); defer { fds.forEach { _ = close($0) } }
            let handshake = try MCPBearerHandshake(token: [UInt8](repeating: 1, count: 32), now: 0)
            if eof { _ = shutdown(fds[1], Int32(SHUT_WR)) }
            else { send([UInt8](repeating: 2, count: 32), to: fds[1]) }
            XCTAssertThrowsError(try handshake.poll(descriptor: fds[0], now: 0.5)) { XCTAssertEqual(($0 as? MCPFailure)?.code, "unauthenticated") }
        }
    }
}
