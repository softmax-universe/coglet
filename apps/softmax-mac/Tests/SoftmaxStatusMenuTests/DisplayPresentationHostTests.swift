import AppKit
import SoftmaxCore
import SwiftUI
import XCTest
@testable import Softmax

@MainActor final class DisplayPresentationHostTests: XCTestCase {
    private final class Session: DisplayPresentationSession, ObservableObject {
        @Published var text = "First"
        var closeCount = 0
        var view: AnyView { AnyView(Label(text, systemImage: "rectangle")) }
        func update(_ presentation: DisplayPresentation) -> Bool { text = presentation.text; return true }
        func close() { closeCount += 1 }
    }

    func testContributedViewSharesNativeWindowLifecycleAndGeometry() throws {
        _ = NSApplication.shared
        let registry = DisplaySurfaceRegistry(), session = Session()
        try registry.register([DisplaySurfaceKind(kind: "fixture.card", summary: "Fixture", validate: { _ in },
                                                  makeSession: { _ in session })], owner: "fixture", enabled: { true })
        let value = DisplayPresentation(kind: "fixture.card", text: "First")
        let first = AppKitDisplaySurfaceWindow(id: UUID(), content: .text("Built in"), title: "Built in",
                                               policy: .standard(), after: nil, onClosed: { _ in })
        defer { first.close() }
        let surface = AppKitDisplaySurfaceWindow(id: UUID(), content: .presentation(value), title: "Contributed",
            policy: .standard(), surfaceRegistry: registry, after: first.window, onClosed: { _ in })
        let window = try XCTUnwrap(surface.window)
        XCTAssertEqual(window.title, "Contributed")
        XCTAssertTrue(SoftmaxWindowExclusionRegistry.shared.currentExcludedWindowNumbers(includeApplicationWindows: false).contains(window.windowNumber))
        XCTAssertTrue(window.contentView is SoftmaxHostingView<AnyView>)
        XCTAssertEqual(window.contentMinSize, NSSize(width: 320, height: 240))
        XCTAssertEqual(window.styleMask, first.window?.styleMask)
        XCTAssertNotEqual(window.frame.origin, first.window?.frame.origin)
        XCTAssertTrue(surface.updatePresentation(.init(kind: value.kind, text: "Updated")))
        XCTAssertEqual(session.text, "Updated")
        surface.close(); surface.close()
        XCTAssertNil(surface.window)
        XCTAssertFalse(SoftmaxWindowExclusionRegistry.shared.currentExcludedWindowNumbers(includeApplicationWindows: false).contains(window.windowNumber))
        XCTAssertNil(window.contentView)
        XCTAssertEqual(session.closeCount, 1)
        XCTAssertFalse(surface.updatePresentation(value))
    }

    func testGalleryStillUsesKeyedImageFactoryAndSharedHost() throws {
        _ = NSApplication.shared
        let content = DisplayContent.imageCollection(.init(images: [
            .init(url: URL(string: "https://example.com/first.png")!, title: "First"),
            .init(url: URL(string: "https://example.com/second.png")!, title: "Second")
        ], showsInfo: true))
        let factory = try XCTUnwrap(BuiltInDisplayViews.factories[content.kindName])
        let presentation = try XCTUnwrap(factory(content, .standard()))
        XCTAssertNil(presentation.player)
        let surface = AppKitDisplaySurfaceWindow(id: UUID(), content: content, title: "Gallery",
                                                 policy: .standard(), after: nil, onClosed: { _ in })
        defer { surface.close() }
        let window = try XCTUnwrap(surface.window)
        XCTAssertEqual(window.title, "Gallery")
        XCTAssertTrue(window.contentView is SoftmaxHostingView<AnyView>)
        XCTAssertTrue(SoftmaxWindowExclusionRegistry.shared.currentExcludedWindowNumbers(includeApplicationWindows: false).contains(window.windowNumber))
    }

    func testUserCloseReleasesSessionOnceAndNotifiesManager() throws {
        _ = NSApplication.shared
        let registry = DisplaySurfaceRegistry(), session = Session()
        try registry.register([DisplaySurfaceKind(kind: "fixture.card", summary: "Fixture", validate: { _ in },
                                                  makeSession: { _ in session })], owner: "fixture", enabled: { true })
        let id = UUID()
        var closed: [SurfaceID] = []
        let surface = AppKitDisplaySurfaceWindow(id: id, content: .presentation(.init(kind: "fixture.card")),
            title: "Fixture", policy: .standard(), surfaceRegistry: registry, after: nil, onClosed: { closed.append($0) })
        let window = try XCTUnwrap(surface.window)
        surface.windowWillClose(Notification(name: NSWindow.willCloseNotification, object: window))
        surface.close()
        XCTAssertEqual(closed, [id])
        XCTAssertEqual(session.closeCount, 1)
        XCTAssertNil(window.contentView)
    }
}
