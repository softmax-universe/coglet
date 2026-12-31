import Combine
import LocalAuthentication
import XCTest
@testable import SoftmaxRuntime
@testable import SoftmaxCore
@testable import Softmax

@MainActor
private final class StatusHubStore: HubStore {
    func loadKey() throws -> Data? { Data(repeating: 1, count: 32) }
    func saveKey(_ value: Data) throws { XCTFail("Unexpected identity write") }
    func deleteKey() throws { XCTFail("Unexpected identity deletion") }
    var saved: HubPairing?
    func loadHub() throws -> HubPairing? { saved }
    func saveHub(_ value: HubPairing?) throws { XCTFail("Managed pairing must not be persisted") }
}

/// Stays in `connecting` until the test emits the next link event.
@MainActor
private final class StatusHubLink: HubLink {
    private(set) var event: ((HubLinkEvent) -> Void)?
    var refusesConnect = false
    func start(key: Data, event: @escaping (HubLinkEvent) -> Void) throws {
        self.event = event
        event(.ready(device: String(repeating: "b", count: 64)))
    }
    func connect(_ pairing: HubPairing) throws { if refusesConnect { throw HubError.unavailable } }
    func stop() { event = nil }
}

/// The hub and voice nodes must not claim more than the app's current state.
@MainActor
final class ConsoleStatusProjectionTests: XCTestCase {
    private func find(_ id: String, in node: [String: Any]) -> [String: Any]? {
        if node["id"] as? String == id { return node }
        for child in node["children"] as? [[String: Any]] ?? [] {
            if let found = find(id, in: child) { return found }
        }
        return nil
    }

    private func assertHub(_ model: ShellModel, _ status: String, _ subtitle: String, reason: String? = nil,
                           note: String? = nil, file: StaticString = #filePath, line: UInt = #line) throws {
        let snapshot = ConsoleSnapshotBuilder.build(model: model)
        let substrates = try XCTUnwrap(snapshot["substrates"] as? [[String: Any]], file: file, line: line)
        let hub = try XCTUnwrap(substrates.first { $0["id"] as? String == "sub.hub" }, file: file, line: line)
        XCTAssertEqual(hub["status"] as? String, status, file: file, line: line)
        XCTAssertEqual(hub["subtitle"] as? String, subtitle, file: file, line: line)
        XCTAssertEqual(hub["note"] as? String, note, file: file, line: line)
        let what = "Managed Coglet router & peering hub connection."
        XCTAssertEqual(hub["description"] as? String, reason.map { "\($0) · \(what)" } ?? what,
                       file: file, line: line)
    }

    private func adapter(_ id: String, name: String, enabled: Bool = true, running: Bool = false,
                         failed: Bool = false) throws -> AdapterHostSupervisor.Adapter {
        let manifest = try JSONDecoder().decode(ExternalAdapterManifest.self, from: JSONSerialization.data(withJSONObject: [
            "id": id, "name": name, "executable": "private-dir/private-binary",
            "signing_identifier": "com.example.private-signer", "arguments": ["--private-argument"],
            "environment": ["PRIVATE_KEY": "private-value"],
        ] as [String: Any]))
        return AdapterHostSupervisor.Adapter(manifest: manifest, enabled: enabled, running: running, failed: failed)
    }

