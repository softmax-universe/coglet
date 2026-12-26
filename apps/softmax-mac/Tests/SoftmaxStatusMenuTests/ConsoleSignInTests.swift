import Darwin
import Foundation
import XCTest
@testable import Softmax

/// The Cogora sign-in of `ConsoleCohortReader`, with a script in the place of `cloudflared`.
@MainActor
final class ConsoleSignInTests: XCTestCase {
    func testStopEndsTheSignInAndANewOneCanStart() async throws {
        let (reader, folder) = try standIn()
        defer { end(reader, folder) }
        try await open(reader)
        reader.signIn()
        XCTAssertEqual(reader.cohort.cloud, .signingIn)
        try await waitUntil("first login") { logins(folder).count == 1 }
        let first = logins(folder)[0]

        reader.stop()
        XCTAssertEqual(reader.cohort, ConsoleCohort())
        // Opened again at once, before the end of the old process has been reported.
        try await open(reader)
        reader.signIn()
        XCTAssertEqual(reader.cohort.cloud, .signingIn)
        try await waitUntil("second login") { logins(folder).count == 2 }
        let second = logins(folder)[1]
        try await waitUntil("first process gone") { !isRunning(first) }
        XCTAssertFalse(reader.cohort.signInUnfinished, "closing the window is no failed sign-in")

        // The late end of the first attempt leaves the second alone.
        try await Task.sleep(for: .milliseconds(500))
        XCTAssertEqual(reader.cohort.cloud, .signingIn)
        XCTAssertTrue(isRunning(second))
        reader.signIn()
        try await Task.sleep(for: .milliseconds(500))
        XCTAssertEqual(logins(folder).count, 2, "a sign-in is still under way")

        reader.stop()
        try await waitUntil("second process gone") { !isRunning(second) }
    }

    func testAClosedConsoleDoesNotSayThatTheSignInDidNotFinish() async throws {
        let (reader, folder) = try standIn()
        defer { end(reader, folder) }
        try await open(reader)
        reader.signIn()
        try await waitUntil("login") { logins(folder).count == 1 }
        let login = logins(folder)[0]
        reader.stop()
        try await waitUntil("process gone") { !isRunning(login) }
        try await open(reader)
        try await Task.sleep(for: .milliseconds(500))
        XCTAssertFalse(reader.cohort.signInUnfinished)
        XCTAssertEqual(subtitle(reader), "Sign in to see your coglets on Cogora")
    }

    func testAFailedSignInIsSaidUntilANewOneAndASuccessfulOneLoadsTheList() async throws {
        let (reader, folder) = try standIn()
        defer { end(reader, folder) }
        try await open(reader)
        reader.signIn()
        try await waitUntil("first login") { logins(folder).count == 1 }
        try finish(folder, status: 1)
        try await waitUntil("said") { reader.cohort.signInUnfinished }
        XCTAssertEqual(reader.cohort.cloud, .signedOut, "it can be tried again")
        XCTAssertEqual(subtitle(reader), "The sign-in did not finish. You can try again.")

        try FileManager.default.removeItem(at: folder.appendingPathComponent("done"))
        reader.signIn()
        XCTAssertEqual(reader.cohort.cloud, .signingIn)
        XCTAssertFalse(reader.cohort.signInUnfinished)
        try await waitUntil("second login") { logins(folder).count == 2 }
        try Data().write(to: folder.appendingPathComponent("signed-in"))
        try finish(folder, status: 0)
        try await waitUntil("list") { reader.cohort.cloud == .loaded }
        XCTAssertFalse(reader.cohort.signInUnfinished)
    }

    func testASignInThatCannotStartIsSaid() async throws {
        let (reader, folder) = try standIn()
        defer { end(reader, folder) }
        try await open(reader)
        try FileManager.default.removeItem(at: folder.appendingPathComponent("cloudflared"))
        reader.signIn()
        XCTAssertEqual(reader.cohort.cloud, .signedOut)
        XCTAssertEqual(subtitle(reader), "The sign-in did not finish. You can try again.")
    }

    func testASignInThatEndsByItselfIsReadAgain() async throws {
        let (reader, folder) = try standIn()
        defer { end(reader, folder) }
        try await open(reader)
        reader.signIn()
        try await waitUntil("login") { logins(folder).count == 1 }
        try finish(folder, status: 0)
        // The stand-in keeps no token, so the read that follows asks for a sign-in again.
        try await waitUntil("read again") { reader.cohort.cloud == .signedOut }
        XCTAssertTrue(reader.cohort.signInUnfinished)
    }

    /// A reader whose `access token` fails, as without a sign-in, until the file `signed-in`
    /// is there, and whose `access login` notes its pid in `logins`, waits for the file `done`
    /// and ends with the status written there. The list that a token gets is empty.
    private func standIn() throws -> (ConsoleCohortReader, URL) {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("ConsoleSignInTests-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let script = """
            #!/bin/sh
            if [ "$2" = token ]; then
                [ -f '\(folder.path)/signed-in' ] || exit 1
                echo aa.bb.cc
                exit 0
            fi
            echo $$ >> '\(folder.path)/logins'
            while [ ! -f '\(folder.path)/done' ]; do sleep 0.1; done
            exit "$(cat '\(folder.path)/done')"
            """
        let tool = folder.appendingPathComponent("cloudflared")
        try Data(script.utf8).write(to: tool)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: tool.path)
        return (ConsoleCohortReader(toolPath: tool.path, signInIsMissing: { true },
                                    listCoglets: { _ in ([], false) }), folder)
    }

    /// Lets the running `access login` end. The file appears with its status already in it.
    private func finish(_ folder: URL, status: Int) throws {
        try Data("\(status)".utf8).write(to: folder.appendingPathComponent("done"), options: .atomic)
    }

    private func subtitle(_ reader: ConsoleCohortReader) -> String? {
        let groups = reader.cohort.projection(remoteHub: false).groups
        return groups.first { $0["id"] as? String == "cloud" }?["subtitle"] as? String
    }

    private func end(_ reader: ConsoleCohortReader, _ folder: URL) {
        reader.stop()
        try? FileManager.default.removeItem(at: folder)
    }

    private func open(_ reader: ConsoleCohortReader) async throws {
        reader.start(hubRoot: { nil }, isWatched: { true })
        try await waitUntil("Sign in offered") { reader.cohort.cloud == .signedOut }
    }

    private func logins(_ folder: URL) -> [pid_t] {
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
