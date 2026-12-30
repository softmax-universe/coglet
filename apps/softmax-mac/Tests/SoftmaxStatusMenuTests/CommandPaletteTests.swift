import AppKit
import XCTest
@testable import Softmax

@MainActor
final class CommandPaletteTests: XCTestCase {
    private var palettes: [NSWindow] {
        NSApp.windows.filter { $0.identifier?.rawValue == "softmax.command_palette" && $0.contentView != nil }
    }

    private func settle() {
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.1))
    }

    func testOptionalBearCommandsKeepAboutLastAndTypeImmediatelyBeforeIt() {
        for colors in [false, true] {
            let commands = SoftmaxCommand.catalog(settings: { _ in }, summonCoglet: {}, about: {},
                nextBear: {}, nextBearColors: colors ? {} : nil)
            XCTAssertEqual(commands.count, colors ? 11 : 10)
            XCTAssertEqual(commands.suffix(2).map(\.id), ["type-to-babybear", "about"])
            XCTAssertTrue(commands.contains { $0.id == "next-bear" })
            XCTAssertEqual(commands.contains { $0.id == "next-bear-colors" }, colors)
        }
    }

    func testScaledSizeGrowsAndIsBoundedByVisibleScreen() {
        let available = CGSize(width: 984, height: 665)
        var previous = CGSize.zero
        for scale in [1.0, 1.3, 1.6] {
            let size = CommandPaletteMetrics.size(textScale: scale, available: available)
            XCTAssertGreaterThan(size.width, previous.width)
            XCTAssertGreaterThan(size.height, previous.height)
            XCTAssertLessThanOrEqual(size.width, available.width)
            XCTAssertLessThanOrEqual(size.height, available.height)
            previous = size
        }
        XCTAssertEqual(CommandPaletteMetrics.size(textScale: 1.6, available: CGSize(width: 400, height: 300)),
                       CGSize(width: 400, height: 300))
    }

    func testDeactivateThenShowHasOnlyOnePalette() throws {
        let controller = CommandPaletteController()
        let model = ShellModel(testing: true)
        defer { controller.close(); settle() }
        controller.show(commands: [], model: model)
        NSApp.deactivate()
        settle()
        controller.show(commands: [], model: model)
        settle()
        XCTAssertEqual(palettes.count, 1)
        XCTAssertTrue(try XCTUnwrap(palettes.first).isKeyWindow)
    }

    func testHiddenPanelCannotBecomeAnOrphanOnShow() throws {
        let controller = CommandPaletteController()
        let model = ShellModel(testing: true)
        defer { controller.close(); settle() }
        controller.show(commands: [], model: model)
        let old = try XCTUnwrap(palettes.first)
        old.orderOut(nil)
        controller.show(commands: [], model: model)
        settle()
        XCTAssertEqual(palettes.count, 1)
        XCTAssertFalse(old.isVisible)
    }

    func testResignKeyClosesWithoutStealingDestinationFocus() throws {
        let controller = CommandPaletteController()
        let destination = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 300, height: 200),
                                   styleMask: [.titled], backing: .buffered, defer: false)
        destination.isReleasedWhenClosed = false
        defer { controller.close(); destination.close(); settle() }
        controller.show(commands: [], model: ShellModel(testing: true))
        let palette = try XCTUnwrap(palettes.first)
        destination.makeKeyAndOrderFront(nil)
        settle()
        XCTAssertFalse(palette.isVisible)
        XCTAssertTrue(destination.isKeyWindow)
    }

    func testExplicitDismissReturnsToPreviousWindow() throws {
        let previous = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 300, height: 200),
                                styleMask: [.titled], backing: .buffered, defer: false)
        previous.isReleasedWhenClosed = false
        let controller = CommandPaletteController()
        defer { controller.close(); previous.close(); settle() }
        NSApp.activate(ignoringOtherApps: true)
        previous.makeKeyAndOrderFront(nil)
        controller.show(commands: [], model: ShellModel(testing: true))
        controller.close()
        settle()
        XCTAssertTrue(previous.isKeyWindow)
    }
}