    func testExternalAdaptersShowRunningFailedAndSwitchedOff() throws {
        let adapters = [
            try adapter("a.room", name: "Room", running: true),
            try adapter("a-room", name: "Room", failed: true),
            // `failed` outlives the switch in the supervisor: switched off still reads as idle.
            try adapter("MCP", name: "MCP Host", enabled: false, failed: true),
        ]
        let group = ConsoleSnapshotBuilder.surfaceGroup(
            builtIn: [["id": "surface.mcp", "segment": "MCP"]], adapters: adapters, discoveryFailed: false)
        XCTAssertEqual(group["status"] as? String, "healthy")
        XCTAssertNil(group["note"])
        let children = try XCTUnwrap(group["children"] as? [[String: Any]])
        XCTAssertEqual(children.compactMap { $0["id"] as? String },
                       ["surface.mcp", "surface.adapter.a.room", "surface.adapter.a-room", "surface.adapter.MCP"])
        XCTAssertEqual(children.compactMap { $0["segment"] as? String },
                       ["MCP", "Adapter-a~room", "Adapter-a-room", "Adapter-MCP"])
        let nodes = Array(children.dropFirst())
        XCTAssertEqual(nodes.compactMap { $0["label"] as? String }, ["Room", "Room", "MCP Host"])
        XCTAssertEqual(nodes.compactMap { $0["status"] as? String }, ["running", "error", "idle"])
        XCTAssertEqual(nodes.compactMap { $0["subtitle"] as? String },
                       ["running", "failed · retrying", "switched off"])
        XCTAssertEqual(nodes.map { $0["note"] as? String },
                       [nil, "The adapter stopped or could not start.", nil])
        let text = String(decoding: try JSONSerialization.data(withJSONObject: group), as: UTF8.self)
        XCTAssertFalse(text.contains("private"), "no path, signer, argument or environment value")
    }

    func testAdapterDiscoveryFailureIsSaidOnTheSurfacesGroup() throws {
        let group = ConsoleSnapshotBuilder.surfaceGroup(builtIn: [], adapters: [], discoveryFailed: true)
        XCTAssertEqual(group["status"] as? String, "attention")
        XCTAssertEqual(group["note"] as? String, "An installed adapter could not be loaded.")
        XCTAssertEqual(group["description"] as? String, "An installed adapter could not be loaded.")
    }

    func testSnapshotWithoutAnAdapterSupervisorListsTheBuiltInSurfacesAndCreatesNone() throws {
        let model = ShellModel(testing: true)
        let snapshot = ConsoleSnapshotBuilder.build(model: model)
        let root = try XCTUnwrap(snapshot["root"] as? [String: Any])
        let group = try XCTUnwrap(find("softmax.surfaces", in: root))
        XCTAssertEqual(group["status"] as? String, "healthy")
        XCTAssertNil(group["note"])
        let children = try XCTUnwrap(group["children"] as? [[String: Any]])
        XCTAssertEqual(children.compactMap { $0["id"] as? String },
                       ["surface.face", "surface.browser", "surface.screen", "surface.overlay", "surface.mcp"])
        XCTAssertNil(model.adapterHostSupervisor)
    }

    func testHubNodeWithoutAConnectionObject() throws {
        try assertHub(ShellModel(testing: true), "idle", "not started")
    }

    func testHubNodeFollowsTheConnectionState() throws {
        let link = StatusHubLink()
        let connection = HubConnection(account: HubAccount(store: StatusHubStore()), link: link)
        let model = ShellModel(testing: true, testingHubConnection: connection)
        defer { connection.stop() }
        XCTAssertEqual(connection.state, .offline)
        try assertHub(model, "idle", "offline")

        connection.setLocalManagedPairing(try HubPairing.parse("""
            {"name":"Local router","hub":"\(String(repeating: "a", count: 64))","addresses":[]}
            """))
        connection.start()
        XCTAssertEqual(connection.state, .connecting)
        try assertHub(model, "idle", "connecting")

        link.event?(.connected)
        XCTAssertEqual(connection.state, .connected)
        try assertHub(model, "healthy", "connected")

        link.event?(.offline)
        XCTAssertEqual(connection.state, .offline)
        try assertHub(model, "idle", "offline")
    }

