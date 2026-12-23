import XCTest
@testable import SoftmaxCore

@MainActor final class ClaudeCodeSurfaceTests: XCTestCase {
    private final class FakeProcess: ClaudeCodeProcess {
        private(set) var terminated = 0
        func terminate() { terminated += 1 }
    }
    private final class FakeRunner: ClaudeCodeRunning {
        var isAvailable = true
        private(set) var started: [(call: ClaudeCodeInvocation, process: FakeProcess, exit: @MainActor (ClaudeCodeExit) -> Void)] = []
        func start(_ invocation: ClaudeCodeInvocation,
                   onExit: @escaping @MainActor (ClaudeCodeExit) -> Void) throws -> any ClaudeCodeProcess {
            guard isAvailable else { throw ClaudeCodeCLI.Failure.notInstalled }
            let process = FakeProcess()
            started.append((invocation, process, onExit)); return process
        }
    }

    private var suite = ""
    private var defaults: UserDefaults!
    private let runner = FakeRunner()
    private let session = "11111111-1111-4111-8111-111111111111"

    override func setUp() async throws {
        suite = "ClaudeCodeSurfaceTests.\(UUID().uuidString)"
        defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
    }
    override func tearDown() async throws { defaults.removePersistentDomain(forName: suite) }

    private func make(folders: [String] = ["coglet"], timeout: Duration = .seconds(600)) -> (ClaudeCodeSurface, AgentToolDispatcher) {
        let surface = ClaudeCodeSurface(runner: runner, store: ClaudeCodeFolderStore(defaults: defaults), timeout: timeout)
        for name in folders { surface.addFolder(URL(fileURLWithPath: "/src/\(name)")) }
        return (surface, dispatcher(surface))
    }
    private func dispatcher(_ surface: ClaudeCodeSurface, enabled: Bool = true) -> AgentToolDispatcher {
        final class Launcher: AppLaunching {
            func installedApps() -> [InstalledApp] { [] }
            func isRunning(bundleID: String) -> Bool { false }
            func activate(bundleID: String) -> Bool { false }
            func launch(_ app: InstalledApp) async -> Bool { false }
        }
        final class Opener: ScreenSharingOpening { func open(_ url: URL) async -> Bool { false } }
        final class Window: DisplaySurfaceWindow { func close() {} }
        final class Host: DisplaySurfaceHost {
            func makeWindow(id: SurfaceID, content: DisplayContent, title: String,
                            onClosed: @escaping @MainActor (SurfaceID) -> Void) -> any DisplaySurfaceWindow { Window() }
        }
        return AgentToolDispatcher(surfaces: DisplaySurfaceManager(host: Host(), policy: DisplayURLPolicy(allowedFolders: [])),
                                   launcher: { Launcher() }, opener: { Opener() }, claudeCode: surface, isEnabled: { _ in enabled })
    }
    private func reply(_ text: String, error: Bool = false, denied: [String] = [], status: Int32 = 0) throws -> ClaudeCodeExit {
        ClaudeCodeExit(status: status, output: try JSONSerialization.data(withJSONObject: [
            "type": "result", "subtype": "success", "is_error": error, "result": text, "session_id": session,
            "permission_denials": denied.map { ["tool_name": $0] }] as [String: Any]))
    }

    func testSendReturnsAtOnceThenResultHasTheReply() async throws {
        let (_, tools) = make()
        let sent = await tools.perform("claude_code.send", ["folder": "Coglet", "text": "run the tests"])
        XCTAssertEqual(sent["status"] as? String, "started")
        XCTAssertEqual(sent["continued"] as? Bool, false)
        let call = try XCTUnwrap(runner.started.first?.call)
        XCTAssertEqual(call.folderPath, "/src/coglet")
        XCTAssertEqual(call.arguments, ["-p", "--output-format", "json", "--permission-mode", "manual",
                                        "--permission-prompts", "none", "--session-id", call.sessionID])
        XCTAssertFalse(call.arguments.contains("run the tests"))
        var result = await tools.perform("claude_code.result", ["folder": "coglet"])
        XCTAssertEqual(result["status"] as? String, "running")
        XCTAssertNil(result["text"])
        runner.started[0].exit(try reply("All pass", denied: ["Bash", "Bash", "Write"]))
        result = await tools.perform("claude_code.result", ["folder": "coglet"])
        XCTAssertEqual(result["status"] as? String, "finished")
        XCTAssertEqual(result["text"] as? String, "All pass")
        XCTAssertEqual(result["denied_tools"] as? [String], ["Bash", "Write"])
        XCTAssertEqual(result["request_id"] as? String, sent["request_id"] as? String)
    }

