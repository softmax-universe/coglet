import AppKit
import Darwin
import SoftmaxCore
import XCTest
@testable import Softmax

/// Disposable native helpers only: no real login, network request or token logging.
final class BearAppearanceReaderProcessTests: XCTestCase {
    private func fixture(_ body: String) throws -> (URL, String, URL) {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let executable = directory.appendingPathComponent("cloudflared")
        let witness = directory.appendingPathComponent("pids")
        try ("#!/bin/sh\necho $$ >> '\(witness.path)'\n" + body + "\n")
            .write(to: executable, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: executable.path)
        return (directory, executable.path, witness)
    }

    private func pids(_ witness: URL) -> [pid_t] {
        ((try? String(contentsOf: witness, encoding: .utf8)) ?? "")
            .split(whereSeparator: { $0.isWhitespace }).compactMap { Int32($0) }
    }

    private func assertStopped(_ witness: URL, file: StaticString = #filePath, line: UInt = #line) {
        let children = pids(witness)
        XCTAssertFalse(children.isEmpty, file: file, line: line)
        let deadline = ProcessInfo.processInfo.systemUptime + 0.5
        while children.contains(where: { kill($0, 0) == 0 }), ProcessInfo.processInfo.systemUptime < deadline {
            usleep(5_000)
        }
        for pid in children {
            let alive = kill(pid, 0) == 0
            if alive { kill(-pid, SIGKILL); kill(pid, SIGKILL) }
            XCTAssertFalse(alive, "Disposable helper survived cleanup", file: file, line: line)
            var status: Int32 = 0
            XCTAssertEqual(waitpid(pid, &status, WNOHANG), -1, "Direct helper must already be reaped",
                           file: file, line: line)
        }
    }

    private func configuration(_ path: String, timeout: TimeInterval = 5,
                               maximumBytes: Int = 65_536) -> BearAppearanceTokenCommand.Configuration {
        .init(path: path, timeout: timeout, cleanupGrace: 0.05, maximumBytes: maximumBytes)
    }

    func testOrdinarySuccessPreservesReadOnlyArguments() async throws {
        let (directory, path, witness) = try fixture("""
        [ "$#" = 3 ] && [ "$1" = access ] && [ "$2" = token ] &&
          [ "$3" = --app=https://cogora.nexus.softmax.com ] || exit 9
        printf 'fixture.only.value'
        """)
        defer { try? FileManager.default.removeItem(at: directory) }
        let start = ProcessInfo.processInfo.systemUptime
        let data = await BearAppearanceTokenCommand.collect(configuration(path))
        XCTAssertTrue(data == Data("fixture.only.value".utf8))
        XCTAssertLessThan(ProcessInfo.processInfo.systemUptime - start, 6)
        assertStopped(witness)
    }

    func testExactOutputLimit() async throws {
        let (directory, path, witness) = try fixture("/bin/dd if=/dev/zero bs=65536 count=1 2>/dev/null")
        defer { try? FileManager.default.removeItem(at: directory) }
        let start = ProcessInfo.processInfo.systemUptime
        let data = await BearAppearanceTokenCommand.collect(configuration(path))
        XCTAssertEqual(data?.count, 65_536)
        XCTAssertLessThan(ProcessInfo.processInfo.systemUptime - start, 6)
        assertStopped(witness)
    }

    func testOneByteOverLimitFailsClosed() async throws {
        let (directory, path, witness) = try fixture("/bin/dd if=/dev/zero bs=65537 count=1 2>/dev/null")
        defer { try? FileManager.default.removeItem(at: directory) }
        let start = ProcessInfo.processInfo.systemUptime
        let data = await BearAppearanceTokenCommand.collect(configuration(path))
        XCTAssertTrue(data == nil)
        XCTAssertLessThan(ProcessInfo.processInfo.systemUptime - start, 6)
        assertStopped(witness)
    }

    func testTermIgnored() async throws {
        let (directory, path, witness) = try fixture("trap '' TERM\nwhile :; do :; done")
        defer { try? FileManager.default.removeItem(at: directory) }
        let start = ProcessInfo.processInfo.systemUptime
        let data = await BearAppearanceTokenCommand.collect(configuration(path, timeout: 1))
        XCTAssertTrue(data == nil)
        XCTAssertLessThan(ProcessInfo.processInfo.systemUptime - start, 2)
        assertStopped(witness)
    }

    func testExitedChildWithDescendantHoldingStdout() async throws {
        let (directory, path, witness) = try fixture("""
        /bin/sh -c 'trap "" TERM; while :; do :; done' &
        echo $! >> "$0.descendants"
        exit 0
        """)
        defer { try? FileManager.default.removeItem(at: directory) }
        let start = ProcessInfo.processInfo.systemUptime
        let data = await BearAppearanceTokenCommand.collect(configuration(path, timeout: 1))
        XCTAssertTrue(data == nil)
        XCTAssertLessThan(ProcessInfo.processInfo.systemUptime - start, 2)
        assertStopped(witness)
        assertStopped(URL(fileURLWithPath: path + ".descendants"))
    }

