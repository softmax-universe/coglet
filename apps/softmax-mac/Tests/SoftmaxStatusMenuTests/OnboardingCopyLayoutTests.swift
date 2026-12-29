import AppKit
import SoftmaxCore
import SwiftUI
import XCTest
@testable import Softmax

@MainActor
final class OnboardingCopyLayoutTests: XCTestCase {
    func testCopyUsesRecordedKeyAndBothTalkModes() {
        let model = ShellModel(testing: true)
        // The display name published after recording a non-default chord.
        model.hotkeyName = "⌃⇧Space"
        let view = OnboardingView(model: model, openSettings: {}, finish: {})
        XCTAssertTrue(view.welcomeCopy.contains("Babybear stays nearby"))
        XCTAssertFalse(view.welcomeCopy.contains("Face"))
        XCTAssertEqual(view.monitoringCopy, "Input Monitoring lets ⌃⇧Space activate push-to-talk outside Softmax. Typed text is not retained.")
        model.toggleMode = false
        XCTAssertEqual(view.voiceCopy, "Microphone access is used when you hold ⌃⇧Space to talk. Release to send. No always-on listening.")
        model.toggleMode = true
        XCTAssertEqual(view.voiceCopy, "Microphone access is used when you press ⌃⇧Space to talk. Press again to send. No always-on listening.")
    }

    func testEveryPageFitsWelcomeWindowAtEveryTextSizeAndAppearance() throws {
        _ = NSApplication.shared
        let model = ShellModel(testing: true)
        model.hotkeyName = "⌃⇧Space"
        model.permissions = PermissionSnapshot(microphone: .granted, inputMonitoring: .granted)
        for toggle in [false, true] {
            model.toggleMode = toggle
            for scale in [1.0, 1.3, 1.6] {
                for scheme in [ColorScheme.light, .dark] {
                    for step in 0..<3 {
                        model.onboardingStep = step
                        try check(model, scale: scale, scheme: scheme)
                    }
                }
            }
        }
    }

    private func check(_ model: ShellModel, scale: Double, scheme: ColorScheme) throws {
        let context = "page \(model.onboardingStep), scale \(scale), \(scheme), toggle \(model.toggleMode)"
        var frames: [String: CGRect] = [:]
        let view = OnboardingView(model: model, openSettings: {}, finish: {},
                                  frameChanged: { frames[$0] = $1 })
        let host = NSHostingView(rootView: view
            .environment(\.softmaxTextScale, scale).environment(\.colorScheme, scheme))
        host.sizingOptions = []
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 620, height: 600),
                              styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.appearance = NSAppearance(named: scheme == .dark ? .darkAqua : .aqua)
        window.contentView = host
        defer { window.contentView = nil; window.close() }
        window.orderBack(nil)
        let copies: [(String, String)] = model.onboardingStep == 0 ? [("welcome", view.welcomeCopy)]
            : model.onboardingStep == 1 ? [("voice", view.voiceCopy), ("monitoring", view.monitoringCopy)] : []
        let ids = ["title", "page", "footer"] + copies.map(\.0)
        let deadline = Date(timeIntervalSinceNow: 2)
        repeat {
            host.layoutSubtreeIfNeeded()
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.02))
        } while !ids.allSatisfy({ frames[$0] != nil }) && Date() < deadline
        host.layoutSubtreeIfNeeded()
        XCTAssertEqual(host.bounds.width, 620, accuracy: 0.5, context)
        XCTAssertEqual(host.bounds.height, 600, accuracy: 0.5, context)
        let title = try XCTUnwrap(frames["title"], context)
        let footer = try XCTUnwrap(frames["footer"], context)
        let page = try XCTUnwrap(frames["page"], context)
        for frame in [title, footer, page] {
            XCTAssertGreaterThan(frame.width, 0, context)
            XCTAssertGreaterThanOrEqual(frame.minX, 0, context)
            XCTAssertLessThanOrEqual(frame.maxX, 620, context)
        }
        for frame in [title, footer] {
            XCTAssertGreaterThanOrEqual(frame.minY, 0, context)
            XCTAssertLessThanOrEqual(frame.maxY, 600, context)
        }
        XCTAssertLessThanOrEqual(title.maxY, page.minY + 0.5, context)
        for (id, text) in copies {
            let frame = try XCTUnwrap(frames[id], context)
            let ideal = NSHostingController(rootView: Text(text)
                .fixedSize(horizontal: false, vertical: true).modifier(SoftmaxTheme())
                .environment(\.softmaxTextScale, scale).environment(\.colorScheme, scheme))
                .sizeThatFits(in: CGSize(width: frame.width, height: 10_000))
            XCTAssertGreaterThanOrEqual(frame.height + 0.5, ideal.height, "\(id), \(context)")
            XCTAssertGreaterThanOrEqual(frame.minX, page.minX, context)
            XCTAssertLessThanOrEqual(frame.maxX, page.maxX + 0.5, context)
        }
        // Long pages may scroll, but the last row must be reachable above the fixed footer.
        func scrollView(in parent: NSView) -> NSScrollView? {
            if let scroll = parent as? NSScrollView { return scroll }
            return parent.subviews.lazy.compactMap { scrollView(in: $0) }.first
        }
        let scroll = try XCTUnwrap(scrollView(in: host), context)
        let document = try XCTUnwrap(scroll.documentView, context)
        document.scroll(NSPoint(x: 0, y: document.isFlipped ? max(0, document.bounds.height - scroll.contentView.bounds.height) : 0))
        scroll.reflectScrolledClipView(scroll.contentView)
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.03))
        host.layoutSubtreeIfNeeded()
        let end = try XCTUnwrap(frames["page"], context)
        XCTAssertLessThanOrEqual(end.maxY, footer.minY + 0.5, "page end reachable, \(context)")
    }
}
