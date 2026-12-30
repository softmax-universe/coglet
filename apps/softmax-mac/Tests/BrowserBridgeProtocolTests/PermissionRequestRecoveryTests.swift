import AppKit
import XCTest
#if canImport(SoftmaxBrowser)
import SoftmaxBrowser
#endif

@MainActor
final class PermissionRequestRecoveryTests: XCTestCase {
    private func window() -> NSWindow? {
        NSApp.windows.first { $0.isVisible && $0.identifier?.rawValue == "softmax.blocked.no_accessibility" }
    }
    private func buttons(_ view: NSView) -> [NSButton] {
        (view as? NSButton).map { [$0] } ?? view.subviews.flatMap(buttons)
    }
    private func click(_ title: String) throws {
        let content = try XCTUnwrap(window()?.contentView)
        try XCTUnwrap(buttons(content).first { $0.title == title }).performClick(nil)
    }
    private func settle() async throws { try await Task.sleep(for: .milliseconds(80)) }
    /// The grant is polled, and a loaded runner can wake the poller after a fixed wait has
    /// ended. So wait for what it does, and assert on that afterwards.
    private func eventually(_ condition: () -> Bool) async throws {
        for _ in 0..<500 {
            if condition() { return }
            try await Task.sleep(for: .milliseconds(10))
        }
    }

    func testClickWaitsForGrantThenSendsOnlyOriginalWordsOnce() async throws {
        _ = NSApplication.shared
        let recovery = PermissionRequestRecovery(notices: BlockedNoticePresenter(), interval: .milliseconds(10))
        defer { recovery.dismiss() }
        var opens = 0, granted = false
        var requests: [String] = []
        recovery.show(.noAccessibility, turn: "a", request: "move my windows", eligible: { true },
            openPermission: { opens += 1 }, isGranted: { granted }, continueRequest: { requests.append($0) })
        XCTAssertEqual(opens, 0)
        try click("Open Accessibility Settings")
        try await settle()
        XCTAssertEqual(opens, 1)
        XCTAssertTrue(requests.isEmpty)
        granted = true
        try await eventually { !requests.isEmpty }
        XCTAssertEqual(requests, ["move my windows"])
        try await settle()
        XCTAssertEqual(requests.count, 1)
        recovery.show(.noAccessibility, turn: "a", request: "move my windows", eligible: { true },
            openPermission: { XCTFail("same turn") }, isGranted: { true }, continueRequest: { _ in XCTFail("same turn") })
        XCTAssertNil(window())
    }

    func testNormalCompletionBeforeClickOrGrantKeepsRecoveryEligible() async throws {
        _ = NSApplication.shared
        for completesBeforeClick in [true, false] {
            let recovery = PermissionRequestRecovery(notices: BlockedNoticePresenter(), interval: .milliseconds(10))
            var currentTurn: String? = "refused"
            var opens = 0, granted = false
            var requests: [String] = []
            recovery.show(.noAccessibility, turn: "refused", request: "move my windows",
                eligible: { PermissionRecoveryEligibility.allows(refusedTurn: "refused", currentTurn: currentTurn) },
                openPermission: { opens += 1 }, isGranted: { granted }, continueRequest: { requests.append($0) })
            // HubConversationPlayback clears this on normal completion. Use the
            // production predicate, not a constant eligibility test double.
            if completesBeforeClick { currentTurn = nil }
            try click("Open Accessibility Settings")
            currentTurn = nil
            try await settle()
            XCTAssertEqual(opens, 1)
            XCTAssertTrue(requests.isEmpty)
            granted = true
            try await eventually { !requests.isEmpty }
            try await settle()
            XCTAssertEqual(requests, ["move my windows"])
            recovery.dismiss()
        }
    }

