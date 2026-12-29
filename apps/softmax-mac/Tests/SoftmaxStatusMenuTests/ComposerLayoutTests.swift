import AppKit
@testable import SoftmaxCore
import SwiftUI
import XCTest
@testable import Softmax

@MainActor
private final class ComposerLayoutStore: HubStore {
    func loadKey() throws -> Data? { Data(repeating: 1, count: 32) }
    func saveKey(_ value: Data) throws { XCTFail("Unexpected identity write") }
    func deleteKey() throws { XCTFail("Unexpected identity deletion") }
    func loadHub() throws -> HubPairing? { nil }
    func saveHub(_ value: HubPairing?) throws { XCTFail("Managed pairing must not be persisted") }
}

@MainActor
private final class ComposerLayoutLink: ConversationHubLink {
    let conversationSupported: Bool
    var onConversation: ((HubConversationEvent) -> Void)?
    private var event: ((HubLinkEvent) -> Void)?
    init(conversationSupported: Bool) { self.conversationSupported = conversationSupported }
    func start(key: Data, event: @escaping (HubLinkEvent) -> Void) throws {
        self.event = event
        event(.ready(device: String(repeating: "b", count: 64)))
    }
    func connect(_ pairing: HubPairing) throws { event?(.connected) }
    func stop() { event = nil }
    func conversationTurn(text: String, turnID: String, source: ConversationSource) throws {}
    func conversationCancel(turnID: String) throws {}
}

/// The composer bubble with each recovery action, at every Text size and appearance.
@MainActor
final class ComposerLayoutTests: XCTestCase {
    private enum Branch: CaseIterable {
        case pairRouter, runtimeUnavailable, allowMicrophone, microphoneSettings, noAction

        var action: (id: String, title: String)? {
            switch self {
            case .pairRouter: ("chat.pair_router", "Pair in Settings…")
            case .runtimeUnavailable: ("chat.runtime_settings", "Runtime unavailable — Open Settings…")
            case .allowMicrophone: ("chat.voice.allow_microphone", "Allow Microphone")
            case .microphoneSettings: ("chat.voice.microphone_settings", "Microphone Settings")
            case .noAction: nil
            }
        }
    }

    private struct Appearance {
        let scheme: ColorScheme
        let increasedContrast: Bool
        var name: NSAppearance.Name {
            if increasedContrast {
                return scheme == .dark ? .accessibilityHighContrastDarkAqua : .accessibilityHighContrastAqua
            }
            return scheme == .dark ? .darkAqua : .aqua
        }
    }

    private let drafts = ["Hello", "First line of a longer message\nSecond line\nThird line"]

    func testEveryStatusActionFitsTheBubble() throws {
        _ = NSApplication.shared
        let appearances = [ColorScheme.light, .dark].flatMap { scheme in
            [false, true].map { Appearance(scheme: scheme, increasedContrast: $0) }
        }
        for branch in Branch.allCases {
            let (model, connection) = try fixture(branch)
            defer { connection?.stop() }
            for scale in [1.0, 1.3, 1.6] {
                for draft in drafts {
                    // The widest send controls, at the size where room is shortest.
                    let listening = scale == 1.6 && draft != drafts[0]
                    model.talkState = listening ? .listening : .idle
                    for appearance in appearances {
                        try check(branch, model: model, scale: scale, draft: draft, listening: listening,
                                  appearance: appearance)
                    }
                }
            }
        }
    }

    private func fixture(_ branch: Branch) throws -> (ShellModel, HubConnection?) {
        var connection: HubConnection?
        if branch != .pairRouter {
            // Without conversation support the turn runs on the local runtime, which is stopped.
            let link = ComposerLayoutLink(conversationSupported: branch != .runtimeUnavailable)
            let hub = HubConnection(account: HubAccount(store: ComposerLayoutStore()), link: link)
            hub.setLocalManagedPairing(try HubPairing.parse("""
                {"name":"Local router","hub":"\(String(repeating: "a", count: 64))","addresses":[]}
                """))
            hub.start()
            connection = hub
        }
        let model = ShellModel(testing: true, testingHubConnection: connection)
        let microphone: PermissionStatus = switch branch {
        case .allowMicrophone: .notDetermined
        case .microphoneSettings: .denied
        default: .granted
        }
        model.permissions = PermissionSnapshot(microphone: microphone, inputMonitoring: .granted)
        return (model, connection)
    }