    func testHostNodeNamesEachMissingPushToTalkPermission() {
        let onlyMicrophone = "Missing Microphone: push-to-talk does not work without it; "
            + "grant it in System Settings > Privacy & Security."
        let onlyInput = "Missing Input Monitoring: push-to-talk does not work without it; "
            + "grant it in System Settings > Privacy & Security."
        let both = "Missing Microphone and Input Monitoring: push-to-talk does not work without them; "
            + "grant them in System Settings > Privacy & Security."
        let cases: [(PermissionStatus, PermissionStatus, String?, String)] = [
            (.denied, .granted, onlyMicrophone, "Microphone: Denied · Input Monitoring: Granted"),
            (.granted, .notGranted, onlyInput, "Microphone: Granted · Input Monitoring: Not granted"),
            (.notDetermined, .notGranted, both, "Microphone: Not asked yet · Input Monitoring: Not granted"),
            (.granted, .granted, nil, "Microphone: Granted · Input Monitoring: Granted"),
        ]
        let information = "Accessibility: Not granted · Screen Recording: Unknown"
        for (microphone, input, reason, subtitle) in cases {
            let node = ConsoleSnapshotBuilder.hostNode(
                permissions: .init(microphone: microphone, inputMonitoring: input),
                accessibility: "notGranted", screenRecording: "unknown")
            // Accessibility and Screen Recording are missing throughout and never change the status.
            XCTAssertEqual(node["status"] as? String, reason == nil ? "healthy" : "attention", subtitle)
            XCTAssertEqual(node["subtitle"] as? String, subtitle)
            XCTAssertEqual(node["note"] as? String, reason, subtitle)
            XCTAssertEqual(node["description"] as? String,
                           reason.map { "\($0) \(information)" } ?? information, subtitle)
        }
    }

    func testHostNodeInTheSnapshotFollowsTheModel() throws {
        let model = ShellModel(testing: true)
        model.permissions = .init(microphone: .granted, inputMonitoring: .notGranted)
        let substrates = try XCTUnwrap(ConsoleSnapshotBuilder.build(model: model)["substrates"] as? [[String: Any]])
        let host = try XCTUnwrap(substrates.first { $0["id"] as? String == "sub.macos" })
        XCTAssertEqual(host["subtitle"] as? String, "Microphone: Granted · Input Monitoring: Not granted")
        XCTAssertNotNil(host["note"])
    }

    func testHubNodeSaysWhyItIsNotConnected() throws {
        let link = StatusHubLink()
        link.refusesConnect = true
        let connection = HubConnection(account: HubAccount(store: StatusHubStore()), link: link)
        let model = ShellModel(testing: true, testingHubConnection: connection)
        defer { connection.stop() }
        connection.setLocalManagedPairing(try HubPairing.parse("""
            {"name":"Local router","hub":"\(String(repeating: "a", count: 64))","addresses":[]}
            """))
        connection.start()
        let refused = "Could not contact the hub."
        XCTAssertEqual(connection.errorMessage, refused)
        try assertHub(model, "attention", "offline · \(refused)", reason: refused, note: refused)

        link.event?(.failed)
        let stopped = "Hub connection stopped. Retrying…"
        XCTAssertEqual(connection.errorMessage, stopped)
        try assertHub(model, "attention", "offline · \(stopped)", reason: stopped, note: stopped)

        // The stopped link restarts and connects: the status and the note are gone.
        link.refusesConnect = false
        connection.start()
        link.event?(.connected)
        XCTAssertEqual(connection.state, .connected)
        try assertHub(model, "healthy", "connected")
    }

    private let startFailure = "The bundled hub keeps failing to start. Softmax is still retrying."

    /// A supervisor in a short directory of its own: the hub socket path has a length limit.
    private func bundledHub() -> (CogentHubSupervisor, directory: URL, executable: URL) {
        let directory = URL(fileURLWithPath: "/tmp/hub-\(UUID().uuidString.prefix(8))")
        let executable = directory.appendingPathComponent("fake-hub")
        let supervisor = CogentHubSupervisor(executable: executable, root: directory.appendingPathComponent("root"))
        return (supervisor, directory, executable)
    }

