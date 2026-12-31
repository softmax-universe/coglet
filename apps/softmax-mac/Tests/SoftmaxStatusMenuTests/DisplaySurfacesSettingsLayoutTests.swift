import AppKit
import SoftmaxCore
import SwiftUI
import XCTest
@testable import Softmax

// Deliberately does not conform to NSAccessibilityProtocol. Like the virtual
// node observed in CI, it only exposes the modern Objective-C selectors.
private final class ModernAccessibilityNode: NSObject {
    let name: String
    let enabled: Bool
    let children: [NSObject]

    init(name: String, enabled: Bool, children: [NSObject] = []) {
        self.name = name
        self.enabled = enabled
        self.children = children
    }

    @objc func accessibilityRole() -> String { "AXButton" }
    @objc func accessibilityTitle() -> String { name }
    @objc func accessibilityChildren() -> [NSObject] { children }
    @objc func isAccessibilityEnabled() -> Bool { enabled }
}

/// Dedicated to the entry row, not the file picker or its PDF behavior.
@MainActor final class DisplaySurfacesSettingsLayoutTests: XCTestCase {
    func testActionsAndStatusFitEveryTextSizeAndStateWithOneXContrast() throws {
        // SwiftUI lazily creates virtual accessibility children only when an AX
        // client requests them. The unit-test process has no such client: the
        // failing CI tree stopped at HostingScrollView despite valid row frames.
        // Opt this process into manual/enhanced AX before creating hosting views.
        // These process-local AX client attributes do not request TCC permission
        // or change the user's VoiceOver state. Restore both after the matrix.
        let application = NSApplication.shared
        let attributes = ["AXManualAccessibility", "AXEnhancedUserInterface"].map {
            NSAccessibility.Attribute(rawValue: $0)
        }
        let previous = attributes.map {
            application.accessibilityAttributeValue($0) ?? NSNumber(value: false)
        }
        for attribute in attributes {
            application.accessibilitySetValue(NSNumber(value: true), forAttribute: attribute)
        }
        defer {
            for (attribute, value) in zip(attributes, previous) {
                application.accessibilitySetValue(value, forAttribute: attribute)
            }
        }

        // Settings opens at 760 × 540; Windows.swift reserves 181 pt for its sidebar.
        // Also exercise a narrower detail proposal so the action pair must stack.
        for width in [579.0, 360.0] {
            for enabled in [true, false] {
                for scale in [1.0, 1.3, 1.6] {
                    for scheme in [ColorScheme.light, .dark] {
                        try check(width: width, enabled: enabled, scale: scale, scheme: scheme)
                    }
                }
            }
        }
    }

    private func check(width: CGFloat, enabled: Bool, scale: Double, scheme: ColorScheme) throws {
        let context = "width=\(width) enabled=\(enabled) scale=\(scale) \(scheme)"
        let model = ShellModel(testing: true)
        model.displaySurfaces.setEnabled(enabled)
        var frames: [String: CGRect] = [:]
        let surface = scheme == .dark ? SoftmaxDesignTokens.Dark.surface : SoftmaxDesignTokens.Light.surface
        let size = NSSize(width: width, height: 540)
        let row = DisplaySurfacesSettings(model: model, layoutFrameChanged: { frames[$0] = $1 })
        let host = NSHostingView(rootView: Group {
            if width == 579 {
                // The actual grouped Form proposal at the minimum Settings window size,
                // including native row insets (not just a generously sized bare row).
                Form {
                    Section { row.listRowBackground(surface) }
                }
                .formStyle(.grouped)
                .scrollContentBackground(.hidden)
            } else {
                row.padding(20)
            }
        }
            .softmaxFont(SoftmaxDesignTokens.fontBody, weight: .semibold)
            .frame(width: size.width, height: size.height, alignment: .topLeading)
            .background(surface)
            .modifier(SoftmaxTheme(paintsBackground: false))
            .environment(\.groupedSettingsText, true)
            .environment(\.softmaxTextScale, scale)
            .environment(\.displayScale, 1)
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
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.2))
        window.display()

