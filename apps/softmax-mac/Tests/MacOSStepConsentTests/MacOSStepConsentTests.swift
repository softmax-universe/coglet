import ApplicationServices
import CogletTypes
import Foundation
import SoftmaxRuntime
import XCTest

@MainActor
final class MacOSStepConsentTests: XCTestCase {
    private let app = MacOSProcessIdentity(pid: 43, bundleID: "com.example.editor",
        executable: URL(fileURLWithPath: "/Applications/Editor.app/Contents/MacOS/Editor"),
        processGroup: 44, signingID: "com.example.editor", teamID: "EDITORTEAM", applePlatform: false,
        startTime: Date(timeIntervalSince1970: 42))
    private let actionID = "0123456789abcdef0123456789abcdef"

    func testEachStepRequiresConsentAndDenialHasNoEffect() async throws {
        var prompts = 0
        var effects = 0
        let target = fakeTarget
        let controller = MacOSStepController(desktop: .init(prepare: { _ in target }, execute: { _, _, _, _ in
            effects += 1
        }, arm: { _ in true }), confirm: { _, _, _ in
            prompts += 1
            return prompts == 1
        })
        let step = try MacOSStep(stepArgs())
        try await controller.perform(step, authorized: { true }, interrupted: { _ in })
        await expectFailure(.permissionDenied) {
            try await controller.perform(step, authorized: { true }, interrupted: { _ in })
        }
        XCTAssertEqual(prompts, 2)
        XCTAssertEqual(effects, 1)
    }

    func testSecureTargetAndExpiredGrantNeverExecute() async throws {
        let target = fakeTarget
        let approved = Recorder<Bool>()
        var inspections = 0
        var prompts = 0
        let controller = MacOSStepController(desktop: .init(prepare: { _ in
            inspections += 1
            if inspections == 1 { throw ExtensionSurfaceFailure.permissionDenied }
            return target
        }, execute: { _, _, _, _ in
            XCTFail("An insecure or expired target reached execution")
        }, arm: { _ in true }), confirm: { _, _, _ in
            prompts += 1
            approved.append(true)
            return true
        })
        let step = try MacOSStep(stepArgs())
        await expectFailure(.permissionDenied) {
            try await controller.perform(step, authorized: { true }, interrupted: { _ in })
        }
        XCTAssertEqual(prompts, 0)
        await expectFailure(.cancelled) {
            try await controller.perform(step, authorized: { approved.values.isEmpty }, interrupted: { _ in })
        }
        XCTAssertEqual(prompts, 1)
        XCTAssertTrue(MacOSDesktopInput.secureMarker("AXSecureTextField"))
        XCTAssertTrue(MacOSDesktopInput.secureMarker("Keychain access"))
        XCTAssertFalse(MacOSDesktopInput.secureMarker("AXTextField"))
    }

    func testExclusiveNativeGUIOwnerAndInterruptionWireEvent() async throws {
        let target = fakeTarget
        let calls = Recorder<CBORValue>()
        let controller = MacOSStepController(desktop: .init(prepare: { _ in target }, execute: { _, _, tap, _ in
            tap.abort(.userEscape)
        }, arm: { _ in true }), confirm: { _, _, _ in true })
        let runner = MacOSScriptRunner(targets: validator(app))
        let first = MacOSAutomationSurface(discovery: MacOSAppDiscovery(), steps: controller, scripts: runner, stepEnabled: { true })
        let second = MacOSAutomationSurface(discovery: MacOSAppDiscovery(), steps: controller, scripts: runner, stepEnabled: { true })
        await first.attachEvents { operation, payload in
            if operation == "macos.interrupted" { calls.append(payload) }
        }
        await expectFailure(.permissionDenied) {
            _ = try await first.performAuthorizedAction(operation: "macos.step", args: self.stepArgs(), owner: "a",
                                                        actionID: self.actionID, authorized: { true })
        }
        try await first.acquireResource(owner: "a")
        await expectFailure(.conflict) { try await second.acquireResource(owner: "b") }
        await expectFailure(.cancelled) {
            _ = try await first.performAuthorizedAction(operation: "macos.step", args: self.stepArgs(), owner: "a",
                                                        actionID: self.actionID, authorized: { true })
        }
        let event = try XCTUnwrap(calls.values.first)
        XCTAssertEqual(event["action_id"], .text(actionID))
        XCTAssertEqual(event["reason"], .text("user_escape"))
        XCTAssertNoThrow(try CBORCodec.encode(rule: "macos-interrupted", value: event))
        await first.releaseResource(owner: "a")
        try await second.acquireResource(owner: "b")
        await second.releaseResource(owner: "b")
    }

