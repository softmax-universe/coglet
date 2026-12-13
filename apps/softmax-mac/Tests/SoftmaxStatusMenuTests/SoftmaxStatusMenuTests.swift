import AppKit
import SoftmaxAppSurface
import XCTest
@testable import Softmax

final class SoftmaxStatusMenuTests: XCTestCase {
    @MainActor
    func testCommandsRegistryLabelAndInvocation() throws {
        var calls = 0
        try withStatusMenu(searchCommands: { calls += 1 }) { owner, menu, model in
            owner.menuWillOpen(menu)
            let item = try XCTUnwrap(menu.items.first { $0.identifier?.rawValue == "menu.commands" })
            XCTAssertEqual(item.title, "Commands…")
            XCTAssertEqual(item.keyEquivalent, "k")
            XCTAssertEqual(item.keyEquivalentModifierMask, .command)

            let page = try model.appControls.page(window: "menu_bar", limit: 128)
            guard case .array(let controls) = field("controls", in: page) else {
                return XCTFail("Missing menu controls")
            }
            let command = try XCTUnwrap(controls.first { field("id", in: $0) == .text("menu.commands") })
            XCTAssertEqual(field("label", in: command), .text("Commands… ⌘K"))

            let request = try model.appControls.prepare(press("menu.commands"), sensitive: false)
            try model.appControls.perform(request, authorized: { true })
            XCTAssertEqual(calls, 1)
        }
    }

    @MainActor
    func testDisabledCommandAndSensitiveQuitRefuseRegistryInvocation() throws {
        try withStatusMenu(searchCommands: { XCTFail("Disabled command invoked") },
                           quit: { XCTFail("Registry invoked native Quit") }) { owner, menu, model in
            owner.menuWillOpen(menu)
            let registry = model.appControls
            let request = try registry.prepare(press("menu.commands"), sensitive: false)
            let item = try XCTUnwrap(menu.items.first { $0.identifier?.rawValue == "menu.commands" })
            item.isEnabled = false
            XCTAssertThrowsError(try registry.perform(request, authorized: { true })) {
                XCTAssertEqual($0 as? ControlRegistryFailure, .unavailable)
            }
            XCTAssertThrowsError(try registry.prepare(press("menu.quit"), sensitive: false)) {
                XCTAssertEqual($0 as? ControlRegistryFailure, .permissionDenied)
            }
            let quit = try registry.prepare(press("menu.quit"), sensitive: true)
            XCTAssertThrowsError(try registry.perform(quit, authorized: { true })) {
                XCTAssertEqual($0 as? ControlRegistryFailure, .unsupported)
            }
        }
    }

    @MainActor
    func testCloseUnmountsControlsAndReopenRejectsStaleRequest() throws {
        var calls = 0
        try withStatusMenu(searchCommands: { calls += 1 }) { owner, menu, model in
            let registry = model.appControls
            owner.menuWillOpen(menu)
            XCTAssertTrue(model.menuBarOpen)
            let stale = try registry.prepare(press("menu.commands"), sensitive: false)
            owner.menuDidClose(menu)
            XCTAssertFalse(model.menuBarOpen)
            XCTAssertFalse(registry.registrationInventory().contains { $0.window == "menu_bar" })
            XCTAssertThrowsError(try registry.prepare(press("menu.commands"), sensitive: false)) {
                XCTAssertEqual($0 as? ControlRegistryFailure, .unavailable)
            }

            owner.menuNeedsUpdate(menu)
            owner.menuWillOpen(menu)
            XCTAssertThrowsError(try registry.perform(stale, authorized: { true })) {
                XCTAssertEqual($0 as? ControlRegistryFailure, .conflict)
            }
            XCTAssertEqual(calls, 0)
            let fresh = try registry.prepare(press("menu.commands"), sensitive: false)
            try registry.perform(fresh, authorized: { true })
            XCTAssertEqual(calls, 1)
        }
    }

    @MainActor
    private func withStatusMenu(
        searchCommands: @escaping () -> Void, quit: @escaping () -> Void = {},
        test: (SoftmaxStatusMenu, NSMenu, ShellModel) throws -> Void
    ) throws {
        let appearance = try XCTUnwrap(NSAppearance(named: .aqua))
        let model = ShellModel()
        model.appSurfaceRoute = { [weak model] in $0 == "menu_bar" && model?.menuBarOpen == true ? "menu" : nil }
        model.appInteractionAllowed = { $0 == "menu_bar" }
        let owner = SoftmaxStatusMenu(model: model, showFace: {}, showChat: { _ in },
            settings: {}, about: {}, quit: quit, searchCommands: searchCommands, dismissOverlay: {})
        defer { owner.removeSnapshotStatusItem() }
        try owner.withSnapshotMenu(state: .idle, appearance: appearance) { menu in
            defer { owner.menuDidClose(menu) }
            try test(owner, menu, model)
        }
    }

    private func press(_ id: String) -> SoftmaxAppSurface.CBORValue {
        .map([.init("control", .text(id)), .init("verb", .text("press")), .init("window", .text("menu_bar"))])
    }

    private func field(_ name: String, in value: SoftmaxAppSurface.CBORValue) -> SoftmaxAppSurface.CBORValue? {
        guard case .map(let fields) = value else { return nil }
        return fields.first { $0.key == name }?.value
    }
}
