import AppKit
import SoftmaxCore
import SwiftUI
import XCTest
@testable import Softmax

@MainActor final class WorkspaceSurfaceLayoutTests: XCTestCase {
    func testEdgePlacementFitsVisibleFramesIncludingSecondaryScreen() {
        // The last two frames are too small for a grid of all eight, so they cascade.
        for visible in [NSRect(x: 0, y: 24, width: 1440, height: 850),
                        NSRect(x: -1280, y: 24, width: 1280, height: 700),
                        NSRect(x: 0, y: 0, width: 720, height: 850),
                        NSRect(x: 0, y: 0, width: 360, height: 480)] {
            let frames = (0..<DisplaySurfaceManager.maxSurfaces).map {
                WorkspaceSurfaceLayout.frame(size: NSSize(width: 340, height: 360), visible: visible, index: $0)
            }
            for (index, frame) in frames.enumerated() {
                XCTAssertTrue(visible.contains(frame))
                let titleBar = NSRect(x: frame.minX, y: frame.maxY - 28, width: frame.width, height: 28)
                for later in frames.dropFirst(index + 1) {
                    XCTAssertNotEqual(later, frame)
                    XCTAssertFalse(later.contains(titleBar))
                }
            }
            if visible.width > 700 { XCTAssertFalse(frames[0].intersects(frames[1])) }
        }
    }

    func testMixedSizeSurvivorsShareSlotsAfterResizeAndScreenChange() {
        let sizes = [NSSize(width: 700, height: 382), NSSize(width: 340, height: 500)]
            + Array(repeating: NSSize(width: 340, height: 382), count: 6)
        for visible in [NSRect(x: 0, y: 0, width: 1440, height: 850),
                        NSRect(x: -1280, y: 24, width: 1280, height: 700)] {
            let frames = sizes.enumerated().map { index, size in
                WorkspaceSurfaceLayout.frame(size: size, visible: visible, index: index,
                                             slotSize: NSSize(width: 700, height: 500))
            }
            for (index, frame) in frames.enumerated() {
                XCTAssertTrue(visible.contains(frame))
                let title = NSRect(x: frame.minX, y: frame.maxY - 28, width: frame.width, height: 28)
                for later in frames.dropFirst(index + 1) {
                    XCTAssertNotEqual(frame, later)
                    XCTAssertFalse(later.intersects(title))
                }
            }
        }
    }

    func testHostReflowsSurvivorsOnResizeAndWhenOpeningAnotherWindow() throws {
        let host = AppKitDisplaySurfaceHost()
        var surfaces: [AppKitDisplaySurfaceWindow] = []
        defer { surfaces.forEach { $0.close() } }
        func open() throws {
            let surface = host.makeWindow(id: UUID(), content: .widget(DisplayWidget(title: "CI")),
                                          title: "Workspace", onClosed: { _ in })
            surfaces.append(try XCTUnwrap(surface as? AppKitDisplaySurfaceWindow))
        }
        for _ in 0..<3 { try open() }
        let first = try XCTUnwrap(surfaces[0].window)
        first.setFrame(NSRect(origin: first.frame.origin, size: NSSize(width: 700, height: 382)), display: false)
        surfaces[0].windowDidEndLiveResize(Notification(name: NSWindow.didEndLiveResizeNotification, object: first))
        func assertSharedPlacement(file: StaticString = #filePath, line: UInt = #line) throws {
            let screen = try XCTUnwrap(first.screen ?? NSScreen.main)
            let windows = try surfaces.map { try XCTUnwrap($0.window) }
            let cell = NSSize(width: windows.map { $0.frame.width }.max()!,
                              height: windows.map { $0.frame.height }.max()!)
            for (surface, window) in zip(surfaces, windows) {
                XCTAssertEqual(window.frame, WorkspaceSurfaceLayout.frame(size: window.frame.size,
                    visible: screen.visibleFrame, index: surface.edgeIndex, slotSize: cell), file: file, line: line)
            }
        }
        try assertSharedPlacement()
        try open()
        try assertSharedPlacement()
        surfaces[1].windowDidChangeScreen(Notification(name: NSWindow.didChangeScreenNotification))
        try assertSharedPlacement()
    }