        let viewport = host.bounds.insetBy(dx: 19.5, dy: 19.5)
        for id in ["title", "status", "url", "file", "urlLabel", "fileLabel"] {
            let frame = try XCTUnwrap(frames[id], "\(context) \(id)")
            XCTAssertGreaterThan(frame.width, 0, context)
            XCTAssertGreaterThan(frame.height, 0, context)
            XCTAssertTrue(viewport.contains(frame), "\(context) \(id): \(frame)")
        }
        let title = try XCTUnwrap(frames["title"])
        let status = try XCTUnwrap(frames["status"])
        let url = try XCTUnwrap(frames["url"])
        let file = try XCTUnwrap(frames["file"])
        XCTAssertFalse(url.intersects(file), context)
        for action in [url, file] {
            XCTAssertFalse(action.intersects(title), context)
            XCTAssertFalse(action.intersects(status), context)
        }
        XCTAssertFalse(title.intersects(status), context)
        let statusText = enabled ? "0 open (max \(DisplaySurfaceManager.maxSurfaces))."
            : "Turn on the Display surfaces plugin in Settings → Plugins."
        let font = NSFont.systemFont(ofSize: SettingsTypography.subtitleSize * scale, weight: .semibold)
        let needed = (statusText as NSString).boundingRect(
            with: NSSize(width: status.width, height: .greatestFiniteMagnitude),
            options: [.usesLineFragmentOrigin, .usesFontLeading], attributes: [.font: font]).height
        XCTAssertGreaterThanOrEqual(status.height + 1, needed, context)
        if !enabled && width == 360 && scale == 1.6 {
            XCTAssertGreaterThan(status.height, NSLayoutManager().defaultLineHeight(for: font) * 1.5, context)
            XCTAssertGreaterThanOrEqual(min(url.minY, file.minY), status.maxY, context)
            XCTAssertGreaterThanOrEqual(file.minY, url.maxY, context)
        }

        // SwiftUI can vend virtual AX children that implement the informal
        // NSObject accessibility API without conforming to NSAccessibilityProtocol.
        // Do not drop those nodes with a protocol cast: that prunes the subtree
        // before reaching its buttons. Read both public AppKit representations.
        let accessible = accessibilityElements(window)
        let buttons = accessible.filter { accessibilityValue($0, .role) as? String == "AXButton" }
        let buttonDescriptions = buttons.map {
            "title=\(accessibilityValue($0, .title) ?? "nil") description=\(accessibilityValue($0, .description) ?? "nil")"
        }
        XCTAssertFalse(buttons.isEmpty, "\(context) AX tree: \(accessible.map { "\(type(of: $0)): \(accessibilityValue($0, .role) ?? "nil")" })")
        for (id, label) in [("url", "Open URL in Surface…"), ("file", "Open File in Surface…")] {
            // Native text buttons expose AXTitle; an overridden accessible
            // name can use AXDescription. Require the complete name, role and
            // enabled value even for virtual SwiftUI elements.
            let button = try XCTUnwrap(buttons.first {
                accessibilityValue($0, .title) as? String == label
                    || accessibilityValue($0, .description) as? String == label
            }, "\(context) expected \(label); buttons: \(buttonDescriptions)")
            let axEnabled = try XCTUnwrap(accessibilityValue(button, .enabled) as? NSNumber,
                                         "Missing AXEnabled: \(context) \(label)")
            XCTAssertEqual(axEnabled.boolValue, enabled, context)
            let labelFrame = try XCTUnwrap(frames[id + "Label"])
            let buttonFrame = try XCTUnwrap(frames[id])
            // Fixed-size Text is measured before clipping; require its complete
            // layout rectangle inside both its button and the detail viewport.
            XCTAssertTrue(buttonFrame.insetBy(dx: -1, dy: -1).contains(labelFrame), context)
            XCTAssertTrue(viewport.contains(labelFrame), "Complete label: \(context)")
        }
        let ids = model.appControls.registrationInventory().map(\.id)
        for id in ["settings.connections.display_surface_open_url", "settings.connections.display_surface_open_file"] {
            XCTAssertEqual(ids.filter { $0 == id }.count, 1, "One visible local-only registration: \(context)")
        }

