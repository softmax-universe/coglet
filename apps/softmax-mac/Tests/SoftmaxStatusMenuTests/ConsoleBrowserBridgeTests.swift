import Combine
import XCTest
@testable import Softmax

/// Passes as a signed build, so only the run directory decides whether the server starts.
private struct SignedVerifier: CodeSigningVerifier {
    func selfTeamID() -> String? { "ABCDE12345" }
    func verify(peer: PeerIdentity, requirement: CodeRequirement) throws {}
}

/// A bridge server that could not start must not read as waiting for the extension.
@MainActor
final class ConsoleBrowserBridgeTests: XCTestCase {
    private let trust = BrowserTrust(entries: [
        BrowserTrustEntry(kind: .chrome, displayName: "Fixture Chrome", bundleID: "com.example.Browser",
                          teamID: "ZZZZZ99999", extensionID: String(repeating: "a", count: 32),
                          supportDirectory: "Fixture/Chrome")
    ])
    private let what = "Authenticated browser extension surface bridge."
    private let reason = "The browser bridge could not start, so no extension can connect."

    /// A shell whose real bridge service cannot start its server while a file sits where its
    /// run directory belongs.
    private func withBlockedBridge(enabled: Set<BrowserKind>,
                                   _ test: (ShellModel, URL) throws -> Void) throws {
        let directory = URL(fileURLWithPath: NSTemporaryDirectory(), isDirectory: true)
            .appendingPathComponent("cbb-\(UUID().uuidString.prefix(8))", isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let suite = "ConsoleBrowserBridgeTests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let store = BrowserPolicyStore(defaults: defaults)
        if !enabled.isEmpty { store.enabledBrowsers = enabled }
        let blocker = directory.appendingPathComponent("r")
        try Data().write(to: blocker)
        let service = BrowserBridgeService(store: store, trust: trust, verifier: SignedVerifier(),
            runDirectory: BrowserRunDirectory(url: blocker),
            manifestInstaller: BrowserManifestInstaller(applicationSupport: directory,
                hostExecutable: directory.appendingPathComponent("SoftmaxBrowserHost")),
            isInstalled: { _ in true })
        defer { service.shutdown() }
        try test(ShellModel(testing: true, testingBrowserService: service), blocker)
    }

    private func browserNode(_ model: ShellModel) throws -> [String: Any] {
        var nodes = [try XCTUnwrap(ConsoleSnapshotBuilder.build(model: model)["root"] as? [String: Any])]
        while let node = nodes.popLast() {
            if node["id"] as? String == "surface.browser" { return node }
            nodes += node["children"] as? [[String: Any]] ?? []
        }
        return try XCTUnwrap(nil as [String: Any]?, "no browser node")
    }

    private func assertNode(_ model: ShellModel, _ status: String, _ subtitle: String, note: String? = nil,
                            file: StaticString = #filePath, line: UInt = #line) throws {
        let node = try browserNode(model)
        XCTAssertEqual(node["status"] as? String, status, file: file, line: line)
        XCTAssertEqual(node["subtitle"] as? String, subtitle, file: file, line: line)
        XCTAssertEqual(node["note"] as? String, note, file: file, line: line)
        XCTAssertEqual(node["description"] as? String, note.map { "\($0) · \(what)" } ?? what,
                       file: file, line: line)
    }

    func testServerThatCannotStartNeedsAttentionUntilItStarts() throws {
        try withBlockedBridge(enabled: [.chrome]) { model, blocker in
            XCTAssertFalse(model.browserBridgeFailed)
            XCTAssertFalse(model.browserServiceCreated, "reading the state must not create the service")
            let service = model.browserService
            var changes = 0
            let observation = model.objectWillChange.sink { _ in changes += 1 }
            defer { observation.cancel() }

            service.pairOrResume()
            XCTAssertGreaterThan(changes, 0, "the open Console needs a new snapshot")
            try assertNode(model, "attention", "bridge is off", note: reason)
            // The path is in no part of the node, whatever the error said.
            let text = String(decoding: try JSONSerialization.data(withJSONObject: browserNode(model)), as: UTF8.self)
            XCTAssertFalse(text.contains(blocker.deletingLastPathComponent().lastPathComponent))

            try FileManager.default.removeItem(at: blocker)
            changes = 0
            service.pairOrResume()
            XCTAssertGreaterThan(changes, 0)
            try assertNode(model, "idle", "waiting for the extension")
        }
    }

    func testSwitchingTheLastBrowserOffClearsTheFailure() throws {
        try withBlockedBridge(enabled: [.chrome]) { model, _ in
            model.browserService.pairOrResume()
            try assertNode(model, "attention", "bridge is off", note: reason)
            model.browserService.disable(.chrome)
            try assertNode(model, "idle", "off")
        }
    }

    func testNoEnabledBrowserIsOffEvenWhenTheServerCannotStart() throws {
        try withBlockedBridge(enabled: []) { model, _ in
            // Pairing by itself and the switch in Settings both fail, and leave nothing enabled.
            model.browserService.pairOrResume()
            try assertNode(model, "idle", "off")
            model.browserService.enable(.chrome)
            XCTAssertNotNil(model.browserService.message)
            try assertNode(model, "idle", "off")
        }
    }
}
