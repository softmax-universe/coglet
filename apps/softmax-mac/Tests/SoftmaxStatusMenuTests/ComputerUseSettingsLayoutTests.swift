import AppKit
import SoftmaxCore
import SwiftUI
import XCTest
@testable import Softmax

@MainActor final class ComputerUseSettingsLayoutTests: XCTestCase {
    /// Settings opens 760 pt wide and its sidebar takes 181 pt.
    func testEverySwitchAndButtonFitsAtEveryTextSize() throws {
        for scale in [1.0, 1.3, 1.6] {
            for scheme in [ColorScheme.light, .dark] { try check(scale: scale, scheme: scheme) }
        }
    }

    private func check(scale: Double, scheme: ColorScheme) throws {
        let context = "scale=\(scale) \(scheme)"
        let model = ShellModel(testing: true)
        var frames: [String: CGRect] = [:]
        let size = NSSize(width: 579, height: 1800)
        let host = NSHostingView(rootView: Form {
            ComputerUseSettings(plugins: model.plugins, registry: model.appControls, failure: { _ in },
                permitsPermissionRequests: false, openPrivacy: { _ in }, frameChanged: { frames[$0] = $1 })
        }
            .formStyle(.grouped)
            .softmaxFont(SoftmaxDesignTokens.fontBody, weight: .semibold)
            .frame(width: size.width, height: size.height, alignment: .topLeading)
            .modifier(SoftmaxTheme(paintsBackground: false))
            .environment(\.groupedSettingsText, true)
            .environment(\.softmaxTextScale, scale)
            .environment(\.colorScheme, scheme))
        host.sizingOptions = []
        let window = NSWindow(contentRect: NSRect(origin: .zero, size: size),
                              styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = host
        defer { window.contentView = nil; window.close() }
        host.frame = NSRect(origin: .zero, size: size)
        window.orderBack(nil)
        host.layoutSubtreeIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.2))

        // The switches that can be used, and Automation, offer their System Settings pane.
        let buttons = ["screen_recording", "accessibility", "automation"].map { "computeruse.\($0).button" }
        let toggles = ComputerUseCapability.allCases.map { "computeruse.\($0.rawValue).toggle" }
        for id in toggles + buttons {
            let frame = try XCTUnwrap(frames[id], "\(context) \(id)")
            XCTAssertGreaterThan(frame.width, 0, "\(context) \(id)")
            XCTAssertTrue(host.bounds.insetBy(dx: 19.5, dy: 0).contains(frame), "\(context) \(id): \(frame)")
        }
        for capability in ComputerUseCapability.allCases {
            let row = try XCTUnwrap(frames["computeruse.\(capability.rawValue).row"], context)
            let toggle = try XCTUnwrap(frames["computeruse.\(capability.rawValue).toggle"], context)
            XCTAssertTrue(row.insetBy(dx: -1, dy: -1).contains(toggle), "\(context) \(capability)")
        }
        XCTAssertNil(frames["computeruse.full_disk_access.button"], "no grant is offered for a locked switch")
    }
}
