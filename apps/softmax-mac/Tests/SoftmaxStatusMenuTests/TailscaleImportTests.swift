import Darwin
import Foundation
import SoftmaxCore
import XCTest
@testable import Softmax

final class TailscaleImportTests: XCTestCase {
    private let inventory = #"{"Peer":{"one":{"HostName":"fixture","DNSName":"fixture.example.ts.net.","Online":true,"TailscaleIPs":["100.64.0.1"]}}}"#

    private func fixture(_ body: String) throws -> (URL, String, URL) {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let helper = directory.appendingPathComponent("tailscale")
        let witness = directory.appendingPathComponent("pids")
        try ("#!/bin/sh\necho $$ > '\(witness.path)'\n" + body + "\n")
            .write(to: helper, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: helper.path)
        return (directory, helper.path, witness)
    }

    /// Native process witnesses, not mock timers. Also clean up on assertion failure so
    /// a regression cannot leak the deliberately uncooperative fixture into later tests.
    private func assertStopped(_ witness: URL, file: StaticString = #filePath, line: UInt = #line) throws {
        let pids = try String(contentsOf: witness, encoding: .utf8)
            .split(whereSeparator: { $0.isWhitespace }).compactMap { Int32($0) }
        XCTAssertFalse(pids.isEmpty, file: file, line: line)
        let end = ProcessInfo.processInfo.systemUptime + 0.3
        while pids.contains(where: { kill($0, 0) == 0 }) && ProcessInfo.processInfo.systemUptime < end {
            usleep(5_000)
        }
        for pid in pids {
            let alive = kill(pid, 0) == 0
            if alive { kill(pid, SIGKILL) }
            XCTAssertFalse(alive, "owned fixture still running: \(pid)", file: file, line: line)
        }
    }

    /// Only fixtures that hang on purpose wait out the short deadline. The others return
    /// early from a long one, so a slow script start on a busy runner cannot fail them.
    private func assertFailure(_ body: String, expected: TailscaleStatusCommand.Failure,
                               cap: Int = TailscaleStatusCommand.maximumOutputBytes,
                               timeout: TimeInterval = 1) throws {
        let (directory, helper, witness) = try fixture(body)
        defer { try? FileManager.default.removeItem(at: directory) }
        let start = ProcessInfo.processInfo.systemUptime
        XCTAssertThrowsError(try TailscaleStatusCommand.run(path: helper, timeout: timeout,
                                                          cleanupGrace: 0.05, maximumBytes: cap)) {
            XCTAssertEqual($0 as? TailscaleStatusCommand.Failure, expected)
        }
        XCTAssertLessThan(ProcessInfo.processInfo.systemUptime - start, timeout + 1)
        try assertStopped(witness)
        // Each failure must leave the runner usable for a later import.
        try assertSuccess()
    }

    private func assertSuccess() throws {
        let (directory, helper, witness) = try fixture("printf '%s' '\(inventory)'")
        defer { try? FileManager.default.removeItem(at: directory) }
        let data = try TailscaleStatusCommand.run(path: helper, timeout: 5, cleanupGrace: 0.05)
        XCTAssertEqual(String(data: data, encoding: .utf8), inventory)
        XCTAssertEqual(RemoteComputerDiscovery.parseTailscaleStatus(data).count, 1)
        try assertStopped(witness)
    }

    func testValidStatus() throws { try assertSuccess() }

    func testNonzeroExit() throws {
        try assertFailure("exit 7", expected: .exited, timeout: 5)
    }

    func testIgnoresSIGTERM() throws {
        try assertFailure("trap '' TERM\nwhile :; do :; done", expected: .timedOut)
    }

    func testDescendantHoldsStdoutAfterParentExit() throws {
        // The descendant inherits the private process group and stdout; its parent
        // exits successfully. Waiting for EOF or only killing the parent would hang.
        let (directory, helper, witness) = try fixture("""
        /bin/sh -c 'trap "" TERM; while :; do :; done' &
        echo $! >> "$0.pids"
        exit 0
        """)
        defer { try? FileManager.default.removeItem(at: directory) }
        let childWitness = URL(fileURLWithPath: helper + ".pids")
        let start = ProcessInfo.processInfo.systemUptime
        XCTAssertThrowsError(try TailscaleStatusCommand.run(path: helper, timeout: 1, cleanupGrace: 0.05)) {
            XCTAssertEqual($0 as? TailscaleStatusCommand.Failure, .timedOut)
        }
        XCTAssertLessThan(ProcessInfo.processInfo.systemUptime - start, 2)
        try assertStopped(witness)
        try assertStopped(childWitness)
        try assertSuccess()
    }

    func testOutputCapAndExactBoundary() throws {
        XCTAssertEqual(TailscaleStatusCommand.maximumOutputBytes, 1_048_576)
        try assertFailure("/bin/dd if=/dev/zero bs=1048577 count=1 2>/dev/null", expected: .oversized, timeout: 5)
        try assertFailure("while :; do printf '01234567890123456789012345678901'; done",
                          expected: .oversized, cap: 256, timeout: 5)
        let (directory, helper, witness) = try fixture("printf '12345678'")
        defer { try? FileManager.default.removeItem(at: directory) }
        XCTAssertEqual(try TailscaleStatusCommand.run(path: helper, timeout: 5,
                                                    cleanupGrace: 0.05, maximumBytes: 8), Data("12345678".utf8))
        try assertStopped(witness)
    }

    func testEOFDoesNotBypassExitDeadline() throws {
        try assertFailure("exec 1>&-\ntrap '' TERM\nwhile :; do :; done", expected: .timedOut)
    }

    @MainActor
    func testFailedImportPreservesInventoryAndCanRetry() async throws {
        let (directory, helper, _) = try fixture("printf '%s' '\(inventory)'")
        defer { try? FileManager.default.removeItem(at: directory) }
        let discoverer = RemoteComputerDiscoverer()
        await discoverer.importTailscalePeers(pathOverride: helper, timeout: 5)
        let previous = discoverer.discovered
        XCTAssertEqual(previous.count, 1)
        let (failedDirectory, failedHelper, witness) = try fixture("trap '' TERM\nwhile :; do :; done")
        defer { try? FileManager.default.removeItem(at: failedDirectory) }
        let pending = Task { await discoverer.importTailscalePeers(pathOverride: failedHelper, timeout: 1) }
        // The first call sets its guard before suspending for the native command.
        for _ in 0..<100 where !discoverer.importingTailscale { await Task.yield() }
        XCTAssertTrue(discoverer.importingTailscale)
        await discoverer.importTailscalePeers(pathOverride: helper, timeout: 5)
        XCTAssertTrue(discoverer.importingTailscale)
        await pending.value
        XCTAssertNotNil(discoverer.tailscaleImportFailure)
        XCTAssertFalse(discoverer.importingTailscale)
        XCTAssertEqual(discoverer.discovered, previous)
        try assertStopped(witness)
        await discoverer.importTailscalePeers(pathOverride: helper, timeout: 5)
        XCTAssertNil(discoverer.tailscaleImportFailure)
        XCTAssertEqual(discoverer.discovered, previous)
    }
}
