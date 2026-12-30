import AppKit
import SoftmaxCore
import SoftmaxAppSurface
import SwiftUI
import XCTest
@testable import Softmax

/// Actual production leaves at the 760 pt window's 579 pt Settings detail width.
/// Native rendering only; no network discovery, credentials, or shared defaults.
@MainActor
final class PluginSettingsTextTests: XCTestCase {
    private let size = NSSize(width: 579, height: 2200)
    private let error = "Host must be a name or IP address only: no vnc://, user:password@, port or path."

    func testScreenSharingAndExternalNoticesGrowFitAndHaveContrast() throws {
        for scheme in [ColorScheme.light, .dark] {
            var heights: [String: CGFloat] = [:]
            for scale in [1.0, 1.6] {
                let suite = "PluginSettingsTextTests." + UUID().uuidString
                let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
                defer { defaults.removePersistentDomain(forName: suite) }
                let store = RemoteComputerStore(defaults: defaults)
                store.save([])
                let model = ShellModel(testing: true)
                var frames: [String: CGRect] = [:]
                let report: (String, CGRect) -> Void = { frames[$0] = $1 }
                let content = VStack(alignment: .leading, spacing: 12) {
                    ScreenSharingSettings(model: model, store: store, failure: error,
                                          importFailure: "Tailscale peers could not be imported. Try again.",
                                          frameChanged: report)
                    ExternalAdapterNotices(discoveryFailed: true, isEmpty: true, frameChanged: report)
                }
                try hosted(content, scale: scale, scheme: scheme) { host in
                    let bitmap = try raster(host)
                    for id in ["help", "empty", "error", "discovered.empty", "discovered.error",
                               "external.help", "external.empty", "external.error"] {
                        let frame = try XCTUnwrap(frames[id], id)
                        XCTAssertTrue(host.bounds.insetBy(dx: 19, dy: 19).contains(frame), "\(id): \(frame)")
                        XCTAssertGreaterThan(frame.height, 0, id)
                        let font = NSFont.systemFont(ofSize: 13 * scale, weight: .semibold)
                        XCTAssertGreaterThanOrEqual(frame.height + 1, NSLayoutManager().defaultLineHeight(for: font), id)
                        if scale == 1 { heights[id] = frame.height }
                        else { XCTAssertGreaterThan(frame.height, try XCTUnwrap(heights[id]), id) }
                        try assertContrast(bitmap, frame: frame, scheme: scheme, id: id)
                    }
                }
            }
        }
    }

    func testSavedAndNewComputerFieldsFitAndAreNotSqueezed() throws {
        for scheme in [ColorScheme.light, .dark] {
            for scale in [1.0, 1.6] {
                let suite = "PluginSettingsTextTests." + UUID().uuidString
                let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
                defer { defaults.removePersistentDomain(forName: suite) }
                let store = RemoteComputerStore(defaults: defaults)
                store.save([RemoteComputer(id: "fixture", name: "Work computer", aliases: ["office"], host: "office.local")])
                let model = ShellModel(testing: true)
                var frames: [String: CGRect] = [:]
                try hosted(VStack(alignment: .leading, spacing: 12) {
                    ScreenSharingSettings(model: model, store: store, frameChanged: { frames[$0] = $1 })
                }, scale: scale, scheme: scheme) { host in
                    for row in ["fixture", "new"] {
                        let prefix = "settings.plugins.screen-sharing.\(row)."
                        var previous: CGRect?
                        for field in ["name", "aliases", "host"] {
                            let frame = try XCTUnwrap(frames[prefix + field], prefix + field)
                            XCTAssertTrue(host.bounds.insetBy(dx: 19, dy: 19).contains(frame))
                            XCTAssertGreaterThan(frame.width, 450, "Each field needs the detail width, not a squeezed third")
                            XCTAssertGreaterThan(frame.height, 16 * scale)
                            XCTAssertGreaterThanOrEqual(frame.height, ceil(25 * scale), prefix + field)
                            if let previous { XCTAssertGreaterThanOrEqual(frame.minY, previous.maxY) }
                            previous = frame
                        }
                        for action in row == "new" ? ["add"] : ["save", "remove"] {
                            let frame = try XCTUnwrap(frames[prefix + action])
                            XCTAssertTrue(host.bounds.insetBy(dx: 19, dy: 19).contains(frame))
                            XCTAssertGreaterThanOrEqual(frame.minY, try XCTUnwrap(previous).maxY)
                        }
                    }
                }
            }
        }
    }

