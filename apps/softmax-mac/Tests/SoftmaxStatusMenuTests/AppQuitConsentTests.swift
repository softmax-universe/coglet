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
            XCTAssertFalse(plugins.isAppQuittingEnabled, "Rendering never grants consent")
        }
    }
}
