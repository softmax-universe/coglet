import XCTest
import AppKit
#if canImport(SoftmaxBrowser)
@testable import SoftmaxBrowser
#endif

/// Real AppKit windows and button actions, not signed-browser/extension proof.
final class NativeBrowserConsentTests: XCTestCase {
    func testDecisionCancellationBeforeRegistrationCannotBeApprovedLater() async {
        let decision = BrowserConsentDecision()
        decision.resolve(false)
        decision.resolve(true)
        let result = await withCheckedContinuation { decision.install($0) }
        XCTAssertFalse(result)
        XCTAssertFalse(decision.isPending)
    }

    func testDecisionCancellationAfterRegistrationIsSingleAssignment() async {
        let decision = BrowserConsentDecision()
        let result = await withCheckedContinuation { continuation in
            decision.install(continuation)
            decision.resolve(false)
            decision.resolve(true)
            decision.resolve(false)
        }
        XCTAssertFalse(result)
    }

    @MainActor
    private func request() -> BrowserConsentRequest {
        BrowserConsentRequest(summary: "Native consent protocol test; no external action", origin: "https://example.invalid",
                              target: "Fixture control", action: "test consent", taskLabel: "Protocol test", cogletID: "fixture")
    }

    @MainActor
    private func visibleCard() -> NSWindow? {
        NSApp.windows.first { $0.identifier?.rawValue == "softmax.browser.consent" && $0.isVisible }
    }

    @MainActor
    private func waitForCard() async throws -> NSWindow {
        for _ in 0..<100 {
            if let window = visibleCard() { return window }
            try await Task.sleep(for: .milliseconds(10))
        }
        XCTFail("modeless native confirmation card did not appear")
        throw CancellationError()
    }

    @MainActor
    func testNativeCardIsModelessAndKillDismissesItWithoutAResponse() async throws {
        _ = NSApplication.shared
        let presenter = NativeBrowserConsentPresenter()
        let request = request()
        let result = Task { await presenter.requestConsent(request) }
        defer { result.cancel() }
        _ = try await waitForCard() // MainActor keeps running while consent is pending.
        await presenter.cancelAll()
        let approved = await result.value
        XCTAssertFalse(approved)
        XCTAssertNil(visibleCard())
    }

    @MainActor
    func testShownNativeCardFloatsAcrossSpacesIncludingFullScreen() async throws {
        _ = NSApplication.shared
        let presenter = NativeBrowserConsentPresenter()
        let request = request()
        let result = Task { await presenter.requestConsent(request) }
        defer { result.cancel() }
        let window = try await waitForCard()
        XCTAssertEqual(window.level, .floating)
        XCTAssertTrue(window.collectionBehavior.contains(.canJoinAllSpaces))
        XCTAssertTrue(window.collectionBehavior.contains(.fullScreenAuxiliary))
        XCTAssertFalse(window.collectionBehavior.contains(.moveToActiveSpace))
        await presenter.cancelAll()
        let approved = await result.value
        XCTAssertFalse(approved)
        XCTAssertNil(visibleCard())
    }

    @MainActor
    func testNativeCardRequiresAllowButtonAndReturnDefaultsToCancel() async throws {
        _ = NSApplication.shared
        let presenter = NativeBrowserConsentPresenter()
        let request = request()
        let result = Task { await presenter.requestConsent(request) }
        defer { result.cancel() }
        let window = try await waitForCard()
        func buttons(_ view: NSView) -> [NSButton] {
            (view as? NSButton).map { [$0] } ?? view.subviews.flatMap(buttons)
        }
        let controls = window.contentView.map(buttons) ?? []
        let cancel = try XCTUnwrap(controls.first { $0.title == "Cancel" })
        let allow = try XCTUnwrap(controls.first { $0.title == "Allow once" })
        XCTAssertEqual(cancel.keyEquivalent, "\r")
        XCTAssertEqual(allow.keyEquivalent, "")
        allow.performClick(nil)
        let approved = await result.value
        XCTAssertTrue(approved)
        XCTAssertNil(visibleCard())
    }