    func testGoogleAccountCardsFitAtBothSizesAndAppearances() throws {
        let registry = ControlRegistry(revision: 0, interactionAllowed: { _ in true }) { _ in "plugins" }
        for scheme in [ColorScheme.light, .dark] {
            for scale in [1.0, 1.6] {
                for (expired, isDefault) in [(false, false), (false, true), (true, false), (true, true)] {
                    var frames: [String: CGRect] = [:]
                    let account = LinkedAccount(id: "fixture", address: "long.synthetic.account@example.invalid",
                                                expired: expired, isDefault: isDefault)
                    let card = GoogleAccountCard(account: account, number: 1, registry: registry,
                        failure: { XCTFail("Unexpected control failure: \($0)") },
                        makeDefault: { XCTFail("Rendering changed default") },
                        signInAgain: { XCTFail("Rendering started sign-in") },
                        disconnect: { XCTFail("Rendering disconnected") }, frameChanged: { frames[$0] = $1 })
                    // Inspect the actual row rendered below, not a duplicate fixture label.
                    // Expiration adds a warning; it must never remove the account identity.
                    XCTAssertEqual(card.identity.summary, account.address)
                    XCTAssertEqual(card.identity.notes.map(\.text), expired ? ["Sign-in expired"] : [])
                    try hosted(card, scale: scale, scheme: scheme) { host in
                        var ids = ["identity", "disconnect", "disconnect-warning"]
                        if expired { ids.append("again") }
                        if isDefault || !expired { ids.append("default") }
                        let identity = try XCTUnwrap(frames["identity"])
                        XCTAssertGreaterThanOrEqual(identity.height, 54)
                        let bitmap = try raster(host)
                        for id in ids {
                            let frame = try XCTUnwrap(frames[id], id)
                            XCTAssertTrue(host.bounds.insetBy(dx: 19, dy: 19).contains(frame), "\(id): \(frame)")
                            XCTAssertGreaterThan(frame.height, 0)
                            if id != "identity" { XCTAssertGreaterThanOrEqual(frame.minY, identity.maxY) }
                            if id == "disconnect-warning" {
                                XCTAssertGreaterThanOrEqual(frame.minY, try XCTUnwrap(frames["disconnect"]).maxY)
                            }
                            // Custom ink includes the always-visible warning; buttons keep native styles.
                            if id == "identity" || id == "disconnect-warning" || (id == "default" && isDefault) {
                                try assertContrast(bitmap, frame: frame, scheme: scheme, id: id)
                            }
                        }
                    }
                    let narrow = NSHostingController(rootView: card.environment(\.softmaxTextScale, scale))
                        .sizeThatFits(in: CGSize(width: 300, height: 2000))
                    XCTAssertLessThanOrEqual(narrow.width, 300.5)
                }
            }
        }
    }

    private func hosted<Content: View>(_ content: Content, scale: Double, scheme: ColorScheme,
                                       check: (NSView) throws -> Void) throws {
        let host = NSHostingView(rootView: content.padding(20)
            .frame(width: size.width, height: size.height, alignment: .topLeading)
            .modifier(SoftmaxTheme())
            .environment(\.groupedSettingsText, true)
            .environment(\.softmaxTextScale, scale)
            .environment(\.colorScheme, scheme))
        host.sizingOptions = []
        let window = NSWindow(contentRect: NSRect(origin: .zero, size: size),
                              styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.appearance = NSAppearance(named: scheme == .dark ? .darkAqua : .aqua)
        window.contentView = host
        defer { window.contentView = nil; window.close() }
        host.frame = NSRect(origin: .zero, size: size)
        window.orderBack(nil)
        host.layoutSubtreeIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.3))
        window.display()
        try check(host)
    }

    private func raster(_ host: NSView) throws -> NSBitmapImageRep {
        let bitmap = try XCTUnwrap(NSBitmapImageRep(
            bitmapDataPlanes: nil, pixelsWide: Int(size.width), pixelsHigh: Int(size.height),
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
            colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0))
        bitmap.size = size // explicit 1x raster, independent of CI display backing scale
        host.cacheDisplay(in: host.bounds, to: bitmap)
        return bitmap
    }

    private func assertContrast(_ bitmap: NSBitmapImageRep, frame: CGRect, scheme: ColorScheme, id: String) throws {
        let background = try luminance(bitmap, x: bitmap.pixelsWide - 4, y: bitmap.pixelsHigh - 4)
        XCTAssertEqual(background < 0.5, scheme == .dark, id)
        var best = 1.0
        for y in max(0, Int(frame.minY))..<min(bitmap.pixelsHigh, Int(frame.maxY)) {
            for x in max(0, Int(frame.minX))..<min(bitmap.pixelsWide, Int(frame.maxX)) {
                let ink = try luminance(bitmap, x: x, y: y)
                best = max(best, (max(ink, background) + 0.05) / (min(ink, background) + 0.05))
            }
        }
        XCTAssertGreaterThanOrEqual(best, 4.5, "1x \(scheme) \(id)")
    }

    private func luminance(_ bitmap: NSBitmapImageRep, x: Int, y: Int) throws -> Double {
        let color = try XCTUnwrap(bitmap.colorAt(x: x, y: y)?.usingColorSpace(.sRGB))
        func linear(_ value: CGFloat) -> Double {
            value <= 0.04045 ? Double(value) / 12.92 : pow((Double(value) + 0.055) / 1.055, 2.4)
        }
        return 0.2126 * linear(color.redComponent) + 0.7152 * linear(color.greenComponent) + 0.0722 * linear(color.blueComponent)
    }
}