    /// Puts a shell script in place in one step, so that a retry never runs half of it.
    private func install(_ script: String, at executable: URL) throws {
        let files = FileManager.default
        try files.createDirectory(at: executable.deletingLastPathComponent(), withIntermediateDirectories: true)
        let draft = executable.appendingPathExtension("draft")
        try Data("#!/bin/sh\n\(script)\n".utf8).write(to: draft)
        try files.setAttributes([.posixPermissions: 0o755], ofItemAtPath: draft.path)
        try files.moveItem(at: draft, to: executable)
    }

    private func start(_ supervisor: CogentHubSupervisor) {
        supervisor.start(device: String(repeating: "b", count: 64),
                         face: "coglet:" + String(repeating: "c", count: 64))
    }

    private func eventually(_ condition: () -> Bool, file: StaticString = #filePath, line: UInt = #line) async throws {
        for _ in 0..<1500 where !condition() { try await Task.sleep(for: .milliseconds(20)) }
        XCTAssertTrue(condition(), "timed out", file: file, line: line)
    }

    func testBundledHubThatKeepsFailingToStartNeedsAttentionUntilItPairs() async throws {
        let (supervisor, directory, executable) = bundledHub()
        defer { supervisor.stop(); try? FileManager.default.removeItem(at: directory) }
        let connection = HubConnection(account: HubAccount(store: StatusHubStore()), link: StatusHubLink())
        connection.expectsLocalManagedHub = true
        let model = ShellModel(testing: true, testingHubConnection: connection)
        model.localHubSupervisor = supervisor
        var told: [(paired: Bool, reason: String?)] = []
        supervisor.paired = { [weak supervisor] in told.append(($0 != nil, supervisor?.startFailure)) }

        // There is no executable yet, so the launch itself throws. The app is told all the same:
        // once by the stop that begins every start, once for the failed launch.
        start(supervisor)
        XCTAssertEqual(told.count, 2)
        XCTAssertNil(supervisor.startFailure)
        try assertHub(model, "idle", "offline")

        try await eventually { supervisor.startFailure != nil }
        XCTAssertEqual(supervisor.startFailure, startFailure)
        XCTAssertEqual(told.count, 4)
        XCTAssertEqual(told.last?.reason, startFailure)
        try assertHub(model, "attention", "offline · \(startFailure)", reason: startFailure, note: startFailure)

        // Reuse the supervisor after its executable was missing. Darwin URL resource
        // caches must not prevent retries from seeing the newly installed helper.
        let hub = String(repeating: "a", count: 64)
        try install("""
            echo '{"hub":"\(hub)","direct_addresses":["127.0.0.1:4242"],"invites":{}}'
            exec cat > /dev/null
            """, at: executable)
        try await eventually { told.last?.paired == true }
        XCTAssertNil(supervisor.startFailure)
        try assertHub(model, "idle", "offline")
    }

    func testOneFailedStartOfTheBundledHubIsNotFlagged() async throws {
        for script in ["exit 1", "echo not-a-bootstrap-line; exec cat > /dev/null"] {
            let (supervisor, directory, executable) = bundledHub()
            defer { supervisor.stop(); try? FileManager.default.removeItem(at: directory) }
            try install(script, at: executable)
            var reasons: [String?] = []
            supervisor.paired = { [weak supervisor] _ in reasons.append(supervisor?.startFailure) }
            start(supervisor)
            // The first call is from the stop that begins every start, the second from the exit.
            try await eventually { reasons.count >= 2 }
            XCTAssertEqual(reasons, [nil, nil], script)
        }
    }

    func testStoppingTheBundledHubClearsItsStartFailureAndARemoteHubNeverShowsIt() async throws {
        let (supervisor, directory, _) = bundledHub()
        defer { supervisor.stop(); try? FileManager.default.removeItem(at: directory) }
        start(supervisor)
        try await eventually { supervisor.startFailure != nil }

        let store = StatusHubStore()
        store.saved = try HubPairing.parse("""
            {"name":"Remote router","hub":"\(String(repeating: "a", count: 64))","addresses":[]}
            """)
        let link = StatusHubLink()
        let connection = HubConnection(account: HubAccount(store: store), link: link)
        connection.expectsLocalManagedHub = true
        let model = ShellModel(testing: true, testingHubConnection: connection)
        model.localHubSupervisor = supervisor
        defer { connection.stop() }
        connection.start()
        XCTAssertFalse(connection.isLocalManaged)
        try assertHub(model, "idle", "connecting")
        link.event?(.offline)
        try assertHub(model, "idle", "offline")

        supervisor.stop()
        XCTAssertNil(supervisor.startFailure)
    }

