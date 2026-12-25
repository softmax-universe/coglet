import WebKit
import XCTest
@testable import Softmax

/// The real Console page offers an action only while the host can carry it out, and none for a file.
@MainActor
final class ConsoleOfferedActionsTests: XCTestCase {
    private final class Dispatcher: ConsoleOperatorDispatcher {
        func perform(_ command: ConsoleOperatorCommand) async throws {}
    }

    private let grants = ConsoleOperatorAuthority(nodes: [
        "Softmax.Runtime.Host": .init(eventTypes: ["host.ping"], sessionIDs: ["s-1"]),
    ])
    private let inspection = ConsoleInspectionAuthority(nodes: [
        "Softmax.Runtime.Host": .init(memoryQuery: true),
    ])
    private let nothing = #"{"onJoinSession":false,"onQueryMemories":false,"onSendEvent":false}"#
    private let everything = #"{"onJoinSession":true,"onQueryMemories":true,"onSendEvent":true}"#

    func testEachActionNeedsItsGrantAndItsOwner() {
        let controller = ConsoleWindowController(model: ShellModel(testing: true), onVisibilityChanged: {})
        let dispatcher = Dispatcher()
        let provider = InspectionSpy()
        defer { withExtendedLifetime((dispatcher, provider)) {} }
        XCTAssertEqual(controller.offeredActionsJSON, nothing)

        controller.operatorAuthority = grants
        controller.inspectionAuthority = inspection
        XCTAssertEqual(controller.offeredActionsJSON, nothing, "grants with nobody to carry them out")

        controller.operatorDispatcher = dispatcher
        controller.inspectionProvider = provider
        XCTAssertEqual(controller.offeredActionsJSON, everything)

        controller.operatorAuthority = .none
        controller.inspectionAuthority = .none
        XCTAssertEqual(controller.offeredActionsJSON, nothing, "owners without grants")
    }

    func testPageOffersOnlyWhatCanWorkAndNothingForAFile() async throws {
        let controller = ConsoleWindowController(model: ShellModel(testing: true), onVisibilityChanged: {})
        let dispatcher = Dispatcher()
        let provider = InspectionSpy()
        // The controller holds both weakly.
        defer { withExtendedLifetime((dispatcher, provider)) {} }
        controller.show()
        defer { controller.window?.close() }
        let webView = try XCTUnwrap(controller.window?.contentView as? WKWebView)
        try await waitUntil("first snapshot") { controller.isPageReady && controller.lastPushed != nil }

        try await expectControls(webView, offered: false, "no grants")

        controller.operatorAuthority = grants
        controller.operatorDispatcher = dispatcher
        controller.inspectionAuthority = inspection
        controller.inspectionProvider = provider
        try await expectControls(webView, offered: true, "with grants")

        // Paused, then a file with the scope of the live snapshot: it is shown all the same.
        try await run(webView, "document.querySelector('.obs-topbar > button[aria-pressed]').click()")
        try await importFile(webView, """
            {"scope":"softmax-mac","root":{"id":"softmax","label":"Softmax","kind":"cogent","children":[
             {"id":"coglet.host","label":"From a file","segment":"Host","kind":"coglet",
              "ioContract":{"requests":[{"name":"file.ping"}]},"sessions":[{"id":"f-1"}]}]}}
            """)
        try await waitUntilPage(webView, "the file",
                                "document.querySelector('[data-node-id=\"coglet.host\"]')?.textContent.includes('From a file') === true")
        try await waitUntilPage(webView, "no Live button",
                                "document.querySelector('.obs-topbar > button[aria-pressed]').hidden")
        try await expectControls(webView, offered: false, "a file")

        try await importFile(webView, "{not json")
        try await waitUntilPage(webView, "not JSON",
                                "document.querySelector('.obs-error-banner')?.textContent === 'The file is not JSON'")
        try await importFile(webView, String(repeating: " ", count: 2 * 1024 * 1024 + 1))
        try await waitUntilPage(webView, "too large",
                                "document.querySelector('.obs-error-banner')?.textContent === 'The file is over 2 MiB'")

        try await run(webView, "document.getElementById('live-btn').click()")
        try await waitUntilPage(webView, "Live button back", """
            (() => { const b = document.querySelector('.obs-topbar > button[aria-pressed]');
              return !b.hidden && b.getAttribute('aria-pressed') === 'true'; })()
            """)
        try await expectControls(webView, offered: true, "live again")

        controller.operatorDispatcher = nil
        controller.inspectionProvider = nil
        try await expectControls(webView, offered: false, "owners gone")
    }

