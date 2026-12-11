import Foundation
import Darwin
import XCTest
@testable import DailyLoopProof

final class PeerClockSamplerTests: XCTestCase {
    func testSamplesExecutableAndRejectsChangedReceiver() throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        defer { try? FileManager.default.removeItem(at: root) }
        let command = root.appendingPathComponent("sample")
        func install(_ instance: String, extra: String = "") throws {
            let response = "{\"version\":2,\"ok\":true,\"challenge\":\"test\",\"daemon_instance\":\"daemon\",\"runtime_id\":\"coglet:receiver\",\"instance\":\"\(instance)\",\"anchor\":\"anchor\",\"logical_us\":1234,\"continuous_us\":5678\(extra)}"
            try ("#!/bin/sh\nprintf '%s\\n' '" + response + "'\n").write(to: command, atomically: true, encoding: .utf8)
            try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: command.path)
        }
        try install("original")
        let sampler = try PeerClockSampler(executable: command, peer: "hub:peer", target: "coglet:receiver")
        let first = try sampler.sample()
        XCTAssertEqual(first.logicalUS, 1234)
        XCTAssertEqual(first.instance, "original")
        XCTAssertGreaterThanOrEqual(first.afterUS, first.beforeUS)
        XCTAssertEqual(try sampler.sample().instance, "original")
        try install("restarted")
        XCTAssertThrowsError(try sampler.sample())
        try install("original", extra: ",\"unexpected\":true")
        XCTAssertThrowsError(try sampler.sample())
        for mode in [0o720, 0o702] {
            try FileManager.default.setAttributes([.posixPermissions: mode], ofItemAtPath: command.path)
            XCTAssertThrowsError(try sampler.sample())
        }
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: command.path)
        XCTAssertThrowsError(try PeerClockSampler.validateWrapper(URL(fileURLWithPath: "/usr/bin/true")))
        // A descendant retaining stdout must not wedge the supervisor read.
        let childPID = root.appendingPathComponent("child.pid")
        try ("#!/bin/sh\nsleep 30 &\necho $! > '" + childPID.path + "'\nwait\n").write(to: command, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: command.path)
        let started = Date()
        XCTAssertThrowsError(try sampler.sample())
        XCTAssertLessThan(Date().timeIntervalSince(started), 1.5)
        let child = try String(contentsOf: childPID, encoding: .utf8).trimmingCharacters(in: .whitespacesAndNewlines)
        guard let pid = Int32(child) else { return XCTFail("missing child PID") }
        let limit = Date().addingTimeInterval(1)
        while kill(pid, 0) == 0 && Date() < limit { usleep(1000) }
        XCTAssertEqual(kill(pid, 0), -1, "query child must be gone")
    }
}