    func testMCPNodeSaysWhyItIsOff() throws {
        let model = ShellModel(testing: true)
        func assertMCP(_ text: String, file: StaticString = #filePath, line: UInt = #line) throws {
            let snapshot = ConsoleSnapshotBuilder.build(model: model)
            let root = try XCTUnwrap(snapshot["root"] as? [String: Any], file: file, line: line)
            let node = try XCTUnwrap(find("surface.mcp", in: root), file: file, line: line)
            XCTAssertEqual(node["status"] as? String, "idle", file: file, line: line)
            XCTAssertEqual(node["subtitle"] as? String, text, file: file, line: line)
            XCTAssertEqual(node["description"] as? String, "\(text) · Sandboxed SoftmaxMCPHost adapter.",
                           file: file, line: line)
        }

        try assertMCP("Off — local MCP is disabled")
        // The test runner is not the signed app, so the installation check fails.
        model.mcpSettings.loadReviewInventory()
        try assertMCP("Off — a signed app and a pinned MCP runtime installation are required")
    }

    private func assertMCPState(_ model: ShellModel, _ status: String, _ text: String, note: String? = nil,
                                file: StaticString = #filePath, line: UInt = #line) throws {
        let snapshot = ConsoleSnapshotBuilder.build(model: model)
        let root = try XCTUnwrap(snapshot["root"] as? [String: Any], file: file, line: line)
        let node = try XCTUnwrap(find("surface.mcp", in: root), file: file, line: line)
        XCTAssertEqual(node["status"] as? String, status, file: file, line: line)
        XCTAssertEqual(node["subtitle"] as? String, text, file: file, line: line)
        XCTAssertEqual(node["note"] as? String, note, file: file, line: line)
        XCTAssertEqual(node["description"] as? String, "\(text) · Sandboxed SoftmaxMCPHost adapter.",
                       file: file, line: line)
    }

    func testMCPNodeShowsAFailedStartOrALostConnectionAsAnError() throws {
        let model = ShellModel(testing: true)
        let off = "Off — local MCP is disabled"
        let startup = "Off — MCP startup failed at review. Diagnostic category: mcp-startup. No access was retained."
        model.mcpSettings.fail(startup)
        try assertMCPState(model, "error", startup, note: startup)

        // Switching MCP off clears the failure.
        model.mcpSettings.shutdown()
        try assertMCPState(model, "idle", off)

        for lost in ["Off — MCP connection ended", "Off — MCP account status channel ended"] {
            model.mcpSettings.connectionEnded(lost, deadline: .max, runtimeTurnedOff: false)
            try assertMCPState(model, "error", lost, note: lost)
        }

        // A new check of the installation replaces the old failure with its own idle result.
        model.mcpSettings.loadReviewInventory()
        try assertMCPState(model, "idle", "Off — a signed app and a pinned MCP runtime installation are required")
    }

    func testMCPNodeStaysIdleWhenTheApprovalExpires() throws {
        let model = ShellModel(testing: true)
        model.mcpSettings.connectionEnded("Off — MCP connection ended", deadline: 0, runtimeTurnedOff: false)
        XCTAssertNil(model.mcpSettings.failure)
        try assertMCPState(model, "idle", "Off — finite MCP approval expired")
    }

