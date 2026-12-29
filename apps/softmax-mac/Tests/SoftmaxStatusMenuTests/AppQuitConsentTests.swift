import AppKit
import CogletTypes
import SwiftUI
import SoftmaxCore
import SoftmaxAppSurface
import XCTest
@testable import Softmax

@MainActor final class AppQuitConsentTests: XCTestCase {
    func testConsentRowFitsSettingsAndRegistersOnlyLocalControl() async throws {
        let suite = "AppQuitConsentTests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let plugins = PluginRegistry(defaults: defaults)
        plugins.register(SystemVolumeCore.descriptor)
        plugins.setEnabled(true, id: SystemVolumeCore.pluginID)
        let controls = ControlRegistry(revision: 0, interactionAllowed: { _ in true }) { _ in "plugins" }
        for scheme in [ColorScheme.light, .dark] {
            let hosted = NSHostingView(rootView: AppQuitConsentRow(plugins: plugins, registry: controls,
                failure: { XCTFail("Registration failed: \($0)") })
                .padding(16).frame(width: 600).environment(\.colorScheme, scheme))
            let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 600, height: 200),
                                  styleMask: [.titled], backing: .buffered, defer: false)
            window.isReleasedWhenClosed = false
            window.contentView = hosted
            window.orderBack(nil)
            defer { window.contentView = nil; window.close() }
            for _ in 0..<50 where controls.registrationInventory().isEmpty {
                try await Task.sleep(for: .milliseconds(20))
            }
            hosted.layoutSubtreeIfNeeded()
            XCTAssertGreaterThan(hosted.fittingSize.height, 40, "Consent explanation has room to wrap")
            XCTAssertLessThanOrEqual(hosted.fittingSize.width, 600)
            XCTAssertLessThan(hosted.fittingSize.height, 200)
            XCTAssertEqual(controls.registrationInventory().map(\.id), ["settings.plugins.system.app-quitting"])
            let args: CBORValue = .map([.init("control", .text("settings.plugins.system.app-quitting")),
                .init("verb", .text("toggle")), .init("value", .boolean(true)),
                .init("window", .text("settings"))])
            // Exercise consent refusal with a valid request, not a schema rejection.
            try AppCBORCodec.validate("app-invoke-args", args)
            XCTAssertThrowsError(try controls.prepare(args, sensitive: false)) {
                XCTAssertEqual($0 as? ControlRegistryFailure, .permissionDenied)
            }
            let prepared = try controls.prepare(args, sensitive: true)
            XCTAssertThrowsError(try controls.perform(prepared, authorized: { true })) {
                XCTAssertEqual($0 as? ControlRegistryFailure, .unsupported)
            }
            XCTAssertFalse(plugins.isAppQuittingEnabled, "Neither rendering nor a guest grants consent")
        }
    }
}
