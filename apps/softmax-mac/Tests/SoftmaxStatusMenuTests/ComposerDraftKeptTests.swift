import AppKit
import CogletTypes
import SoftmaxAppSurface
import XCTest
@testable import SoftmaxCore
@testable import Softmax

@MainActor
private final class DraftTestStore: HubStore {
    func loadKey() throws -> Data? { Data(repeating: 1, count: 32) }
    func saveKey(_ value: Data) throws { XCTFail("Unexpected identity write") }
    func deleteKey() throws { XCTFail("Unexpected identity deletion") }
    func loadHub() throws -> HubPairing? { nil }
    func saveHub(_ value: HubPairing?) throws { XCTFail("Managed pairing must not be persisted") }
}

@MainActor
private final class DraftTestLink: ConversationHubLink {
    let conversationSupported = true
    var onConversation: ((HubConversationEvent) -> Void)?
    private var event: ((HubLinkEvent) -> Void)?
    private(set) var texts: [String] = []
    var failTurns = false
    func start(key: Data, event: @escaping (HubLinkEvent) -> Void) throws {
        self.event = event
        event(.ready(device: String(repeating: "b", count: 64)))
    }
    func connect(_ pairing: HubPairing) throws { event?(.connected) }
    func stop() { event = nil }
    func conversationTurn(text: String, turnID: String, source: ConversationSource) throws {
        if failTurns { throw HubError.unavailable }
        texts.append(text)
    }
    func conversationCancel(turnID: String) throws {}
}

@MainActor
final class ComposerDraftKeptTests: XCTestCase {
    func testDraftSurvivesClosingAndTheHaloAndIsEmptyAfterSending() async throws {
        _ = NSApplication.shared
        let link = DraftTestLink()
        let connection = HubConnection(account: HubAccount(store: DraftTestStore()), link: link)
        connection.setLocalManagedPairing(try HubPairing.parse("""
            {"name":"Local router","hub":"\(String(repeating: "a", count: 64))","addresses":[]}
            """))
        connection.start()
        defer { connection.stop() }
        let model = ShellModel(testing: true, testingHubConnection: connection)
        let overlay = OrbOverlay(model: model)
        overlay.conversationAnchor = { CGRect(x: 400, y: 300, width: 68, height: 68) }
        model.appSurfaceRoute = { [weak overlay] window in
            guard window == "chat", let presentation = overlay?.bubble.presentation else { return nil }
            return presentation == .halo ? "voice" : "chat"
        }
        model.appInteractionAllowed = { $0 == "chat" }
        defer { overlay.dismissChat() }

        overlay.showChat(voice: false, typing: true, activate: false)
        let panel = try XCTUnwrap(NSApp.windows.first { $0.identifier?.rawValue == "softmax.chat" && $0.isVisible })
        func find(in view: NSView) -> NSTextView? {
            if let text = view as? NSTextView { return text }
            return view.subviews.lazy.compactMap { find(in: $0) }.first
        }
        func editor() -> NSTextView? { panel.contentView.flatMap { find(in: $0) } }
        func eventually(_ what: String, until ready: () -> Bool) async throws {
            for _ in 0..<200 {
                panel.contentView?.layoutSubtreeIfNeeded()
                if ready() { return }
                try await Task.sleep(for: .milliseconds(10))
            }
            XCTFail("Timed out waiting for \(what)")
        }
        func type(_ value: String) throws {
            let text = try XCTUnwrap(editor())
            text.string = value
            text.delegate?.textDidChange?(Notification(name: NSText.didChangeNotification, object: text))
        }
        func pressReturn() throws {
            let text = try XCTUnwrap(editor())
            _ = text.delegate?.textView?(text, doCommandBy: #selector(NSResponder.insertNewline(_:)))
        }
        func controlValue() throws -> String? {
            func field(_ name: String, _ value: CBORValue?) -> CBORValue? {
                guard case .map(let fields)? = value else { return nil }
                return fields.first { $0.key == name }?.value
            }
            let page = try model.appControls.page(window: "chat", limit: 128)
            guard case .array(let controls)? = field("controls", page),
                  let draft = controls.first(where: { field("id", $0) == .text("chat.draft") }),
                  case .text(let text)? = field("value", field("value", draft)) else { return nil }
            return text
        }
        func expectDraft(_ expected: String, _ when: String) async throws {
            try await eventually("the composer \(when)") { editor()?.string == expected }
            try await eventually("chat.draft \(when)") { (try? controlValue()) == expected }
        }

        try await eventually("the composer") { editor() != nil }
        try type("Half a message")
        try await expectDraft("Half a message", "after typing")

        overlay.dismissChat()
        try await eventually("the closed composer to go away") { editor() == nil }
        overlay.showChat(voice: false, typing: true, activate: false)
        try await expectDraft("Half a message", "after reopening")

        overlay.toggleHalo()
        XCTAssertEqual(overlay.bubble.presentation, .halo)
        try await eventually("the halo to replace the composer") { editor() == nil }
        overlay.showChat(voice: false, typing: true, activate: false)
        try await expectDraft("Half a message", "after the halo")

        try await eventually("chat.draft to be registered") { (try? controlValue()) != nil }
        let request = try model.appControls.prepare(.map([
            .init("control", .text("chat.draft")), .init("value", .text("Typed by app control")),
            .init("verb", .text("type_text")), .init("window", .text("chat")),
        ]), sensitive: false)
        try model.appControls.perform(request, authorized: { true })
        try await expectDraft("Typed by app control", "after type_text")

        link.failTurns = true
        try pressReturn()
        try await eventually("the failed send") { model.textSendError != nil && !model.sendingText }
        try await expectDraft("Typed by app control", "after a failed send")

        link.failTurns = false
        try pressReturn()
        try await eventually("the send") { !link.texts.isEmpty && !model.sendingText }
        XCTAssertEqual(link.texts, ["Typed by app control"])
        try await expectDraft("", "after sending")
        overlay.dismissChat()
        try await eventually("the closed composer to go away") { editor() == nil }
        overlay.showChat(voice: false, typing: true, activate: false)
        try await expectDraft("", "after reopening a sent draft")
    }
}
