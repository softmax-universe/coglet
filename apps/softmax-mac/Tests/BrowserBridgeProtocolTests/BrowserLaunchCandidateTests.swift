import XCTest
#if canImport(SoftmaxBrowserKit)
import SoftmaxBrowserKit
#endif
#if canImport(SoftmaxBrowser)
import SoftmaxBrowser
#endif

/// Which browser a cold `browser.open` starts.
@MainActor
final class BrowserLaunchCandidateTests: XCTestCase {
    func testLaunchCandidateIsSwitchedOnInstalledAndAloneNotRunning() throws {
        let name = "browser-launch-test-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: name))
        defer { defaults.removePersistentDomain(forName: name) }
        let store = BrowserPolicyStore(defaults: defaults)
        store.enabledBrowsers = [.chrome, .brave]
        let trust = BrowserTrust(entries: [BrowserKind.chrome, .brave].map {
            BrowserTrustEntry(kind: $0, displayName: $0.rawValue, bundleID: "com.example.\($0.rawValue)",
                              teamID: "ZZZZZ99999", extensionID: String(repeating: "a", count: 32),
                              supportDirectory: "Fixture/\($0.rawValue)")
        })
        let service = BrowserBridgeService(store: store, trust: trust, isInstalled: { $0.kind == .brave })
        XCTAssertEqual(service.launchCandidate(isRunning: { _ in false })?.kind, .brave)
        XCTAssertNil(service.launchCandidate(isRunning: { $0.kind == .chrome }))
        let preview = BrowserBridgeService(store: store, trust: trust, permitsConnections: false,
                                           isInstalled: { _ in true })
        XCTAssertNil(preview.launchCandidate(isRunning: { _ in false }))
        store.enabledBrowsers = []
        let off = BrowserBridgeService(store: store, trust: trust, isInstalled: { _ in true })
        XCTAssertNil(off.launchCandidate(isRunning: { _ in false }))
    }
}
