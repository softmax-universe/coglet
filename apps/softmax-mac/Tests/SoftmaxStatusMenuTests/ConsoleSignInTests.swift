import Darwin
import Foundation
import XCTest
@testable import Softmax

/// The Cogora sign-in of `ConsoleCohortReader`, with a script in the place of `cloudflared`.
@MainActor
final class ConsoleSignInTests: XCTestCase {
    private var folder: URL!
    private var reader: ConsoleCohortReader!

    override func setUp() async throws {
        folder = FileManager.default.temporaryDirectory.appendingPathComponent("ConsoleSignInTests-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        // `access token` fails, as without a sign-in. `access login` notes its pid and waits for `done`.
        let script = """
            #!/bin/sh
            [ "$2" = login ] || exit 1
            echo $$ >> '\(folder.path)/logins'
            while [ ! -f '\(folder.path)/done' ]; do sleep 0.1; done
            """
        let tool = folder.appendingPathComponent("cloudflared")
        try Data(script.utf8).write(to: tool)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: tool.path)
        reader = ConsoleCohortReader(toolPath: tool.path, signInIsMissing: { true })
    }

    override func tearDown() async throws {
        reader.stop()
        try? FileManager.default.removeItem(at: folder)
    }

    func testStopEndsTheSignInAndANewOneCanStart() async throws {
        try await open()
        reader.signIn()
        XCTAssertEqual(reader.cohort.cloud, .signingIn)
        try await waitUntil("first login") { logins().count == 1 }
        let first = logins()[0]

        reader.stop()
        XCTAssertEqual(reader.cohort, ConsoleCohort())
        // Opened again at once, before the old process has had time to end.
        try await open()
        reader.signIn()
        XCTAssertEqual(reader.cohort.cloud, .signingIn)
        try await waitUntil("second login") { logins().count == 2 }
        let second = logins()[1]
        try await waitUntil("first process gone") { !isRunning(first) }

        // The late end of the first attempt leaves the second alone.
        try await Task.sleep(for: .milliseconds(500))
        XCTAssertEqual(reader.cohort.cloud, .signingIn)
        XCTAssertTrue(isRunning(second))
        reader.signIn()
        try await Task.sleep(for: .milliseconds(500))
        XCTAssertEqual(logins().count, 2, "a sign-in is still under way")

        reader.stop()
        try await waitUntil("second process gone") { !isRunning(second) }
    }

    func testASignInThatEndsByItselfIsReadAgain() async throws {
        try await open()
        reader.signIn()
        try await waitUntil("login") { logins().count == 1 }
        try Data().write(to: folder.appendingPathComponent("done"))
        // The stand-in keeps no token, so the read that follows asks for a sign-in again.
        try await waitUntil("read again") { reader.cohort.cloud == .signedOut }
    }

    private func open() async throws {
        reader.start(hubRoot: { nil }, isWatched: { true })
        try await waitUntil("Sign in offered") { reader.cohort.cloud == .signedOut }
    }

    private func logins() -> [pid_t] {
        let text = (try? String(contentsOf: folder.appendingPathComponent("logins"), encoding: .utf8)) ?? ""
        // A line that is still being written has no end yet.
        return text.split(separator: "\n", omittingEmptySubsequences: false).dropLast().compactMap { pid_t($0) }
    }

    private func isRunning(_ pid: pid_t) -> Bool { kill(pid, 0) == 0 }

    private struct TimedOut: Error { let what: String }

    private func waitUntil(_ what: String, _ condition: () -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(20)
        while !condition() {
            guard ContinuousClock.now < deadline else { throw TimedOut(what: what) }
            try await Task.sleep(for: .milliseconds(50))
        }
    }
}