    @MainActor private func awaitLaunches(_ witness: URL, count: Int) async throws {
        let deadline = ContinuousClock.now + .seconds(3)
        while pids(witness).count < count {
            guard ContinuousClock.now < deadline else {
                XCTFail("Disposable helper did not start"); throw CancellationError()
            }
            try await Task.sleep(for: .milliseconds(5))
        }
    }

    @MainActor func testCancellationDuringCollection() async throws {
        let (directory, path, witness) = try fixture("trap '' TERM\nwhile :; do :; done")
        defer { try? FileManager.default.removeItem(at: directory) }
        let config = configuration(path, timeout: 30)
        let worker = Task { await BearAppearanceTokenCommand.collect(config) }
        try await awaitLaunches(witness, count: 1)
        let start = ProcessInfo.processInfo.systemUptime
        worker.cancel()
        let data = await worker.value
        XCTAssertTrue(data == nil)
        XCTAssertLessThan(ProcessInfo.processInfo.systemUptime - start, 1)
        assertStopped(witness)
    }

    func testRetryBacksOffOnlyForAPushableChoice() {
        XCTAssertEqual((0...5).map { BearAppearanceReader.delay(pushable: true, failures: $0) },
                       [2, 4, 8, 15, 15, 15].map { Duration.seconds($0) } as [Duration?])
        XCTAssertEqual(BearAppearanceReader.delay(pushable: false, failures: 3), .seconds(30))
    }

    func testOnlyASettledReaderWithAConnectedHubStopsPolling() {
        func delay(pushable: Bool = false, synced: Bool = true, connected: Bool = true) -> Duration? {
            BearAppearanceReader.delay(pushable: pushable, failures: 0, synced: synced, hubStreamConnected: connected)
        }
        XCTAssertNil(delay())
        XCTAssertEqual(delay(synced: false), .seconds(30), "a failed read is retried")
        XCTAssertEqual(delay(connected: false), .seconds(30), "without the hub the reader polls")
        XCTAssertEqual(delay(pushable: true), .seconds(2), "an unsent choice keeps its backoff")
    }

    /// The helper fails, so each read ends before any request and then waits 30 seconds.
    @MainActor func testLocalPickAndActivationReadAtOnce() async throws {
        let (directory, path, witness) = try fixture("exit 1")
        defer { try? FileManager.default.removeItem(at: directory) }
        let suite = "BearAppearanceReaderProcessTests.\(UUID().uuidString)"
        defer { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        let looks = BearLooks(preferences: BearPreferences(defaults: defaults), provider: nil)
        let reader = BearAppearanceReader(looks: looks, tokenConfiguration: configuration(path))
        defer { reader.configure(enabled: false) }
        reader.configure(enabled: true)
        try await awaitLaunches(witness, count: 1)
        looks.scheme = "panda"
        try await awaitLaunches(witness, count: 2)
        NotificationCenter.default.post(name: NSApplication.didBecomeActiveNotification, object: nil)
        try await awaitLaunches(witness, count: 3)
        reader.appearanceChanged()
        try await awaitLaunches(witness, count: 4)
        reader.hubStreamConnected = true
        try await awaitLaunches(witness, count: 5)
        reader.hubStreamConnected = false
        try await awaitLaunches(witness, count: 6)
    }

    @MainActor func testDisableReenableJoinsOldWorkerBeforeLaunching() async throws {
        let (directory, path, witness) = try fixture("trap '' TERM\nwhile :; do :; done")
        defer { try? FileManager.default.removeItem(at: directory) }
        let looks = BearLooks(provider: nil)
        let reader = BearAppearanceReader(looks: looks, tokenConfiguration: configuration(path, timeout: 30))
        defer { reader.configure(enabled: false) }
        reader.configure(enabled: true)
        try await awaitLaunches(witness, count: 1)
        let first = pids(witness)[0]
        let start = ProcessInfo.processInfo.systemUptime
        reader.configure(enabled: false)
        reader.configure(enabled: true)
        reader.configure(enabled: false)
        reader.configure(enabled: true)
        try await awaitLaunches(witness, count: 2)
        XCTAssertEqual(kill(first, 0), -1, "Reenable must join old native cleanup")
        XCTAssertEqual(pids(witness).count, 2)
        reader.configure(enabled: false)
        let deadline = ContinuousClock.now + .seconds(1)
        while pids(witness).contains(where: { kill($0, 0) == 0 }), ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(5))
        }
        XCTAssertLessThan(ProcessInfo.processInfo.systemUptime - start, 4)
        assertStopped(witness)
    }
}
