import Foundation
import Darwin
import XCTest
@testable import DailyLoopProof

final class PeerClockSamplerTests: XCTestCase {
    func testStrictRawMetadata() throws {
        let base = "{\"version\":2,\"ok\":true,\"challenge\":\"" + String(repeating: "a", count: 64) + "\",\"daemon_instance\":\"" + String(repeating: "b", count: 64) + "\",\"runtime_id\":\"coglet:receiver\",\"instance\":\"" + String(repeating: "c", count: 64) + "\",\"anchor\":\"" + String(repeating: "d", count: 64) + "\",\"logical_us\":1234,\"continuous_us\":5678}"
        XCTAssertNoThrow(try decodeClockMetadata(Data(base.utf8)))
        for addition in ["\"logical_us\":2", "\"instance\":\"bad\""] {
            let bad = String(base.dropLast()) + "," + addition + "}"
            XCTAssertThrowsError(try decodeClockMetadata(Data(bad.utf8)))
        }
        for (old, new) in [("\"ok\":true", "\"ok\":1"), ("\"continuous_us\":5678", "\"continuous_us\":true"), ("\"challenge\":", "\"challenge\":null,\"x\":"), ("\"anchor\":", "\"anchor\":false,\"x\":")] {
            XCTAssertThrowsError(try decodeClockMetadata(Data(base.replacingOccurrences(of: old, with: new).utf8)))
        }
    }

    func testSamplesExecutableAndRejectsChangedReceiver() throws {
        let root = FileManager.default.temporaryDirectory.resolvingSymlinksInPath().appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        defer { try? FileManager.default.removeItem(at: root) }
        let command = root.appendingPathComponent("sample")
        func install(_ instance: String, extra: String = "") throws {
            let response = "{\"version\":2,\"ok\":true,\"challenge\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"daemon_instance\":\"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\",\"runtime_id\":\"coglet:receiver\",\"instance\":\"\(instance)\",\"anchor\":\"cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc\",\"logical_us\":1234,\"continuous_us\":5678\(extra)}"
            try ("#!/bin/sh\nprintf '%s\\n' '" + response + "'\n").write(to: command, atomically: true, encoding: .utf8)
            try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: command.path)
        }
        try install(String(repeating: "d", count: 64))
        let sampler = try PeerClockSampler(executable: command, peer: "hub:peer", target: "coglet:receiver")
        XCTAssertNoThrow(try sampler.preflight())
        let first = try sampler.sample()
        XCTAssertEqual(first.logicalUS, 1234)
        XCTAssertEqual(first.instance, String(repeating: "d", count: 64))
        XCTAssertGreaterThanOrEqual(first.afterUS, first.beforeUS)
        XCTAssertEqual(try sampler.sample().instance, String(repeating: "d", count: 64))
        // A valid but slow query must fail before any live attempt is reserved.
        let fast = try String(contentsOf: command, encoding: .utf8)
        try fast.replacingOccurrences(of: "#!/bin/sh\n", with: "#!/bin/sh\nsleep 0.6\n").write(to: command, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: command.path)
        XCTAssertThrowsError(try sampler.preflight())
        try install(String(repeating: "e", count: 64))
        XCTAssertThrowsError(try sampler.sample())
        try install(String(repeating: "d", count: 64), extra: ",\"unexpected\":true")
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