    func testConversationContinuesAcrossRelaunchUntilNewIsAsked() async throws {
        let (_, tools) = make()
        _ = await tools.perform("claude_code.send", ["folder": "coglet", "text": "a"])
        runner.started[0].exit(try reply("ok"))
        let (_, relaunched) = make(folders: [])
        let forgotten = await relaunched.perform("claude_code.result", ["folder": "coglet"])
        XCTAssertEqual(forgotten["status"] as? String, "idle")
        XCTAssertEqual(runner.started.count, 1, "a relaunch never resends")
        _ = await relaunched.perform("claude_code.send", ["folder": "coglet", "text": "b"])
        XCTAssertEqual(Array(runner.started[1].call.arguments.suffix(2)), ["--resume", session])
        runner.started[1].exit(try reply("ok"))
        _ = await relaunched.perform("claude_code.send", ["folder": "coglet", "text": "c", "conversation": "new"])
        XCTAssertTrue(runner.started[2].call.arguments.contains("--session-id"))
        XCTAssertNotEqual(runner.started[2].call.sessionID, session)
    }

    func testLostConversationFailsOnceThenStartsNew() async throws {
        let (_, tools) = make()
        _ = await tools.perform("claude_code.send", ["folder": "coglet", "text": "a"])
        runner.started[0].exit(try reply("ok"))
        _ = await tools.perform("claude_code.send", ["folder": "coglet", "text": "b"])
        runner.started[1].exit(ClaudeCodeExit(status: 1, output: Data(), errorOutput: "No conversation found with session ID: x\n"))
        let result = await tools.perform("claude_code.result", ["folder": "coglet"])
        XCTAssertEqual(result["status"] as? String, "failed")
        XCTAssertEqual(result["text"] as? String, "No conversation found with session ID: x")
        XCTAssertEqual(runner.started.count, 2, "a failed message is never resent")
        _ = await tools.perform("claude_code.send", ["folder": "coglet", "text": "c"])
        XCTAssertFalse(runner.started[2].call.resumes)
    }

    func testErrorsAreNeverReportedAsFinished() async throws {
        let exits = [try reply("Not logged in", error: true), try reply("partial", status: 1),
                     ClaudeCodeExit(status: 0, output: Data("not json".utf8))]
        for exit in exits {
            let (_, tools) = make()
            _ = await tools.perform("claude_code.send", ["folder": "coglet", "text": "a"])
            try XCTUnwrap(runner.started.last).exit(exit)
            let result = await tools.perform("claude_code.result", ["folder": "coglet"])
            XCTAssertEqual(result["status"] as? String, "failed")
        }
    }

    func testOneMessagePerFolderAndASmallTotal() async throws {
        let (_, tools) = make(folders: ["a", "b", "c", "d"])
        for name in ["a", "b", "c"] {
            let sent = await tools.perform("claude_code.send", ["folder": name, "text": "x"])
            XCTAssertEqual(sent["status"] as? String, "started")
        }
        for name in ["a", "d"] {
            let refused = await tools.perform("claude_code.send", ["folder": name, "text": "x"])
            XCTAssertEqual(refused["error"] as? String, "Busy")
        }
        runner.started[1].exit(try reply("ok"))
        let sent = await tools.perform("claude_code.send", ["folder": "d", "text": "x"])
        XCTAssertEqual(sent["status"] as? String, "started")
    }

