import Darwin
import Foundation
import XCTest
@testable import SoftmaxRuntime

final class RuntimeBrowserControlTests: XCTestCase {
    private static func readExact(_ fd: Int32, _ size: Int) -> [UInt8]? {
        var bytes = [UInt8](repeating: 0, count: size), count = 0
        while count < size {
            let n = bytes.withUnsafeMutableBytes { Darwin.read(fd, $0.baseAddress!.advanced(by: count), size - count) }
            guard n > 0 else { return nil }; count += n
        }
        return bytes
    }
    private static func readFrame(_ fd: Int32) -> [UInt8]? {
        guard let header = readExact(fd, 4) else { return nil }
        let length = header.reduce(0) { ($0 << 8) | Int($1) }
        guard (1...1_048_577).contains(length) else { return nil }
        return readExact(fd, length)
    }
    func testOriginalRecipientReplyAndFencePrecedeSynchronousReap() throws {
        let pair = try RuntimeControlPair()
        let reaped = DispatchSemaphore(value: 0), done = DispatchSemaphore(value: 0)
        let control = RuntimeBrowserControl(descriptor: try pair.retainParent(), reap: { reaped.signal() })
        let original = Array("{\"op\":\"terminal\"}".utf8)
        let child = pair.child
        DispatchQueue.global().async {
            defer { done.signal() }
            XCTAssertEqual(Self.readFrame(child), [82] + original)
            XCTAssertEqual(reaped.wait(timeout: .now()), .timedOut, "send is not recipient consumption")
            let reply: [UInt8] = [0, 0, 0, 4] + Array("null".utf8)
            for byte in reply {
                var b = byte; XCTAssertEqual(Darwin.write(child, &b, 1), 1)
            }
            XCTAssertEqual(Self.readFrame(child), [70])
            let fence: [UInt8] = [0, 0, 0, 1, 70]
            _ = fence.withUnsafeBytes { Darwin.write(child, $0.baseAddress!, $0.count) }
        }
        XCTAssertEqual(try control.request(original), Array("null".utf8))
        control.fence()
        XCTAssertEqual(reaped.wait(timeout: .now()), .success)
        XCTAssertEqual(done.wait(timeout: .now() + 2), .success)
        XCTAssertThrowsError(try control.request(original), "no replacement/reconnect")
    }
    func testMalformedOrMissingAcknowledgementReapsBeforeReturning() throws {
        for oversize in [false, true] {
            let pair = try RuntimeControlPair()
            let reaped = DispatchSemaphore(value: 0), done = DispatchSemaphore(value: 0)
            let control = RuntimeBrowserControl(descriptor: try pair.retainParent(), reap: { reaped.signal() })
            let child = pair.child
            DispatchQueue.global().async {
                defer { done.signal() }
                XCTAssertNotNil(Self.readFrame(child))
                if oversize {
                    var header = UInt32(16_385).bigEndian
                    _ = withUnsafeBytes(of: &header) { Darwin.write(child, $0.baseAddress!, $0.count) }
                } else { _ = shutdown(child, SHUT_RDWR) }
            }
            XCTAssertThrowsError(try control.request(Array("{\"op\":\"terminal\"}".utf8)))
            XCTAssertEqual(reaped.wait(timeout: .now()), .success)
            XCTAssertEqual(done.wait(timeout: .now() + 2), .success)
            XCTAssertThrowsError(try control.makePeer())
        }
    }
    func testNativeSDKPeerClaimIsOnceOnly() throws {
        let pair = try RuntimeControlPair(), done = DispatchSemaphore(value: 0)
        let control = RuntimeBrowserControl(descriptor: try pair.retainParent(), reap: {})
        let child = pair.child
        DispatchQueue.global().async {
            defer { done.signal() }
            XCTAssertEqual(Self.readFrame(child), [70])
            let reply: [UInt8] = [0, 0, 0, 1, 70]
            _ = reply.withUnsafeBytes { Darwin.write(child, $0.baseAddress!, $0.count) }
        }
        let peer = try control.makePeer()
        XCTAssertThrowsError(try control.makePeer())
        peer.fence()
        XCTAssertEqual(done.wait(timeout: .now() + 2), .success)
    }
}