    func testManualSettingsActionSurvivesNormalCompletion() throws {
        _ = NSApplication.shared
        let recovery = PermissionRequestRecovery(notices: BlockedNoticePresenter())
        defer { recovery.dismiss() }
        var currentTurn: String? = "refused"
        var opens = 0
        recovery.show(.noAccessibility, turn: "refused", request: nil,
            eligible: { PermissionRecoveryEligibility.allows(refusedTurn: "refused", currentTurn: currentTurn) },
            openPermission: { opens += 1 }, isGranted: { true }, continueRequest: { _ in XCTFail() })
        currentTurn = nil
        try click("Open Accessibility Settings")
        XCTAssertEqual(opens, 1)
    }

    func testDifferentTurnIsNotEligibleEvenAfterItCompletes() async throws {
        _ = NSApplication.shared
        let recovery = PermissionRequestRecovery(notices: BlockedNoticePresenter(), interval: .milliseconds(10))
        defer { recovery.dismiss() }
        var currentTurn: String? = "refused", granted = false
        recovery.show(.noAccessibility, turn: "refused", request: "words",
            eligible: { PermissionRecoveryEligibility.allows(refusedTurn: "refused", currentTurn: currentTurn) },
            openPermission: {}, isGranted: { granted }, continueRequest: { _ in XCTFail("superseded") })
        try click("Open Accessibility Settings")
        currentTurn = "proactive"
        // Native new-request/proactive ingress dismisses synchronously, so even
        // completion before the next polling tick cannot revive the old request.
        recovery.dismiss()
        currentTurn = nil
        granted = true
        try await settle()
    }

    func testNotNowCloseAndTimeoutNeverOpenOrContinue() async throws {
        _ = NSApplication.shared
        for mode in ["Not now", "close", "timeout"] {
            let recovery = PermissionRequestRecovery(notices: BlockedNoticePresenter(timeout: .milliseconds(20)))
            recovery.show(.noAccessibility, turn: mode, request: "words", eligible: { true },
                openPermission: { XCTFail("no permission action") }, isGranted: { true },
                continueRequest: { _ in XCTFail("no continuation") })
            if mode == "Not now" { try click(mode) }
            if mode == "close" { try XCTUnwrap(window()).performClose(nil) }
            try await settle()
            XCTAssertNil(window())
            recovery.dismiss()
        }
    }

    func testStopSupersessionDisconnectAndGrantTimeoutDoNotContinue() async throws {
        _ = NSApplication.shared
        for mode in ["stop", "superseded", "disconnect", "timeout"] {
            let recovery = PermissionRequestRecovery(notices: BlockedNoticePresenter(),
                timeout: .milliseconds(30), interval: .milliseconds(10))
            var eligible = true, granted = false
            recovery.show(.noAccessibility, turn: mode, request: "words", eligible: { eligible },
                openPermission: {}, isGranted: { granted }, continueRequest: { _ in XCTFail(mode) })
            try click("Open Accessibility Settings")
            if mode == "stop" { recovery.dismiss() }
            if mode == "superseded" || mode == "disconnect" { eligible = false }
            try await settle()
            granted = true
            try await settle()
            recovery.dismiss()
        }
    }

    func testMissingWordsKeepManualActionAndStaleClickDoesNothing() throws {
        _ = NSApplication.shared
        let recovery = PermissionRequestRecovery(notices: BlockedNoticePresenter())
        defer { recovery.dismiss() }
        var eligible = true, opens = 0
        recovery.show(.noAccessibility, turn: "a", request: nil, eligible: { true },
            openPermission: { opens += 1 }, isGranted: { true }, continueRequest: { _ in XCTFail() })
        try click("Open Accessibility Settings")
        XCTAssertEqual(opens, 1)
        XCTAssertNil(window())
        recovery.show(.noAccessibility, turn: "b", request: "words", eligible: { eligible },
            openPermission: { XCTFail() }, isGranted: { true }, continueRequest: { _ in XCTFail() })
        eligible = false
        try click("Open Accessibility Settings")
    }
}