    func testCancelHoldsTheFolderUntilTheProcessEnds() async throws {
        let (_, tools) = make()
        _ = await tools.perform("claude_code.send", ["folder": "coglet", "text": "x"])
        let cancelled = await tools.perform("claude_code.cancel", ["folder": "coglet"])
        XCTAssertEqual(cancelled["cancelled"] as? Bool, true)
        _ = await tools.perform("claude_code.cancel", ["folder": "coglet"])
        XCTAssertEqual(runner.started[0].process.terminated, 1)
        let busy = await tools.perform("claude_code.send", ["folder": "coglet", "text": "y"])
        XCTAssertEqual(busy["error"] as? String, "Busy")
        runner.started[0].exit(ClaudeCodeExit(status: -1, output: Data()))
        let result = await tools.perform("claude_code.result", ["folder": "coglet"])
        XCTAssertEqual(result["status"] as? String, "cancelled")
        let idle = await tools.perform("claude_code.cancel", ["folder": "coglet"])
        XCTAssertEqual(idle["cancelled"] as? Bool, false)
    }

    func testTimeoutIsItsOwnOutcome() async throws {
        let (surface, tools) = make(timeout: .milliseconds(20))
        _ = await tools.perform("claude_code.send", ["folder": "coglet", "text": "x"])
        for _ in 0..<200 where runner.started[0].process.terminated == 0 { try await Task.sleep(for: .milliseconds(10)) }
        XCTAssertEqual(runner.started[0].process.terminated, 1)
        runner.started[0].exit(ClaudeCodeExit(status: -1, output: Data()))
        XCTAssertEqual(surface.requests.values.first?.status, .timedOut)
    }

    func testTurningOffOrRemovingAFolderStopsItsWork() async throws {
        let (surface, tools) = make(folders: ["a", "b"])
        for name in ["a", "b"] { _ = await tools.perform("claude_code.send", ["folder": name, "text": "x"]) }
        surface.removeFolder(id: surface.folders[0].id)
        XCTAssertEqual(runner.started.map(\.process.terminated), [1, 0])
        runner.started[0].exit(try reply("late"))
        XCTAssertEqual(surface.folders.map(\.name), ["b"])
        surface.deactivate()
        XCTAssertEqual(runner.started.map(\.process.terminated), [1, 1])
    }

    func testOnlyApprovedFoldersAndClosedArguments() async throws {
        let (_, tools) = make()
        let unknown = await tools.perform("claude_code.send", ["folder": "/etc", "text": "x"])
        XCTAssertEqual(unknown["error"] as? String, "Unknown")
        XCTAssertEqual(unknown["known"] as? [String], ["coglet"])
        let bad: [[String: Any]] = [
            [:], ["folder": "coglet"], ["folder": "coglet", "text": " "], ["folder": "coglet", "text": 1],
            ["folder": "coglet", "text": "x", "path": "/etc"], ["folder": "coglet", "text": "x", "conversation": "old"],
            ["folder": "coglet", "text": String(repeating: "x", count: ClaudeCodeSurface.maxTextBytes + 1)]
        ]
        for args in bad {
            let result = await tools.perform("claude_code.send", args)
            XCTAssertEqual(result["error"] as? String, "Denied", "\(args)")
        }
        XCTAssertTrue(runner.started.isEmpty)
        runner.isAvailable = false
        let missing = await tools.perform("claude_code.send", ["folder": "coglet", "text": "x"])
        XCTAssertEqual(missing["error"] as? String, "Unavailable")
        let list = await tools.perform("claude_code.folders", [:])
        XCTAssertFalse("\(list)".contains("/src"), "paths stay on the Mac")
    }

    func testDisabledPluginRefusesEveryTool() async {
        let (surface, _) = make()
        let tools = dispatcher(surface, enabled: false)
        for name in AgentToolName.all where name.hasPrefix("claude_code.") {
            let result = await tools.perform(name, ["folder": "coglet", "text": "x"])
            XCTAssertEqual(result["error"] as? String, "Unavailable", name)
        }
        XCTAssertFalse(ClaudeCodeSurface.descriptor.enabledByDefault)
    }