    func testDisablingDriveWhileConsentIsPendingPreventsSynthesis() async throws {
        let disabled = Recorder<Bool>()
        let target = fakeTarget
        var effects = 0
        let controller = MacOSStepController(desktop: .init(prepare: { _ in target }, execute: { _, _, _, _ in
            effects += 1
        }, arm: { _ in true }), confirm: { _, _, authorized in
            // The user revokes local policy after the request passed admission,
            // then approves the already displayed card. Its old grant is valid.
            XCTAssertTrue(authorized())
            disabled.append(true)
            XCTAssertFalse(authorized())
            return true
        })
        let surface = MacOSAutomationSurface(discovery: MacOSAppDiscovery(), steps: controller,
            scripts: MacOSScriptRunner(targets: validator(app)), stepEnabled: { disabled.values.isEmpty })
        try await surface.acquireResource(owner: "a")
        await expectFailure(.cancelled) {
            _ = try await surface.performAuthorizedAction(operation: "macos.step", args: self.stepArgs(),
                owner: "a", actionID: self.actionID, authorized: { true })
        }
        XCTAssertEqual(effects, 0)
        await surface.releaseResource(owner: "a")
    }

    func testEscapeSynchronouslyReleasesModifierAndStopsPosting() async throws {
        let posts = Recorder<PostedInput>()
        let reasons = Recorder<MacOSInterruption>()
        let targetPID = app.pid
        let tap = MacOSEscapeInterlock(pid: targetPID, interrupted: { reasons.append($0) },
                                      post: { event, pid in posts.append(PostedInput(event, pid: pid)) })
        let down = try XCTUnwrap(CGEvent(keyboardEventSource: nil, virtualKey: 55, keyDown: true))
        let up = try XCTUnwrap(CGEvent(keyboardEventSource: nil, virtualKey: 55, keyDown: false))
        // Modifier transitions are flagsChanged, not ordinary keyDown/keyUp.
        // Match MacOSDesktopInput.chord and assert the actual balanced flags.
        down.type = .flagsChanged
        down.flags = .maskCommand
        up.type = .flagsChanged
        up.flags = []
        let escape = try XCTUnwrap(CGEvent(keyboardEventSource: nil, virtualKey: 53, keyDown: true))
        let expected = [PostedInput(down, pid: targetPID), PostedInput(up, pid: targetPID)]
        XCTAssertTrue(tap.send(down, balance: .hold(55, up), authorized: { true }, tapIsLive: { _ in true }))
        XCTAssertEqual(posts.values, [expected[0]])
        tap.receive(.keyDown, event: escape)
        XCTAssertEqual(posts.values, expected)
        XCTAssertEqual(reasons.values, [.userEscape])
        XCTAssertFalse(tap.send(down, authorized: { true }, tapIsLive: { _ in true }))
        tap.receive(.keyDown, event: escape)
        XCTAssertEqual(tap.close(), .userEscape)
        XCTAssertEqual(posts.values, expected)
        XCTAssertEqual(reasons.values, [.userEscape])
    }

    func testSelfIdentityAndUnknownSigningFailClosed() async throws {
        XCTAssertEqual(try validator(app).target(app.bundleID), app)
        for identity in [
            identity(pid: 7), identity(processGroup: 8), identity(bundle: "COM.SOFTMAX.Beta"),
            identity(signingID: "com.softmax.other-helper", team: "SOFTMAXTEAM"),
            identity(executable: "/Applications/Softmax.app/Contents/Helpers/cogletd"),
            identity(team: nil), identity(bundle: "com.apple.systemevents")
        ] {
            XCTAssertThrowsError(try validator(identity).target(identity.bundleID)) {
                XCTAssertEqual(String(describing: $0), "permissionDenied")
            }
        }
        XCTAssertThrowsError(try validator(app, hostTeam: nil).target(app.bundleID))
    }

    func testScriptsRefuseEvenAllowlistedShortcutsAndRequireReviewedDigest() async throws {
        let suite = "macos-s5b-tests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let policy = MacOSAutomationAllowlist(defaults: defaults)
        let finder = identity(bundle: "com.apple.finder")
        let calls = Recorder<MacOSScriptCommand>()
        let runner = MacOSScriptRunner(targets: validator(finder), allowlist: policy, execute: { command, _ in
            calls.append(command)
            return MacOSScriptResult(status: 0, output: "ok", truncated: false)
        })
        let shortcut = wire(["kind": .text("shortcut"), "shortcut_name": .text("My Shortcut")])
        await expectFailure(.permissionDenied) { _ = try await runner.run(shortcut, authorized: { true }) }
        policy.allow("my shortcut")
        await expectFailure(.permissionDenied) { _ = try await runner.run(shortcut, authorized: { true }) }
        policy.allow("My Shortcut")
        await expectFailure(.permissionDenied) { _ = try await runner.run(shortcut, authorized: { true }) }
        XCTAssertTrue(calls.values.isEmpty, "Shortcut refusal must precede any process execution")
        policy.remove("My Shortcut")
        await expectFailure(.permissionDenied) { _ = try await runner.run(shortcut, authorized: { true }) }

        let template = MacOSScriptRunner.finderWindowCount
        let suppliedText = "draft \" & run script & \""
        let args: [String: CBORValue] = [
            "kind": .text("applescript"), "target_bundle_id": .text(finder.bundleID),
            "template_id": .text(template.id), "args": .array([.text(suppliedText)])
        ]
        await expectFailure(.permissionDenied) { _ = try await runner.run(self.wire(args), authorized: { true }) }
        policy.templateEnabled = true
        _ = try await runner.run(wire(args), authorized: { true })
        XCTAssertEqual(calls.values.last?.arguments, ["", suppliedText])
        XCTAssertEqual(calls.values.last?.input, Data(template.source.utf8))
        let modified = MacOSScriptRunner.Template(id: template.id, bundleID: template.bundleID,
                                                   source: template.source + "\n", sha256: template.sha256)
        let tampered = MacOSScriptRunner(targets: validator(finder), allowlist: policy, template: modified)
        await expectFailure(.permissionDenied) { _ = try await tampered.run(self.wire(args), authorized: { true }) }
        await expectFailure(.invalidArguments) {
            _ = try await runner.run(self.wire(args.merging(["script": .text("return 1")]) { _, new in new }),
                                     authorized: { true })
        }
        XCTAssertEqual(calls.values.count, 1)
    }

