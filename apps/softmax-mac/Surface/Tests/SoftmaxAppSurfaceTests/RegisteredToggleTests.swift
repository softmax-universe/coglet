#if canImport(AppKit) && canImport(SwiftUI)
import AppKit
import SwiftUI
import XCTest
import CogletTypes
@testable import SoftmaxAppSurface

@MainActor
final class RegisteredToggleTests: XCTestCase {
    func testInlineNativeSwitchHasOneNamedElementAndNativeAction() throws {
        _ = NSApplication.shared
        let registry = ControlRegistry(revision: 0, currentRoute: { _ in "general" })
        var enabled = false
        let root = CogletToggle("Launch at login", id: "settings.general.login_toggle", registry: registry,
            window: "settings", route: "general", showsLabel: false,
            isOn: Binding(get: { enabled }, set: { enabled = $0 }), failure: { XCTFail("\($0)") })
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 300, height: 100),
            styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: root)
        window.orderFrontRegardless()
        defer { window.close() }
        func switches(_ view: NSView) -> [NSSwitch] {
            (view as? NSSwitch).map { [$0] } ?? view.subviews.flatMap(switches)
        }
        let deadline = Date().addingTimeInterval(3)
        while registry.registrationInventory().isEmpty && Date() < deadline {
            RunLoop.main.run(until: Date().addingTimeInterval(0.01))
        }
        let control = try XCTUnwrap(switches(try XCTUnwrap(window.contentView)).first)
        XCTAssertEqual(switches(try XCTUnwrap(window.contentView)).count, 1)
        XCTAssertEqual(control.accessibilityLabel(), "Launch at login")
        XCTAssertNotNil(control.accessibilityParent())
        XCTAssertLessThanOrEqual(control.fittingSize.width, 40)
        XCTAssertTrue(control.accessibilityPerformPress())
        XCTAssertTrue(enabled, "The native accessibility action must use the same binding as user input")
        control.isEnabled = false
        XCTAssertFalse(control.accessibilityPerformPress())
        XCTAssertTrue(enabled, "A disabled switch must not change the binding")
        control.isEnabled = true
        let args = CBORValue.map([
            .init("window", .text("settings")), .init("control", .text("settings.general.login_toggle")),
            .init("verb", .text("toggle")), .init("value", .boolean(false))
        ])
        try registry.perform(registry.prepare(args, sensitive: false), authorized: { true })
        XCTAssertFalse(enabled)
    }

    func testSensitiveAsyncToggleRefusesAdapterWithoutCallingBindingSetter() throws {
        _ = NSApplication.shared
        let registry = ControlRegistry(revision: 0, currentRoute: { _ in "general" })
        var enabled = false, writes = 0
        let binding = Binding(get: { enabled }, set: { enabled = $0; writes += 1 })
        let root = CogletToggle("Launch at login", id: "settings.general.login_toggle", registry: registry,
            window: "settings", route: "general", sensitive: true, adapterSynchronous: false, isOn: binding,
            failure: { XCTFail("Registration failed: \($0)") })
            .labelsHidden().toggleStyle(.switch)
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 300, height: 100),
            styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: root)
        window.orderFrontRegardless()
        defer { window.close() }
        let deadline = Date().addingTimeInterval(3)
        while registry.registrationInventory().isEmpty && Date() < deadline {
            RunLoop.main.run(until: Date().addingTimeInterval(0.01))
        }
        XCTAssertEqual(registry.registrationInventory().map(\.id), ["settings.general.login_toggle"])
        for value in [true, false] {
            let args = CBORValue.map([
                .init("window", .text("settings")), .init("control", .text("settings.general.login_toggle")),
                .init("verb", .text("toggle")), .init("value", .boolean(value))
            ])
            XCTAssertThrowsError(try registry.prepare(args, sensitive: false)) {
                XCTAssertEqual($0 as? ControlRegistryFailure, .permissionDenied)
            }
            XCTAssertThrowsError(try registry.perform(registry.prepare(args, sensitive: true), authorized: { true })) {
                XCTAssertEqual($0 as? ControlRegistryFailure, .unavailable)
            }
        }
        XCTAssertFalse(enabled)
        XCTAssertEqual(writes, 0)
    }
}
#endif