    func testFolderNamesStayUniqueAndEditsAreOptIn() async throws {
        let (surface, tools) = make(folders: [])
        XCTAssertTrue(surface.addFolder(URL(fileURLWithPath: "/one/app")))
        XCTAssertTrue(surface.addFolder(URL(fileURLWithPath: "/two/App")))
        XCTAssertFalse(surface.addFolder(URL(fileURLWithPath: "/one/app")))
        XCTAssertEqual(surface.folders.map(\.name), ["app", "App 2"])
        surface.setAllowsEdits(true, id: surface.folders[1].id)
        for name in ["app", "app 2"] { _ = await tools.perform("claude_code.send", ["folder": name, "text": "x"]) }
        XCTAssertEqual(runner.started.map(\.call.arguments[4]), ["manual", "acceptEdits"])
    }

    func testLongReplyIsCutAtACharacter() async throws {
        let (_, tools) = make()
        _ = await tools.perform("claude_code.send", ["folder": "coglet", "text": "x"])
        runner.started[0].exit(try reply(String(repeating: "é", count: 8000)))
        let result = await tools.perform("claude_code.result", ["folder": "coglet"])
        XCTAssertEqual((result["text"] as? String)?.utf8.count, ClaudeCodeSurface.maxReplyBytes)
        XCTAssertEqual(result["truncated"] as? Bool, true)
    }

    func testVerboseOutputUsesTheLastResult() throws {
        let data = Data(#"[{"type":"system"},{"type":"result","is_error":false,"result":"hi","session_id":"bad"}]"#.utf8)
        XCTAssertEqual(ClaudeCodeReply.parse(data), ClaudeCodeReply(text: "hi", isError: false, sessionID: nil, deniedTools: []))
        XCTAssertNil(ClaudeCodeReply.parse(Data(#"{"type":"assistant"}"#.utf8)))
    }

    // MARK: the real process runner, against a stand-in script

    private func script(_ body: String) throws -> (cli: ClaudeCodeCLI, folder: URL) {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(suite)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: root) }
        let file = root.appendingPathComponent("claude")
        try Data("#!/bin/sh\n\(body)\n".utf8).write(to: file)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: file.path)
        return (ClaudeCodeCLI(candidates: ["/nonexistent/claude", file.path],
                              environment: ["HOME": root.path, "PATH": "/usr/bin:/bin", "OPENAI_API_KEY": "secret"]), root)
    }
    private func call(_ folder: String, _ text: String = "hello") -> ClaudeCodeInvocation {
        ClaudeCodeInvocation(folderPath: folder, text: text, sessionID: session, resumes: false, allowsEdits: false)
    }

    func testRunnerPassesTextOnStdinInTheFolderWithoutAppSecrets() async throws {
        let (cli, folder) = try script(#"cat; echo; pwd; echo "key=$OPENAI_API_KEY"; echo "$@"; echo oops >&2; exit 3"#)
        let done = expectation(description: "exit"); var exit: ClaudeCodeExit?
        _ = try cli.start(call(folder.path, "--help; $(touch x)")) { exit = $0; done.fulfill() }
        await fulfillment(of: [done], timeout: 10)
        let lines = String(decoding: try XCTUnwrap(exit).output, as: UTF8.self).split(separator: "\n").map(String.init)
        XCTAssertEqual(lines[0], "--help; $(touch x)")
        XCTAssertTrue(lines[1].hasSuffix(folder.lastPathComponent))
        XCTAssertEqual(lines[2], "key=")
        XCTAssertTrue(lines[3].hasPrefix("-p --output-format json"))
        XCTAssertEqual(exit?.status, 3)
        XCTAssertEqual(exit?.errorOutput, "oops\n")
    }

    func testRunnerTerminates() async throws {
        let (cli, folder) = try script("exec sleep 30")
        let done = expectation(description: "exit"); var exit: ClaudeCodeExit?
        let process = try cli.start(call(folder.path)) { exit = $0; done.fulfill() }
        process.terminate()
        await fulfillment(of: [done], timeout: 10)
        XCTAssertEqual(exit?.status, -1)
    }

    func testRunnerRefusesAMissingFolderOrProgram() throws {
        let (cli, _) = try script("exit 0")
        XCTAssertThrowsError(try cli.start(call("/nonexistent/folder")) { _ in })
        XCTAssertFalse(ClaudeCodeCLI(candidates: ["/nonexistent/claude"]).isAvailable)
    }
}
