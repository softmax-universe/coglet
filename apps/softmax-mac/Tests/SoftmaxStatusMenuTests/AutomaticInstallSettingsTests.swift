import AppKit
import CogletTypes
import SwiftUI
import SoftmaxCore
import SoftmaxAppSurface
import XCTest
@testable import Softmax

/// Stands in for SPUUpdater: Sparkle reports no automatic installs while checks are off.
@MainActor private final class FakeUpdatePreferences: UpdatePreferences {
    var automaticallyChecksForUpdates = true
    var chosen = false
    var automaticallyDownloadsUpdates: Bool {
        get { automaticallyChecksForUpdates && chosen }
        set { chosen = newValue }
    }
}

@MainActor final class AutomaticInstallSettingsTests: XCTestCase {
    private let checksTitle = "Automatically check for updates"
    private var installsTitle: String { AutomaticInstallRow.title }

    func testBindingReadsAndWritesTheUpdaterAndStaysOffByDefault() {
        let fake = FakeUpdatePreferences()
        let updates = UpdateController(preferences: fake, enabled: true)
        XCTAssertFalse(updates.automaticallyInstalls)
        XCTAssertTrue(updates.canChooseAutomaticInstall)
        updates.automaticallyInstalls = true
        XCTAssertTrue(fake.chosen)
        XCTAssertTrue(updates.automaticallyInstalls)

        updates.automaticallyChecks = false
        XCTAssertFalse(fake.automaticallyChecksForUpdates)
        XCTAssertFalse(updates.automaticallyInstalls, "Shows Sparkle's value, not the last one set")
        XCTAssertFalse(updates.canChooseAutomaticInstall)
        updates.automaticallyInstalls = false
        XCTAssertTrue(fake.chosen, "A disabled choice writes nothing")
        updates.automaticallyChecks = true
        XCTAssertTrue(updates.automaticallyInstalls)
    }

    func testDevelopmentBuildWritesNothing() {
        let fake = FakeUpdatePreferences()
        let updates = UpdateController(preferences: fake, enabled: false)
        XCTAssertFalse(updates.canChooseAutomaticInstall)
        updates.automaticallyInstalls = true
        updates.automaticallyChecks = false
        XCTAssertFalse(fake.chosen)
        XCTAssertTrue(fake.automaticallyChecksForUpdates)
    }

    func testSwitchFollowsBothSettingsAndRefusesAdapters() async throws {
        let fake = FakeUpdatePreferences()
        let updates = UpdateController(preferences: fake, enabled: true)
        let controls = ControlRegistry(revision: 0, interactionAllowed: { _ in true }) { _ in "general" }
        let (hosted, window) = host(VStack(alignment: .leading) {
            UpdatesView(updates: updates, registry: controls, failure: { XCTFail("Registration failed: \($0)") })
        }.frame(width: 600))
        defer { window.contentView = nil; window.close() }
        try await wait("controls register") { controls.registrationInventory().count == 3 }
        XCTAssertTrue(controls.registrationInventory().map(\.id).contains("settings.updates.automatic_installs"))

        let installs = try XCTUnwrap(toggle(installsTitle, in: hosted))
        let checks = try XCTUnwrap(toggle(checksTitle, in: hosted))
        XCTAssertTrue(installs.isEnabled)
        XCTAssertEqual(installs.state, .off)

        // Only a person can turn it on.
        let args: CBORValue = .map([.init("control", .text("settings.updates.automatic_installs")),
            .init("verb", .text("toggle")), .init("value", .boolean(true)),
            .init("window", .text("settings"))])
        try AppCBORCodec.validate("app-invoke-args", args)
        XCTAssertThrowsError(try controls.prepare(args, sensitive: false)) {
            XCTAssertEqual($0 as? ControlRegistryFailure, .permissionDenied)
        }
        let prepared = try controls.prepare(args, sensitive: true)
        XCTAssertThrowsError(try controls.perform(prepared, authorized: { true })) {
            XCTAssertEqual($0 as? ControlRegistryFailure, .unsupported)
        }
        XCTAssertFalse(fake.chosen)

        installs.performClick(nil)
        XCTAssertTrue(fake.chosen)
        try await wait("switch shows on") { installs.state == .on }

        checks.performClick(nil)
        XCTAssertFalse(fake.automaticallyChecksForUpdates)
        try await wait("disabled and off without checks") { !installs.isEnabled && installs.state == .off }
        checks.performClick(nil)
        try await wait("choice returns with checks") { installs.isEnabled && installs.state == .on }

        // Sparkle's own dialog changed it while Settings was open.
        fake.chosen = false
        NotificationCenter.default.post(name: NSWindow.didBecomeKeyNotification, object: window)
        try await wait("switch rereads Sparkle") { installs.state == .off }
    }

