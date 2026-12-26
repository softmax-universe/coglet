import Foundation
import XCTest
@testable import Softmax

/// What `ConsoleCohortReader` shows when the hub misses an answer, with a script in the place of the hub.
@MainActor
final class ConsoleHubReadTests: XCTestCase {
    func testOneMissedAnswerKeepsTheNodesAndRepeatedOnesRemoveThem() async throws {
        // A real program as the app domain's, so that its numbers are measured on every read.
        let child = Process()
        child.executableURL = URL(fileURLWithPath: "/bin/sleep")
        child.arguments = ["60"]
        try child.run()
        defer { child.terminate(); child.waitUntilExit() }
        let hub = answer(pid: child.processIdentifier)
        let script = Script([hub, nil, hub, nil, nil])
        let reader = makeReader(script), seen = Seen()
        defer { reader.stop() }
        // The root is asked for at the start of each read, so this sees what the one before left.
        reader.start(hubRoot: { seen.cohorts.append(reader.cohort); return URL(fileURLWithPath: "/nowhere") },
                     isWatched: { true })
        try await waitUntil("five reads") { seen.cohorts.count > 5 }
        let after = Array(seen.cohorts[1...5])
        let all = ["local.face", "local.attention", "local.app.minecraft"]

        XCTAssertEqual(after.map { ids($0) }, [all, all, all, all, []],
                       "answer, miss, answer and a single miss keep them; the second miss in a row does not")
        XCTAssertEqual(local(after[4])?["subtitle"] as? String, "Softmax's hub isn't answering")
        XCTAssertEqual(local(after[4])?["status"] as? String, "unknown")
        let measured = after.prefix(4).compactMap { cohort in
            cohort.programs.first { $0.pid == child.processIdentifier }?.use?.at
        }
        XCTAssertEqual(measured.count, 4, "the program stays connected over a miss")
        XCTAssertEqual(measured, Array(Set(measured)).sorted(), "and is measured anew each time")
    }

    func testAHubThatTheAppNoLongerRunsIsDroppedAtOnce() async throws {
        let hub = answer(pid: nil)
        let script = Script([hub])
        let reader = makeReader(script), seen = Seen()
        defer { reader.stop() }
        reader.start(hubRoot: {
            seen.cohorts.append(reader.cohort)
            return seen.cohorts.count == 1 ? URL(fileURLWithPath: "/nowhere") : nil
        }, isWatched: { true })
        try await waitUntil("two reads") { seen.cohorts.count > 2 }
        XCTAssertEqual(seen.cohorts[1].hub, hub)
        XCTAssertNil(seen.cohorts[2].hub)
        XCTAssertEqual(script.asked, 1, "without a root nothing is asked")
    }

    @MainActor private final class Seen {
        var cohorts: [ConsoleCohort] = []
    }

    /// The hub's answers in turn, then the last one for good.
    private final class Script: @unchecked Sendable {
        private let lock = NSLock()
        private let answers: [ConsoleCohort.Hub?]
        private var count = 0
        init(_ answers: [ConsoleCohort.Hub?]) { self.answers = answers }
        var asked: Int { lock.withLock { count } }
        func next() -> ConsoleCohort.Hub? {
            lock.withLock {
                count += 1
                return answers[min(count, answers.count) - 1]
            }
        }
    }

    private func answer(pid: Int32?) -> ConsoleCohort.Hub {
        .init(face: "coglet:f", facePresent: true, attention: "coglet:a",
              domains: [.init(name: "minecraft", label: "Minecraft", coglet: "coglet:m", inFront: true, pid: pid)])
    }

    /// Its Cogora is never reached: the tool that would keep the sign-in is not there.
    private func makeReader(_ script: Script) -> ConsoleCohortReader {
        ConsoleCohortReader(toolPath: "/nowhere/cloudflared", signInIsMissing: { false },
                            listCoglets: { _ in ([], false) }, askHub: { _ in script.next() })
    }

    private func local(_ cohort: ConsoleCohort) -> [String: Any]? {
        cohort.projection(remoteHub: false).groups.first { $0["id"] as? String == "local" }
    }

    /// The hub's nodes. Coglet programs that happen to run on this Mac have rows of their own.
    private func ids(_ cohort: ConsoleCohort) -> [String] {
        (local(cohort)?["children"] as? [[String: Any]] ?? []).compactMap { $0["id"] as? String }
            .filter { !$0.hasPrefix("local.program.") }
    }

    private struct TimedOut: Error { let what: String }

    private func waitUntil(_ what: String, _ condition: () -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(30)
        while !condition() {
            guard ContinuousClock.now < deadline else { throw TimedOut(what: what) }
            try await Task.sleep(for: .milliseconds(50))
        }
    }
}