    func testMCPNodeStaysIdleWhenTheAuthenticationIsCancelled() throws {
        let model = ShellModel(testing: true)
        let reason = "Off — MCP startup failed at ownerAuthentication. Diagnostic category: mcp-startup. No access was retained."
        for code in [LAError.Code.userCancel, .appCancel, .systemCancel] {
            model.mcpSettings.startEnded(LAError(code), reason: reason, runtimeTurnedOff: false)
            XCTAssertNil(model.mcpSettings.failure)
            try assertMCPState(model, "idle", "Off — local MCP is disabled")
        }
        // A refused authentication is a real failure.
        model.mcpSettings.startEnded(LAError(.authenticationFailed), reason: reason, runtimeTurnedOff: false)
        try assertMCPState(model, "error", reason, note: reason)
    }

    func testMCPNodeStaysIdleWhenTheRuntimeIsStoppedOrRestarted() throws {
        let model = ShellModel(testing: true)
        let off = "Off — local MCP is disabled"
        model.mcpSettings.connectionEnded("Off — MCP connection ended", deadline: .max, runtimeTurnedOff: true)
        try assertMCPState(model, "idle", off)
        model.mcpSettings.startEnded(CancellationError(), reason: "Off — MCP startup failed at review",
                                     runtimeTurnedOff: true)
        try assertMCPState(model, "idle", off)

        typealias Owner = MCPSettingsOwner
        // Stop, a Restart under way and a Restart that already finished.
        XCTAssertTrue(Owner.turnedOff(.stopped, transitioning: false, generationChanged: true))
        XCTAssertTrue(Owner.turnedOff(.stopped, transitioning: true, generationChanged: true))
        XCTAssertTrue(Owner.turnedOff(.running, transitioning: false, generationChanged: true))
        // An unchanged running runtime, or a faulted one, leaves a lost connection a failure.
        XCTAssertFalse(Owner.turnedOff(.running, transitioning: false, generationChanged: false))
        XCTAssertFalse(Owner.turnedOff(.error, transitioning: false, generationChanged: true))
    }

    func testScreenNodeNeedsBothTheOptInAndThePermission() {
        let cases: [(Bool, PermissionStatus, String, String)] = [
            (false, .granted, "idle", "capture off · permission: Granted"),
            (false, .notGranted, "idle", "capture off · permission: Not granted"),
            (false, .notDetermined, "idle", "capture off · permission: Not asked yet"),
            (false, .denied, "idle", "capture off · permission: Denied"),
            (false, .restricted, "idle", "capture off · permission: Restricted by macOS"),
            (false, .unknown, "idle", "capture off · permission: Unknown"),
            (true, .granted, "healthy", "capture on · permission: Granted"),
            (true, .notGranted, "idle", "capture on · permission: Not granted"),
            (true, .notDetermined, "idle", "capture on · permission: Not asked yet"),
            (true, .denied, "idle", "capture on · permission: Denied"),
            (true, .restricted, "idle", "capture on · permission: Restricted by macOS"),
            (true, .unknown, "idle", "capture on · permission: Unknown"),
        ]
        XCTAssertEqual(Set(cases.map { $0.1 }), Set(PermissionStatus.allCases))
        for (enabled, permission, status, subtitle) in cases {
            let node = ConsoleSnapshotBuilder.screenNode(captureEnabled: enabled, permission: permission.rawValue)
            XCTAssertEqual(node.status, status, subtitle)
            XCTAssertEqual(node.subtitle, subtitle)
            XCTAssertFalse(node.subtitle.contains("notGranted"), subtitle)
        }
    }