    func testRowFitsAtEveryTextSizeInLightAndDark() async throws {
        let controls = ControlRegistry(revision: 0, interactionAllowed: { _ in true }) { _ in "general" }
        let updates = UpdateController(preferences: FakeUpdatePreferences(), enabled: true)
        let width: CGFloat = 420
        for scheme in [ColorScheme.light, .dark] {
            for scale in [1.0, 1.3, 1.6] {
                let (hosted, window) = host(AutomaticInstallRow(updates: updates, registry: controls,
                    failure: { XCTFail("Registration failed: \($0)") })
                    .frame(width: width)
                    .environment(\.softmaxTextScale, scale)
                    .environment(\.colorScheme, scheme))
                defer { window.contentView = nil; window.close() }
                try await wait("switch mounts") { self.toggle(self.installsTitle, in: hosted) != nil }
                let control = try XCTUnwrap(toggle(installsTitle, in: hosted))
                XCTAssertLessThanOrEqual(hosted.fittingSize.width, width + 0.5)
                XCTAssertTrue(hosted.bounds.insetBy(dx: -0.5, dy: -0.5)
                    .contains(control.convert(control.bounds, to: hosted)), "\(scheme) \(scale)")
                // A lower bound: measured wider than the row leaves for text, so truncation falls short.
                let textWidth = width - 60
                let needed = height(installsTitle, SettingsTypography.labelSize * scale, .medium, textWidth)
                    + height(AutomaticInstallRow.subtitle, SettingsTypography.subtitleSize * scale, .semibold, textWidth)
                XCTAssertGreaterThanOrEqual(hosted.fittingSize.height, needed, "\(scheme) \(scale)")
            }
        }
    }

    private func host<Content: View>(_ view: Content) -> (NSHostingView<Content>, NSWindow) {
        let hosted = NSHostingView(rootView: view)
        hosted.frame.size = hosted.fittingSize
        let window = NSWindow(contentRect: hosted.frame, styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = hosted
        window.orderBack(nil)
        hosted.layoutSubtreeIfNeeded()
        return (hosted, window)
    }

    private func toggle(_ label: String, in view: NSView) -> NSSwitch? {
        if let control = view as? NSSwitch, control.accessibilityLabel() == label { return control }
        for child in view.subviews {
            if let found = toggle(label, in: child) { return found }
        }
        return nil
    }

    private func height(_ text: String, _ size: CGFloat, _ weight: NSFont.Weight, _ width: CGFloat) -> CGFloat {
        NSAttributedString(string: text, attributes: [.font: NSFont.systemFont(ofSize: size, weight: weight)])
            .boundingRect(with: CGSize(width: width, height: .greatestFiniteMagnitude),
                          options: [.usesLineFragmentOrigin]).height.rounded(.down)
    }

    private func wait(_ what: String, until condition: () -> Bool) async throws {
        for _ in 0..<100 where !condition() { try await Task.sleep(for: .milliseconds(20)) }
        let met = condition()
        XCTAssertTrue(met, what)
    }
}