    @MainActor
    func testReadingCardSaysThatItCoversTheTask() async throws {
        _ = NSApplication.shared
        let presenter = NativeBrowserConsentPresenter()
        let request = BrowserConsentRequest(summary: "see cookie names", origin: "2 allowed sites", target: "https://a.example, https://b.example",
                                            action: "list your cookies", taskLabel: nil, cogletID: "fixture", coversTask: true)
        let result = Task { await presenter.requestConsent(request) }
        defer { result.cancel() }
        let window = try await waitForCard()
        func views(_ view: NSView) -> [NSView] { [view] + view.subviews.flatMap(views) }
        let all = window.contentView.map(views) ?? []
        let text = all.compactMap { ($0 as? NSTextField)?.stringValue }.joined(separator: "\n")
        XCTAssertTrue(text.contains("until this task ends"), text)
        XCTAssertTrue(text.contains("https://a.example, https://b.example"), text)
        XCTAssertTrue(text.contains("The coglet can see cookie names on these sites"), text)
        XCTAssertNil(all.first { ($0 as? NSButton)?.title == "Allow once" })
        let allow = try XCTUnwrap(all.compactMap { $0 as? NSButton }.first { $0.title == "Allow for this task" })
        XCTAssertEqual(allow.keyEquivalent, "")
        allow.performClick(nil)
        let approved = await result.value
        XCTAssertTrue(approved)
    }

    @MainActor
    func testAScriptsCardShowsAllOfItsCode() async throws {
        _ = NSApplication.shared
        let presenter = NativeBrowserConsentPresenter()
        let code = "// Sorts the list.\n" + (1...200).map { "step(\($0));" }.joined(separator: "\n")
        var request = request()
        request.script = code
        let shown = request
        let result = Task { await presenter.requestConsent(shown) }
        defer { result.cancel() }
        let window = try await waitForCard()
        func views(_ view: NSView) -> [NSView] { [view] + view.subviews.flatMap(views) }
        let all = window.contentView.map(views) ?? []
        let text = all.compactMap { ($0 as? NSTextField)?.stringValue }.joined(separator: "\n")
        XCTAssertTrue(text.contains("run this script on https://example.invalid"), text)
        let script = try XCTUnwrap(all.compactMap { $0 as? NSTextView }.first { $0.accessibilityIdentifier() == "softmax.browser.consent.script" })
        XCTAssertEqual(script.string, code)
        XCTAssertFalse(script.isEditable)
        XCTAssertGreaterThan(try XCTUnwrap(script.enclosingScrollView).frame.height, 200)
        let allow = try XCTUnwrap(all.compactMap { $0 as? NSButton }.first { $0.title == "Allow once" })
        XCTAssertEqual(allow.keyEquivalent, "")
        allow.performClick(nil)
        let approved = await result.value
        XCTAssertTrue(approved)
    }

    @MainActor
    func testClosingNativeCardDeclinesWithoutLeavingAWindow() async throws {
        _ = NSApplication.shared
        let presenter = NativeBrowserConsentPresenter()
        let request = request()
        let result = Task { await presenter.requestConsent(request) }
        defer { result.cancel() }
        let window = try await waitForCard()
        window.performClose(nil)
        let approved = await result.value
        XCTAssertFalse(approved)
        XCTAssertNil(visibleCard())
    }

    @MainActor
    func testAlreadyCancelledRequestCannotLeaveALateCard() async {
        _ = NSApplication.shared
        let presenter = NativeBrowserConsentPresenter()
        let request = request()
        let result = Task { await presenter.requestConsent(request) }
        defer { result.cancel() }
        result.cancel()
        let approved = await result.value
        XCTAssertFalse(approved)
        await Task.yield()
        XCTAssertNil(visibleCard())
    }
}