    func testProcessDrainsBothStreamsAndAppliesOutputCap() async throws {
        let command = MacOSScriptCommand(executable: "/usr/bin/jot", arguments: ["-b", "text", "50000"],
                                         input: nil, inputIndex: nil)
        let result = try await MacOSBoundedProcess.run(command, timeout: .seconds(5), authorized: { true })
        XCTAssertEqual(result.status, 0)
        XCTAssertEqual(result.output.utf8.count, 65_536)
        XCTAssertTrue(result.truncated)
        let diagnostic = MacOSScriptCommand(executable: "/bin/sh", arguments: ["-c", "printf out; printf err >&2; exit 7"],
                                             input: nil, inputIndex: nil)
        let second = try await MacOSBoundedProcess.run(diagnostic, authorized: { true })
        XCTAssertEqual(second.status, 7)
        XCTAssertEqual(second.output, "outerr")
    }

    func testProcessDeadlineStopsAnUnboundedWriter() async throws {
        let command = MacOSScriptCommand(executable: "/usr/bin/yes", arguments: [],
                                         input: nil, inputIndex: nil)
        let start = ContinuousClock.now
        await expectFailure(.deadlineExceeded) {
            _ = try await MacOSBoundedProcess.run(command, timeout: .milliseconds(100), authorized: { true })
        }
        XCTAssertLessThan(start.duration(to: .now), .seconds(2))
    }

    private var fakeTarget: MacOSStepTarget { .init(identity: app, keyboardFocus: nil, points: [], hits: []) }

    private func identity(pid: pid_t = 43, processGroup: pid_t = 44, bundle: String = "com.example.editor",
                          executable: String = "/Applications/Editor.app/Contents/MacOS/Editor",
                          signingID: String = "com.example.editor", team: String? = "EDITORTEAM") -> MacOSProcessIdentity {
        .init(pid: pid, bundleID: bundle, executable: URL(fileURLWithPath: executable),
              processGroup: processGroup, signingID: signingID, teamID: team,
              applePlatform: false, startTime: app.startTime)
    }

    private func validator(_ identity: MacOSProcessIdentity, hostTeam: String? = "SOFTMAXTEAM") -> MacOSTargetValidator {
        .init(resolve: { _ in identity }, hostPID: 7, hostGroup: 8,
              hostBundle: URL(fileURLWithPath: "/Applications/Softmax.app"), hostTeamID: hostTeam)
    }

    private func stepArgs() -> CBORValue {
        wire(["target_bundle_id": .text(app.bundleID), "kind": .text("type"),
              "text": .text("Hello"), "description": .text("Fill the draft")])
    }

    private func wire(_ fields: [String: CBORValue]) -> CBORValue {
        .map(fields.map { .init($0.key, $0.value) })
    }

    private func expectFailure(_ expected: ExtensionSurfaceFailure, _ body: () async throws -> Void,
                               file: StaticString = #filePath, line: UInt = #line) async {
        do {
            try await body()
            XCTFail("Expected \(expected)", file: file, line: line)
        } catch {
            XCTAssertEqual(String(describing: error), String(describing: expected), file: file, line: line)
        }
    }
}

private struct PostedInput: Equatable, Sendable {
    let type: UInt32
    let key: Int64
    let flags: UInt64
    let pid: pid_t

    init(_ event: CGEvent, pid: pid_t) {
        type = event.type.rawValue
        key = event.getIntegerValueField(.keyboardEventKeycode)
        flags = event.flags.rawValue
        self.pid = pid
    }
}

private final class Recorder<T: Sendable>: @unchecked Sendable {
    private let lock = NSLock()
    private var items: [T] = []
    var values: [T] { lock.withLock { items } }
    func append(_ item: T) { lock.withLock { items.append(item) } }
}