    private func check(_ branch: Branch, model: ShellModel, scale: Double, draft: String, listening: Bool,
                       appearance: Appearance) throws {
        let context = "\(branch) at \(scale), \(appearance.name.rawValue), \(draft.count) characters"
        let state = BubbleState()
        state.draft = draft
        if draft.contains("First line") {
            let bitmap = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: 2, pixelsHigh: 2,
                bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
                colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
            state.attachment = try ConversationImagePaste.decode(XCTUnwrap(bitmap.representation(using: .png, properties: [:])))
        }
        var frames: [String: CGRect] = [:]
        let composer = BabybearComposerView(model: model, state: state, dismiss: {},
                                            frameChanged: { frames[$0] = $1 })
        let size = NSSize(width: 640, height: 480)
        let host = NSHostingView(rootView: composer
            .frame(width: size.width, height: size.height, alignment: .topLeading)
            .modifier(SoftmaxTheme())
            .environment(\.softmaxTextScale, scale)
            .environment(\.softmaxHighContrast, appearance.increasedContrast)
            .environment(\.colorScheme, appearance.scheme))
        host.sizingOptions = []
        let window = NSWindow(contentRect: NSRect(origin: .zero, size: size),
                              styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.appearance = NSAppearance(named: appearance.name)
        window.contentView = host
        defer { window.contentView = nil; window.close() }
        window.orderBack(nil)

        var buttons = [(id: "chat.composer.talk", title: listening ? "Send voice" : "Talk"),
                       (id: "chat.send", title: "Send")]
        if let action = branch.action { buttons.insert(action, at: 0) }
        let attachmentIDs = state.attachment == nil ? [] : ["chat.image", "chat.image.remove"]
        let ids = ["bubble", "chat.draft"] + attachmentIDs + buttons.map(\.id)
        let deadline = Date(timeIntervalSinceNow: 2)
        repeat {
            host.layoutSubtreeIfNeeded()
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.03))
        } while !ids.allSatisfy({ frames[$0] != nil }) && Date() < deadline
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.03))
        host.layoutSubtreeIfNeeded()
        window.display()
        XCTAssertEqual(Set(frames.keys), Set(ids), "mounted parts, \(context)")
        XCTAssertEqual(state.draft, draft, context)

        let bubble = try XCTUnwrap(frames["bubble"], context)
        let content = bubble.insetBy(dx: 13.5, dy: 13.5)
        let parts = try (["chat.draft"] + (state.attachment == nil ? [] : ["chat.image"]) + buttons.map(\.id)).map { (id: $0, frame: try XCTUnwrap(frames[$0], context)) }
        for (index, part) in parts.enumerated() {
            XCTAssertTrue(content.contains(part.frame), "\(part.id) \(part.frame) in \(bubble), \(context)")
            for other in parts.dropFirst(index + 1) {
                XCTAssertFalse(part.frame.insetBy(dx: 0.25, dy: 0.25).intersects(other.frame),
                               "\(part.id) overlaps \(other.id), \(context)")
            }
        }

        // A button at least as large as its unconstrained self shows its whole title, and
        // its frame is its hit region.
        var ideals: [String: CGSize] = [:]
        for button in buttons {
            let ideal = NSHostingController(rootView: Button(button.title) {}
                .modifier(SoftmaxTheme(paintsBackground: false))
                .environment(\.softmaxTextScale, scale))
                .sizeThatFits(in: CGSize(width: 10_000, height: 10_000))
            let frame = try XCTUnwrap(frames[button.id], context)
            XCTAssertGreaterThanOrEqual(frame.width + 0.5, ideal.width, "\(button.id) width, \(context)")
            XCTAssertGreaterThanOrEqual(frame.height + 0.5, ideal.height, "\(button.id) height, \(context)")
            ideals[button.id] = ideal
        }

        // The bubble only grows for an action too wide for a row of its own.
        let nominal: CGFloat = scale > 1 ? 368 : 320
        let actionWidth = branch.action.flatMap { ideals[$0.id]?.width } ?? 0
        XCTAssertEqual(bubble.width, max(nominal, actionWidth + 28), accuracy: 1, context)
        let talk = try XCTUnwrap(frames["chat.composer.talk"], context)
        let send = try XCTUnwrap(frames["chat.send"], context)
        XCTAssertEqual(talk.midY, send.midY, accuracy: 1, context)
        if branch == .runtimeUnavailable {
            let action = try XCTUnwrap(frames["chat.runtime_settings"], context)
            XCTAssertLessThanOrEqual(action.maxY, talk.minY, "own row, \(context)")
        }
        if branch == .pairRouter, scale == 1.0 {
            let action = try XCTUnwrap(frames["chat.pair_router"], context)
            XCTAssertEqual(action.midY, talk.midY, accuracy: 1, "shared row, \(context)")
        }

        let bitmap = try XCTUnwrap(NSBitmapImageRep(
            bitmapDataPlanes: nil, pixelsWide: Int(size.width), pixelsHigh: Int(size.height),
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
            colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0))
        bitmap.size = size
        host.cacheDisplay(in: host.bounds, to: bitmap)
        let contrastButtons = buttons + (state.attachment == nil ? [] : [(id: "chat.image.remove", title: "Remove image")])
        for button in contrastButtons where button.id != "chat.send" || model.canSendText {
            let frame = try XCTUnwrap(frames[button.id], context)
            let fill = try luminance(bitmap, x: Int(frame.minX) + 4, y: Int(frame.midY))
            let label = frame.insetBy(dx: 8, dy: 4)
            var best = 1.0
            for y in Int(label.minY)..<Int(label.maxY) {
                for x in Int(label.minX)..<Int(label.maxX) {
                    let pixel = try luminance(bitmap, x: x, y: y)
                    best = max(best, (max(pixel, fill) + 0.05) / (min(pixel, fill) + 0.05))
                }
            }
            XCTAssertGreaterThanOrEqual(best, 4.5, "\(button.id) contrast, \(context)")
        }
    }

    private func luminance(_ bitmap: NSBitmapImageRep, x: Int, y: Int) throws -> Double {
        let color = try XCTUnwrap(bitmap.colorAt(x: x, y: y)?.usingColorSpace(.sRGB))
        func linear(_ value: CGFloat) -> Double {
            value <= 0.04045 ? Double(value) / 12.92 : pow((Double(value) + 0.055) / 1.055, 2.4)
        }
        return 0.2126 * linear(color.redComponent) + 0.7152 * linear(color.greenComponent)
            + 0.0722 * linear(color.blueComponent)
    }
}
