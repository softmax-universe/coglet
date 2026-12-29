import AppKit
import SwiftUI
import SoftmaxCore
import XCTest
@testable import Softmax

@MainActor
final class UnreadBubblesLayoutTests: XCTestCase {
    private let text = "The garden path is ready for a walk. I have finished the new bridge and planted flowers beside the river near your house."

    func testTextAndControlsFitAtEveryTextSizeAndScreenEdge() async throws {
        let update = HubPendingDomainUpdate(domain: "minecraft", badge: .init(symbol: "M", label: "Minecraft"),
                                            count: 4, items: [.init(id: "one", text: text)])
        let unread = UnreadBubbles(update)
        let icons = CompanionApps.icons(context: .init(foreground: nil, running: [], domains: ["minecraft"]), pending: [update])
        for scale in [1.0, 1.3, 1.6] {
            for screenWidth: CGFloat in [360, 1024] {
                let screen = CGRect(x: -screenWidth, y: 30, width: screenWidth, height: 768)
                let width = DomainUpdateBubblesLayout.bubbleWidth(textScale: scale, availableWidth: screen.width)
                if scale == 1 { XCTAssertEqual(width, 280) }
                let height = UnreadBubblesView.naturalHeight(unread, width: width, scale: scale)
                for below in [false, true] {
                    let head = CGRect(x: below ? screen.minX + 40 : screen.maxX - 120, y: below ? screen.maxY - 80 : screen.minY, width: 80, height: 80)
                    let visibleHeight = DomainUpdateBubblesLayout.visibleHeight(anchor: head, in: screen)
                    let size = DomainUpdateBubblesLayout.panelSize(icons: icons, bubblesHeight: height,
                                                                 visibleHeight: visibleHeight, bubbleWidth: width)
                    let panel = OrbGeometry.overheadFrame(anchor: head, size: size, in: screen, gap: 0)
                    XCTAssertTrue(screen.insetBy(dx: -0.5, dy: -0.5).contains(panel))
                    let offset = DomainUpdateBubblesLayout.iconOffset(anchor: head, frame: panel, icons: icons)
                    XCTAssertEqual(panel.midX + offset, head.midX, accuracy: 0.5)
                    var frames: [String: CGRect] = [:]
                    let host = NSHostingView(rootView: UnreadBubblesView(
                        unread: unread, isBelowHead: below, contentHeight: height, actions: .init(),
                        bubbleWidth: width, onElementFrame: { frames[$0] = $1 })
                        .environment(\.softmaxTextScale, scale))
                    let bubbleSize = CGSize(width: width + 16, height: height)
                    let window = NSWindow(contentRect: CGRect(origin: .zero, size: bubbleSize),
                                          styleMask: [.borderless], backing: .buffered, defer: false)
                    window.isReleasedWhenClosed = false
                    window.contentView = host
                    defer { window.contentView = nil; window.close() }
                    host.frame = CGRect(origin: .zero, size: bubbleSize)
                    window.orderBack(nil)
                    host.layoutSubtreeIfNeeded()
                    for _ in 0..<40 {
                        if frames["text.one"] != nil && frames["stack"] != nil { break }
                        try await Task.sleep(for: .milliseconds(25))
                    }
                    for id in ["bubble.one", "text.one", "dismiss.one", "stack"] {
                        let frame = try XCTUnwrap(frames[id], id)
                        XCTAssertTrue(CGRect(origin: .zero, size: bubbleSize).insetBy(dx: -1, dy: -1).contains(frame), id)
                        XCTAssertGreaterThan(frame.height, 0, id)
                    }
                    let textFrame = try XCTUnwrap(frames["text.one"])
                    let font = NSFont.systemFont(ofSize: 13 * scale)
                    let needed = (text as NSString).boundingRect(
                        with: CGSize(width: textFrame.width, height: .greatestFiniteMagnitude),
                        options: [.usesLineFragmentOrigin, .usesFontLeading], attributes: [.font: font]).height
                    XCTAssertGreaterThanOrEqual(textFrame.height + 2, needed, "truncated at \(scale), \(screenWidth)")
                    XCTAssertLessThanOrEqual(textFrame.maxX, try XCTUnwrap(frames["dismiss.one"]).minX)
                }
            }
        }
    }

    func testVisibleOverlayResizesWhenTextSizeChanges() async throws {
        let defaults = UserDefaults.standard
        let saved = defaults.object(forKey: "textScale")
        defer { defaults.set(saved, forKey: "textScale") }
        defaults.set(1.0, forKey: "textScale")
        let model = ShellModel(testing: true)
        model.finishOnboarding()
        model.orbEnabled = true
        let overlay = DomainUpdateBubblesOverlay(model: model)
        defer { overlay.shutdown() }
        let screen = try XCTUnwrap(NSScreen.main?.visibleFrame)
        let app = RunningCompanionApp(bundleID: "java:minecraft-client", name: "java", pid: -1)
        overlay.sync(apps: .init(foreground: app, running: [app], domains: ["minecraft"]),
                     updates: [.init(domain: "minecraft", badge: .init(symbol: "M", label: "Minecraft"),
                                     count: 1, items: [.init(id: "one", text: text)])],
                     anchor: CGRect(x: screen.midX, y: screen.minY, width: 80, height: 80))
        for scale in [1.3, 1.6, 1.0] {
            defaults.set(scale, forKey: "textScale")
            NotificationCenter.default.post(name: UserDefaults.didChangeNotification, object: defaults)
            let expected = DomainUpdateBubblesLayout.bubbleWidth(textScale: scale, availableWidth: screen.width)
            for _ in 0..<40 {
                if overlay.state.bubbleWidth == expected { break }
                try await Task.sleep(for: .milliseconds(25))
            }
            XCTAssertEqual(overlay.state.bubbleWidth, expected)
            XCTAssertEqual(try XCTUnwrap(overlay.visibleFrame).width, expected + 16, accuracy: 0.5)
            XCTAssertEqual(overlay.state.bubblesHeight,
                           UnreadBubblesView.naturalHeight(try XCTUnwrap(overlay.state.unread), width: expected, scale: scale), accuracy: 0.5)
        }
    }
}