    func testScreenNodeFollowsTheAdapterThroughToggleAndTeardown() async throws {
        let model = ShellModel(testing: true)
        func assertScreen(_ enabled: Bool, file: StaticString = #filePath, line: UInt = #line) async throws {
            for _ in 0..<200 where model.screenCaptureEnabled != enabled {
                try await Task.sleep(for: .milliseconds(10))
            }
            let snapshot = ConsoleSnapshotBuilder.build(model: model)
            let root = try XCTUnwrap(snapshot["root"] as? [String: Any], file: file, line: line)
            let screen = try XCTUnwrap(find("surface.screen", in: root), file: file, line: line)
            // A testing shell never reads the real permission, so it cannot be healthy here.
            XCTAssertEqual(screen["status"] as? String, "idle", file: file, line: line)
            XCTAssertEqual(screen["subtitle"] as? String,
                           "capture \(enabled ? "on" : "off") · permission: Unknown", file: file, line: line)
        }

        model.observeScreenCapture()
        try await assertScreen(false)

        // The open Console pushes a new snapshot on the model's change notification.
        var changes = 0
        let observation = model.objectWillChange.sink { _ in changes += 1 }
        defer { observation.cancel() }

        await model.screenAdapter.setCaptureEnabled(true)
        try await assertScreen(true)
        XCTAssertGreaterThan(changes, 0)

        changes = 0
        await model.screenAdapter.setCaptureEnabled(false)
        try await assertScreen(false)
        XCTAssertGreaterThan(changes, 0)

        await model.screenAdapter.setCaptureEnabled(true)
        try await assertScreen(true)
        changes = 0
        await model.screenAdapter.shutdown()
        try await assertScreen(false)
        XCTAssertGreaterThan(changes, 0)
    }

    func testFaceNodeSaysWhyAnotherVoiceIsInUse() throws {
        let model = ShellModel(testing: true)
        model.talkState = .idle
        let what = "Voice capture, playback, and Babybear expression surface."
        func assertFace(_ notice: String?, file: StaticString = #filePath, line: UInt = #line) throws {
            let snapshot = ConsoleSnapshotBuilder.build(model: model)
            let root = try XCTUnwrap(snapshot["root"] as? [String: Any], file: file, line: line)
            let face = try XCTUnwrap(find("surface.face", in: root), file: file, line: line)
            XCTAssertEqual(face["status"] as? String, "healthy", file: file, line: line)
            XCTAssertEqual(face["note"] as? String, notice, file: file, line: line)
            XCTAssertEqual(face["description"] as? String, notice.map { "\($0) \(what)" } ?? what,
                           file: file, line: line)
        }

        model.preferredVoiceRoute = .openaiRealtime
        model.activeVoiceRoute = .localMac
        try assertFace(nil)

        model.voiceRouteReason = "hub_disconnected"
        try assertFace("On-device Mac speech is in use for now, because the router is offline.")

        model.activeVoiceRoute = .openaiRealtime
        model.voiceRouteReason = "provider_error"
        try assertFace("The last voice turn had a problem: the voice provider didn't respond.")

        model.voiceRouteReason = nil
        try assertFace(nil)
    }

    func testFaceNodeRunsOnlyDuringAVoiceTurn() throws {
        let expected: [AppState: String] = [
            .onboarding: "idle", .idle: "healthy", .listening: "running", .thinking: "running",
            .speaking: "running", .offline: "idle", .error: "error",
        ]
        let routes: [(VoiceRoute, String)] = [
            (.openaiRealtime, "OpenAI Realtime"), (.geminiLive, "Gemini Live"),
            (.localMac, "On-device Mac speech"), (.text, "Text only"),
        ]
        let internalNames = ["localMac", "local_mac", "openaiRealtime", "openai_realtime",
                             "geminiLive", "gemini_live"]
        let model = ShellModel(testing: true)
        for (route, label) in routes {
            model.activeVoiceRoute = route
            for talk in AppState.allCases {
                model.talkState = talk
                let snapshot = ConsoleSnapshotBuilder.build(model: model)
                let root = try XCTUnwrap(snapshot["root"] as? [String: Any])
                let face = try XCTUnwrap(find("surface.face", in: root))
                XCTAssertEqual(face["status"] as? String, expected[talk], talk.rawValue)
                let subtitle = try XCTUnwrap(face["subtitle"] as? String)
                XCTAssertEqual(subtitle, "\(label) · \(talk.rawValue)", talk.rawValue)
                for name in internalNames { XCTAssertFalse(subtitle.contains(name), subtitle) }
            }
        }
    }
}