        let bitmap = try XCTUnwrap(NSBitmapImageRep(bitmapDataPlanes: nil,
            pixelsWide: Int(width), pixelsHigh: 540, bitsPerSample: 8, samplesPerPixel: 4,
            hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0))
        bitmap.size = size // explicitly 1x, even on a Retina CI screen
        host.cacheDisplay(in: host.bounds, to: bitmap)
        let background = try luminance(bitmap, x: Int(width) - 4, y: 536)
        XCTAssertEqual(background < 0.5, scheme == .dark, context)
        // Native disabled controls are WCAG-exempt; status/title must remain readable
        // in both states. Enabled button labels must also retain readable ink.
        for id in enabled ? ["title", "status", "url", "file"] : ["title", "status"] {
            // Sample the label itself, never native button borders or chrome.
            let frame = try XCTUnwrap(frames[(id == "url" || id == "file") ? id + "Label" : id])
            var readable = 0
            for y in max(0, Int(frame.minY))..<min(540, Int(frame.maxY)) {
                for x in max(0, Int(frame.minX))..<min(Int(width), Int(frame.maxX)) {
                    let ink = try luminance(bitmap, x: x, y: y)
                    if (max(ink, background) + 0.05) / (min(ink, background) + 0.05) >= 4.5 { readable += 1 }
                }
            }
            XCTAssertGreaterThan(readable, 20, "1x readable ink \(id) \(context)")
        }
    }

    // CI now reaches a SwiftUI AccessibilityNode, but its legacy AXRole is nil
    // and it does not declare NSAccessibilityProtocol conformance. SwiftUI's
    // virtual nodes implement the public modern selectors by duck typing.
    // Query those selectors, not just formal protocol conformance or the
    // deprecated attribute API. Keep this bridge confined to the test fixture.
    private func accessibilityObject(_ object: NSObject, _ name: String) -> Any? {
        let selector = NSSelectorFromString(name)
        guard object.responds(to: selector) else { return nil }
        return object.perform(selector)?.takeUnretainedValue()
    }

    private func legacyAccessibilityValue(_ object: NSObject, _ attribute: NSAccessibility.Attribute) -> Any? {
        // AppKit declares this informal API on NSObject, but does not install
        // its implementation on every subclass. Modern-only nodes (including
        // our regression fixture) must never receive an unsupported message.
        guard object.responds(to: NSSelectorFromString("accessibilityAttributeValue:")) else { return nil }
        return object.accessibilityAttributeValue(attribute)
    }

    private func accessibilityValue(_ object: NSObject, _ attribute: NSAccessibility.Attribute) -> Any? {
        let name: String
        switch attribute {
        case .role: name = "accessibilityRole"
        case .title: name = "accessibilityTitle"
        case .description: name = "accessibilityLabel"
        case .enabled:
            let selector = NSSelectorFromString("isAccessibilityEnabled")
            if object.responds(to: selector) {
                // BOOL is not an object: unlike the string/array getters it
                // must be called with its actual Objective-C return ABI.
                typealias Enabled = @convention(c) (AnyObject, Selector) -> Bool
                let enabled = unsafeBitCast(object.method(for: selector), to: Enabled.self)
                return NSNumber(value: enabled(object, selector))
            }
            return legacyAccessibilityValue(object, attribute)
        default: return legacyAccessibilityValue(object, attribute)
        }
        return accessibilityObject(object, name) ?? legacyAccessibilityValue(object, attribute)
    }

    private func accessibilityElements(_ root: NSObject) -> [NSObject] {
        var visited = Set<ObjectIdentifier>()
        func visit(_ object: NSObject) -> [NSObject] {
            guard visited.insert(ObjectIdentifier(object)).inserted else { return [] }
            let legacy = legacyAccessibilityValue(object, .children) as? [NSObject] ?? []
            let modern = accessibilityObject(object, "accessibilityChildren") as? [NSObject] ?? []
            return [object] + (legacy + modern).flatMap { visit($0) }
        }
        return visit(root)
    }

    // Exercise the exact virtual-node contract independently of SwiftUI's
    // lifecycle. In particular, do not regress to pruning non-protocol nodes.
    func testAccessibilityTraversalIncludesDuckTypedModernNodes() throws {
        let url = ModernAccessibilityNode(name: "Open URL in Surface…", enabled: true)
        let file = ModernAccessibilityNode(name: "Open File in Surface…", enabled: false)
        let root = ModernAccessibilityNode(name: "root", enabled: true, children: [url, file])
        let nodes = accessibilityElements(root)
        XCTAssertEqual(nodes.count, 3)
        XCTAssertFalse(root.responds(to: NSSelectorFromString("accessibilityAttributeValue:")))
        XCTAssertNil(legacyAccessibilityValue(root, .children))
        XCTAssertNil(accessibilityValue(url, .description))
        XCTAssertNil(accessibilityValue(url, .value))
        XCTAssertEqual(accessibilityElements(NSObject()).count, 1)
        XCTAssertTrue(nodes.contains { $0 === url })
        XCTAssertTrue(nodes.contains { $0 === file })
        XCTAssertEqual(accessibilityValue(url, .role) as? String, "AXButton")
        XCTAssertEqual(accessibilityValue(url, .title) as? String, "Open URL in Surface…")
        XCTAssertEqual(accessibilityValue(file, .title) as? String, "Open File in Surface…")
        XCTAssertEqual((accessibilityValue(url, .enabled) as? NSNumber)?.boolValue, true)
        XCTAssertEqual((accessibilityValue(file, .enabled) as? NSNumber)?.boolValue, false)
    }

    private func luminance(_ bitmap: NSBitmapImageRep, x: Int, y: Int) throws -> Double {
        let rgb = try XCTUnwrap(bitmap.colorAt(x: x, y: y)?.usingColorSpace(.sRGB))
        func linear(_ v: CGFloat) -> Double {
            v <= 0.04045 ? Double(v) / 12.92 : pow((Double(v) + 0.055) / 1.055, 2.4)
        }
        return 0.2126 * linear(rgb.redComponent) + 0.7152 * linear(rgb.greenComponent)
            + 0.0722 * linear(rgb.blueComponent)
    }
}
