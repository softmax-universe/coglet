import Foundation
import SoftmaxCore
import XCTest
@testable import Softmax

/// The Shell, Files and script executors against the real system, in a folder of their own.
@MainActor final class ComputerToolPluginTests: XCTestCase {
    private let folder = FileManager.default.temporaryDirectory.appendingPathComponent("computer-tools-\(UUID().uuidString)")

    override func setUpWithError() throws {
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws { try? FileManager.default.removeItem(at: folder) }

    private func call(_ executor: any ComputerExecuting, _ name: String,
                      _ arguments: [String: Any]) async throws -> [String: Any] {
        await executor.execute(try ComputerTools.parse(name, arguments)).value
    }

    private func path(_ name: String) -> String { folder.appendingPathComponent(name).path }

    /// A killed child of a killed shell is reaped by launchd a moment later.
    private func waitUntilGone(_ file: String) async throws {
        let text = try String(contentsOfFile: path(file), encoding: .utf8)
        let pid = try XCTUnwrap(pid_t(text.trimmingCharacters(in: .whitespacesAndNewlines)))
        for _ in 0..<200 where kill(pid, 0) == 0 { try await Task.sleep(for: .milliseconds(10)) }
        XCTAssertEqual(kill(pid, 0), -1, "the child of \(file) is still there")
    }

    private func waitForFile(_ file: String) async throws {
        for _ in 0..<500 where (try? String(contentsOfFile: path(file), encoding: .utf8))?.hasSuffix("\n") != true {
            try await Task.sleep(for: .milliseconds(10))
        }
    }

    func testExecReturnsOutputStatusAndBoundedText() async throws {
        let shell = ShellPlugin()
        let done = try await call(shell, "shell.exec",
            ["command": "pwd; echo \"$GREETING\" >&2; exit 3", "cwd": folder.path, "env": ["GREETING": "hello"]])
        XCTAssertTrue((done["stdout"] as? String)?.contains(folder.lastPathComponent) == true, "\(done)")
        XCTAssertTrue((done["stderr"] as? String)?.contains("hello") == true, "\(done)")
        XCTAssertEqual(done["exit_code"] as? Int, 3)
        XCTAssertEqual(done["truncated"] as? Bool, false)
        let long = try await call(shell, "shell.exec", ["argv": ["/usr/bin/seq", "100000"]])
        XCTAssertEqual(long["truncated"] as? Bool, true)
        XCTAssertTrue((long["stdout"] as? String)?.hasSuffix("100000\n") == true)
        XCTAssertLessThan(try JSONSerialization.data(withJSONObject: long).count, 65_536)
    }

    func testTimeoutKillsTheWholeProcessGroup() async throws {
        let done = try await call(ShellPlugin(), "shell.exec",
            ["command": "sleep 30 & echo $! > child; wait", "cwd": folder.path, "timeout_ms": 2000])
        XCTAssertEqual(done["timed_out"] as? Bool, true)
        try await waitUntilGone("child")
    }

    func testCancellingTheCallKillsTheWholeProcessGroup() async throws {
        let shell = ShellPlugin()
        let parsed = try ComputerTools.parse("shell.exec",
            ["command": "sleep 30 & echo $! > child; wait", "cwd": folder.path])
        let running = Task { await shell.execute(parsed) }
        try await waitForFile("child")
        running.cancel()
        let done = await running.value.value
        XCTAssertEqual(done["error"] as? String, "Cancelled")
        try await waitUntilGone("child")
    }

    func testTerminalSessionStartReadWriteKill() async throws {
        let shell = ShellPlugin()
        let started = try await call(shell, "shell.start", ["argv": ["/bin/cat"]])
        let id = try XCTUnwrap(started["session"] as? String)
        XCTAssertEqual(started["running"] as? Bool, true)
        let echoed = try await call(shell, "shell.write", ["session": id, "input": "héllo\n", "wait_ms": 3000])
        XCTAssertTrue((echoed["output"] as? String)?.contains("héllo") == true, "\(echoed)")
        let quiet = try await call(shell, "shell.read", ["session": id, "wait_ms": 100])
        XCTAssertEqual(quiet["running"] as? Bool, true)
        let killed = try await call(shell, "shell.kill", ["session": id])
        XCTAssertEqual(killed["killed"] as? Bool, true)
        let gone = try await call(shell, "shell.read", ["session": id])
        XCTAssertEqual(gone["error"] as? String, "Unknown")
    }

    func testSwitchingShellOffEndsItsSessions() async throws {
        let suite = "ComputerToolPluginTests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let registry = PluginRegistry(defaults: defaults)
        let shell = ShellPlugin()
        registry.register(shell)
        registry.setEnabled(true, id: ComputerUseCapability.shell.pluginID)
        _ = try await call(shell, "shell.start",
            ["command": "sleep 30 & echo $! > child; wait", "cwd": folder.path])
        try await waitForFile("child")
        registry.setEnabled(false, id: ComputerUseCapability.shell.pluginID)
        XCTAssertEqual(shell.sessionCount, 0)
        try await waitUntilGone("child")
    }

    func testWriteIsAtomicKeepsModeAndCreatesParents() async throws {
        let files = FilesystemPlugin()
        let file = path("a/b/note.txt")
        _ = try await call(files, "fs.write", ["path": file, "content": "one\n"])
        try FileManager.default.setAttributes([.posixPermissions: 0o750], ofItemAtPath: file)
        _ = try await call(files, "fs.write", ["path": file, "content": "two\n"])
        XCTAssertEqual(try String(contentsOfFile: file, encoding: .utf8), "two\n")
        XCTAssertEqual(try FileManager.default.attributesOfItem(atPath: file)[.posixPermissions] as? Int, 0o750)
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: path("a/b")), ["note.txt"])
        let read = try await call(files, "fs.read", ["path": file])
        XCTAssertEqual(read["content"] as? String, "two\n")
        try Data([1, 0, 2]).write(to: folder.appendingPathComponent("blob"))
        let binary = try await call(files, "fs.read", ["path": path("blob")])
        XCTAssertEqual(binary["binary"] as? Bool, true)
    }

    func testEditAppliesAllOrNothing() async throws {
        let files = FilesystemPlugin()
        let file = path("edit.txt")
        _ = try await call(files, "fs.write", ["path": file, "content": "one two two\n"])
        let refused = try await call(files, "fs.edit",
            ["path": file, "edits": [["old": "one", "new": "1"], ["old": "two", "new": "2"]]])
        XCTAssertEqual(refused["error"] as? String, "ManyMatches")
        XCTAssertEqual(try String(contentsOfFile: file, encoding: .utf8), "one two two\n")
        let done = try await call(files, "fs.edit",
            ["path": file, "edits": [["old": "one", "new": "1"], ["old": "two", "new": "2", "replace_all": true]]])
        XCTAssertEqual(done["replacements"] as? Int, 3)
        XCTAssertEqual(try String(contentsOfFile: file, encoding: .utf8), "1 2 2\n")
    }

    func testSearchByTextRegexAndName() async throws {
        let files = FilesystemPlugin()
        _ = try await call(files, "fs.write", ["path": path("src/a.swift"), "content": "let x = 1\nfunc go() {}\n"])
        _ = try await call(files, "fs.write", ["path": path(".git/b.swift"), "content": "func hidden() {}\n"])
        for arguments: [String: Any] in [["query": "func"], ["query": "fu.c \\w+", "regex": true], ["glob": "*.swift"]] {
            let found = try await call(files, "fs.search", arguments.merging(["path": folder.path]) { $1 })
            let matches = try XCTUnwrap(found["matches"] as? [[String: Any]])
            XCTAssertEqual(matches.map { $0["path"] as? String }, ["src/a.swift"], "\(arguments)")
        }
        let listed = try await call(files, "fs.list", ["path": folder.path, "depth": 2, "glob": "*.swift"])
        XCTAssertEqual((listed["entries"] as? [[String: Any]])?.count, 2)
    }

    func testARegexThatBacktracksForEverStopsAtTheTimeLimitAndOnCancel() async throws {
        let line = String(repeating: "a", count: 1999) + "!\n"
        let arguments: [String: Any] = ["path": folder.path, "query": "(a+)+$", "regex": true]
        _ = try await call(FilesystemPlugin(), "fs.write", ["path": path("long.txt"), "content": line])
        var began = ContinuousClock.now
        let found = try await call(FilesystemPlugin(searchLimit: .milliseconds(300)), "fs.search", arguments)
        XCTAssertLessThan(began.duration(to: .now), .seconds(5))
        XCTAssertEqual(found["truncated"] as? Bool, true, "\(found)")
        let parsed = try ComputerTools.parse("fs.search", arguments)
        let files = FilesystemPlugin()
        began = ContinuousClock.now
        let running = Task { await files.execute(parsed) }
        try await Task.sleep(for: .milliseconds(300))
        running.cancel()
        _ = await running.value
        XCTAssertLessThan(began.duration(to: .now), .seconds(5))
    }

    func testMoveNeverOverwritesAndTrashIsNotADelete() async throws {
        let moved = folder.appendingPathComponent("trashed")
        let files = FilesystemPlugin(trash: { try FileManager.default.moveItem(at: $0, to: moved) })
        _ = try await call(files, "fs.write", ["path": path("from"), "content": "a"])
        _ = try await call(files, "fs.write", ["path": path("taken"), "content": "b"])
        let refused = try await call(files, "fs.move", ["path": path("from"), "to": path("taken")])
        XCTAssertEqual(refused["error"] as? String, "Exists")
        _ = try await call(files, "fs.move", ["path": path("from"), "to": path("new/place")])
        _ = try await call(files, "fs.move", ["path": path("new/place"), "action": "trash"])
        XCTAssertEqual(try String(contentsOf: moved, encoding: .utf8), "a")
        let home = try await call(files, "fs.move", ["path": "~", "action": "trash"])
        XCTAssertEqual(home["error"] as? String, "Refused")
    }

    /// Runs scripts that touch no app, so macOS asks for nothing.
    func testRunsAppleScriptAndJavaScriptWithArgumentsAndTimeout() async throws {
        let scripts = AppleScriptPlugin()
        let apple = try await call(scripts, "applescript.run",
            ["script": "on run argv\nreturn \"got \" & item 1 of argv\nend run", "args": ["-x"]])
        XCTAssertEqual(apple["untrusted_output"] as? String, "got -x\n", "\(apple)")
        let javaScript = try await call(scripts, "applescript.run",
            ["script": "function run(argv) { return argv.length * 21 }", "language": "javascript", "args": ["a", "b"]])
        XCTAssertEqual(javaScript["untrusted_output"] as? String, "42\n", "\(javaScript)")
        let slow = try await call(scripts, "applescript.run", ["script": "delay 30", "timeout_ms": 500])
        XCTAssertEqual(slow["error"] as? String, "NoAnswer")
    }
}
