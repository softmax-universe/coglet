import Foundation
import XCTest
@testable import DailyLoopProof

final class PeerClockSamplerTests: XCTestCase {
    func testSamplesExecutableAndRejectsChangedReceiver() throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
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
        // A descendant retaining stdout must not wedge the supervisor read.
        try "#!/bin/sh\nsleep 2 &\nexit 0\n".write(to: command, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: command.path)
        let started = Date()
        XCTAssertThrowsError(try sampler.sample())
        XCTAssertLessThan(Date().timeIntervalSince(started), 1.5)
    }
}