    func testReplacementTakesTheFreedSlotInsteadOfCoveringASurvivor() throws {
        let host = AppKitDisplaySurfaceHost()
        var surfaces: [any DisplaySurfaceWindow] = []
        defer { surfaces.forEach { $0.close() } }
        func open() throws -> NSWindow {
            let surface = host.makeWindow(id: UUID(), content: .widget(DisplayWidget(title: "CI")),
                                          title: "Workspace", onClosed: { _ in })
            surfaces.append(surface)
            return try XCTUnwrap((surface as? AppKitDisplaySurfaceWindow)?.window)
        }
        let first = try open()
        let freed = first.frame
        let survivor = try open()
        surfaces[0].close()
        let replacement = try open()
        XCTAssertEqual(replacement.frame, freed)
        XCTAssertFalse(replacement.frame.intersects(survivor.frame))
    }

    func testBothSurfacesFloatAndReleaseExclusionOnClose() throws {
        let policy = DisplayURLPolicy(allowedFolders: [])
        for content: DisplayContent in [.shelf([URL(fileURLWithPath: "/tmp/missing")]),
                                       .widget(DisplayWidget(title: "CI", progress: 0.5))] {
            let surface = AppKitDisplaySurfaceWindow(id: UUID(), content: content, title: "Workspace",
                                                     policy: policy, after: nil, onClosed: { _ in })
            let window = try XCTUnwrap(surface.window)
            let number = window.windowNumber
            XCTAssertEqual(window.level, .floating)
            XCTAssertTrue(window.collectionBehavior.contains(.canJoinAllSpaces))
            XCTAssertTrue(SoftmaxWindowExclusionRegistry.shared.currentExcludedWindowNumbers(
                includeApplicationWindows: false).contains(number))
            if case .widget = content {
                XCTAssertTrue(surface.updateWidget(DisplayWidget(title: "Updated", progress: 1)))
                XCTAssertTrue(surface.window === window)
            }
            surface.close(); surface.close()
            XCTAssertNil(surface.window)
            XCTAssertNil(window.contentView)
            XCTAssertFalse(SoftmaxWindowExclusionRegistry.shared.currentExcludedWindowNumbers(
                includeApplicationWindows: false).contains(number))
        }
    }

    func testCompactLayoutsAtEveryTextScaleAndAppearance() throws {
        let widget = LiveWidgetModel(DisplayWidget(title: String(repeating: "Build status ", count: 12),
            detail: String(repeating: "Long tracker details ", count: 30), progress: 0.75,
            metrics: [.init(key: "Build", value: String(repeating: "Result ", count: 20))]))
        for scale in [0.85, 1.0, 1.3, 1.6] {
            for scheme in [ColorScheme.light, .dark] {
                let shelf = FileStagingShelfView(urls: [URL(fileURLWithPath: "/tmp/" + String(repeating: "Long filename ", count: 20))],
                                                 policy: DisplayURLPolicy(allowedFolders: []))
                for view in [AnyView(LiveWidgetSurfaceView(model: widget)), AnyView(shelf)] {
                let root = AnyView(SoftmaxWindowRoot {
                    view.environment(\.softmaxTextScale, scale).environment(\.colorScheme, scheme)
                })
                let host = NSHostingView(rootView: root)
                let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 280, height: 160),
                                      styleMask: [.titled], backing: .buffered, defer: false)
                window.isReleasedWhenClosed = false
                window.contentView = host
                host.layoutSubtreeIfNeeded()
                RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.05))
                XCTAssertEqual(host.bounds.width, 280, accuracy: 1)
                XCTAssertTrue(host.fittingSize.width.isFinite)
                XCTAssertLessThanOrEqual(host.fittingSize.width, 280)
                XCTAssertEqual(host.bounds.height, 160, accuracy: 1)
                XCTAssertTrue(host.fittingSize.height.isFinite)
                XCTAssertLessThanOrEqual(host.fittingSize.height, 160)
                // A mounted scroller must take a new width proposal, not keep
                // the long labels' ideal width after a larger window shrinks.
                for size in [NSSize(width: 640, height: 480), NSSize(width: 280, height: 160)] {
                    window.setContentSize(size)
                    host.layoutSubtreeIfNeeded()
                    RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.05))
                    XCTAssertEqual(host.bounds.width, size.width, accuracy: 1)
                    XCTAssertEqual(host.bounds.height, size.height, accuracy: 1)
                    XCTAssertLessThanOrEqual(host.fittingSize.width, size.width)
                    XCTAssertLessThanOrEqual(host.fittingSize.height, size.height)
                }
                window.contentView = nil; window.close()
                }
            }
        }
    }
}