    /// A runtime stop and start change the generation, not what a person is looking at.
    func testNewRuntimeGenerationKeepsTheSelectionAndDropsOldAnswers() async throws {
        let model = ShellModel(testing: true)
        let controller = ConsoleWindowController(model: model, onVisibilityChanged: {})
        let provider = InspectionSpy()
        defer { withExtendedLifetime(provider) {} }
        controller.show()
        defer { controller.window?.close() }
        let webView = try XCTUnwrap(controller.window?.contentView as? WKWebView)
        try await waitUntil("first snapshot") { controller.isPageReady && controller.lastPushed != nil }
        controller.inspectionAuthority = inspection
        controller.inspectionProvider = provider
        // The Memories tab of the runtime host, with an answered query.
        try await waitUntilPage(webView, "query form", """
            (() => {
              const view = document.querySelector('.obs-view-toggle');
              if (view.textContent === 'Map') view.click();
              if (!document.querySelector('.obs-panel:not([hidden])')) document.querySelector('g.node-box[data-node-id="coglet.host"]')
                ?.dispatchEvent(new MouseEvent('click', { bubbles: true }));
              document.querySelector('.obs-panel:not([hidden]) [data-tab="memories"]')?.click();
              return !!document.querySelector('.obs-panel .memories-panel form');
            })()
            """)
        try await run(webView, "document.querySelector('.obs-panel .memories-panel button').click()")
        let answers = "document.querySelectorAll('.obs-panel .memories-panel article').length"
        try await waitUntilPage(webView, "an answer", "\(answers) === 1")

        let generation = model.runtime.generation
        await model.runtime.stop()
        XCTAssertNotEqual(model.runtime.generation, generation)
        try await waitUntilPage(webView, "old answer gone", "\(answers) === 0")
        try await waitUntilPage(webView, "still selected", """
            document.querySelector('.obs-panel:not([hidden]) .sp-address')?.textContent.endsWith('Host') === true
              && document.querySelector('.obs-panel [data-tab="memories"]').getAttribute('aria-selected') === 'true'
            """)
    }

    /// Opens the details of the runtime host on the map, then looks for the three controls.
    private func expectControls(_ webView: WKWebView, offered: Bool, _ what: String) async throws {
        try await waitUntilPage(webView, "\(what): details", """
            (() => {
              const view = document.querySelector('.obs-view-toggle');
              if (view.textContent === 'Map') view.click();
              const open = () => document.querySelector('.obs-panel:not([hidden]) .sp-address')?.textContent.endsWith('Host');
              if (!open()) document.querySelector('g.node-box[data-node-id="coglet.host"]')
                ?.dispatchEvent(new MouseEvent('click', { bubbles: true }));
              if (!open()) return false;
              document.querySelector('.obs-panel [data-tab="memories"]').click();
              return true;
            })()
            """)
        let found = try await webView.evaluateJavaScript("""
            [!!document.querySelector('.obs-panel .send-event'),
             [...document.querySelectorAll('.obs-panel .sp-actions button')].some(b => b.textContent.startsWith('Join Session')),
             !!document.querySelector('.obs-panel .memories-panel form')]
            """) as? [Bool]
        XCTAssertEqual(found, [offered, offered, offered], what)
    }

    private func importFile(_ webView: WKWebView, _ text: String) async throws {
        let literal = String(decoding: try JSONEncoder().encode(text), as: UTF8.self)
        try await run(webView, """
            { const files = new DataTransfer(); files.items.add(new File([\(literal)], 'snapshot.json'));
              const input = document.getElementById('import-file'); input.files = files.files;
              input.dispatchEvent(new Event('change')); }
            """)
    }

    private func run(_ webView: WKWebView, _ script: String) async throws {
        _ = try await webView.evaluateJavaScript("\(script); true")
    }

    private func waitUntilPage(_ webView: WKWebView, _ what: String, _ script: String) async throws {
        try await waitUntil(what) { (try? await webView.evaluateJavaScript(script)) as? Bool == true }
    }

    private struct TimedOut: Error { let what: String }

    private func waitUntil(_ what: String, _ condition: () async -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(20)
        while await !condition() {
            guard ContinuousClock.now < deadline else { throw TimedOut(what: what) }
            try await Task.sleep(for: .milliseconds(100))
        }
    }
}
