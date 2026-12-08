import Darwin
import Foundation
import XCTest
@testable import SoftmaxRuntime

final class RuntimeBrowserAdministratorTests: XCTestCase {
    private static let requestID = String(repeating: "a", count: 32)
    private static func receive(_ fd: Int32) -> [String: Any]? {
        var data = Data(), byte: UInt8 = 0
        while data.count <= 1024 {
            guard Darwin.read(fd, &byte, 1) == 1 else { return nil }
            if byte == 10 { return try? JSONSerialization.jsonObject(with: data) as? [String: Any] }
            data.append(byte)
        }
        return nil
    }
    private static func send(_ fd: Int32, _ text: String) {
        for byte in (text + "\n").utf8 {
            var b = byte
            XCTAssertEqual(Darwin.write(fd, &b, 1), 1)
        }
    }
    func testIndependentDecisionsWaitForActualChildApplication() throws {
        let pair = try RuntimeControlPair(), done = DispatchSemaphore(value: 0)
        let consumed = DispatchSemaphore(value: 0), apply = DispatchSemaphore(value: 0)
        let returned = DispatchSemaphore(value: 0), reaped = DispatchSemaphore(value: 0)
        let admin = RuntimeBrowserAdministrator(descriptor: try pair.retainParent(), reap: { reaped.signal() })
        let child = pair.child
        DispatchQueue.global().async {
            defer { done.signal() }
            XCTAssertEqual(Self.receive(child)?["op"] as? String, "pending")
            Self.send(child, "{\"ok\":true,\"result\":{\"execution\":[\"\(Self.requestID)\"],\"disclosure\":[\"\(Self.requestID)\"]}}")
            let execution = Self.receive(child)
            XCTAssertEqual(execution?["op"] as? String, "execution")
            XCTAssertEqual(execution?["request"] as? String, Self.requestID)
            XCTAssertEqual(execution?["allow"] as? Bool, true)
            consumed.signal()
            XCTAssertEqual(apply.wait(timeout: .now() + 1), .success)
            Self.send(child, "{\"ok\":true,\"result\":null}")
            let disclosure = Self.receive(child)
            XCTAssertEqual(disclosure?["op"] as? String, "disclosure")
            XCTAssertEqual(disclosure?["allow"] as? Bool, false)
            Self.send(child, "{\"ok\":true,\"result\":null}")
        }
        let pending = try admin.pending()
        XCTAssertEqual(pending.execution, [Self.requestID])
        XCTAssertEqual(pending.disclosure, [Self.requestID])
        DispatchQueue.global().async {
            defer { returned.signal() }
            XCTAssertNoThrow(try admin.decide(.execution, request: Self.requestID, allow: true))
        }
        XCTAssertEqual(consumed.wait(timeout: .now() + 1), .success)
        XCTAssertEqual(returned.wait(timeout: .now()), .timedOut, "socket send is not application acknowledgement")
        XCTAssertEqual(reaped.wait(timeout: .now()), .timedOut)
        apply.signal()
        XCTAssertEqual(returned.wait(timeout: .now() + 1), .success)
        try admin.decide(.disclosure, request: Self.requestID, allow: false)
        XCTAssertEqual(done.wait(timeout: .now() + 1), .success)
        admin.close()
        XCTAssertEqual(reaped.wait(timeout: .now()), .success)
    }
    func testRefusedDecisionDoesNotMasqueradeAsAppliedOrRetireChannel() throws {
        let pair = try RuntimeControlPair(), done = DispatchSemaphore(value: 0), reaped = DispatchSemaphore(value: 0)
        let admin = RuntimeBrowserAdministrator(descriptor: try pair.retainParent(), reap: { reaped.signal() })
        let child = pair.child
        DispatchQueue.global().async {
            defer { done.signal() }
            XCTAssertNotNil(Self.receive(child))
            Self.send(child, "{\"ok\":false,\"error\":\"refused\"}")
            XCTAssertEqual(Self.receive(child)?["op"] as? String, "pending")
            Self.send(child, "{\"ok\":true,\"result\":{\"execution\":[],\"disclosure\":[]}}")
        }
        XCTAssertThrowsError(try admin.decide(.execution, request: Self.requestID, allow: true))
        XCTAssertEqual(reaped.wait(timeout: .now()), .timedOut)
        XCTAssertEqual(try admin.pending().execution, [])
        XCTAssertEqual(done.wait(timeout: .now() + 1), .success)
    }
    func testUnknownOrMalformedReplyReapsBeforeReturning() throws {
        for reply in ["{\"ok\":true}", "{\"ok\":true,\"result\":{},\"extra\":true}", "{\"ok\":1,\"result\":null}"] {
            let pair = try RuntimeControlPair(), done = DispatchSemaphore(value: 0), reaped = DispatchSemaphore(value: 0)
            let admin = RuntimeBrowserAdministrator(descriptor: try pair.retainParent(), reap: { reaped.signal() })
            let child = pair.child
            DispatchQueue.global().async {
                defer { done.signal() }
                XCTAssertNotNil(Self.receive(child))
                Self.send(child, reply)
            }
            XCTAssertThrowsError(try admin.decide(.execution, request: Self.requestID, allow: true))
            XCTAssertEqual(reaped.wait(timeout: .now()), .success)
            XCTAssertEqual(done.wait(timeout: .now() + 1), .success)
            XCTAssertThrowsError(try admin.pending(), "never reconnect a possibly applied decision")
        }
    }
    func testInvalidRequestIDIsRefusedBeforeAnySend() throws {
        let pair = try RuntimeControlPair(), reaped = DispatchSemaphore(value: 0)
        let admin = RuntimeBrowserAdministrator(descriptor: try pair.retainParent(), reap: { reaped.signal() })
        XCTAssertThrowsError(try admin.decide(.execution, request: String(repeating: "A", count: 32), allow: true))
        var descriptor = pollfd(fd: pair.child, events: Int16(POLLIN), revents: 0)
        XCTAssertEqual(Darwin.poll(&descriptor, 1, 0), 0)
        XCTAssertEqual(reaped.wait(timeout: .now()), .timedOut)
    }
}
