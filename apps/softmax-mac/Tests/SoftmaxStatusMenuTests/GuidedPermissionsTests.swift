import AppKit
import SoftmaxCore
import SwiftUI
import XCTest
@testable import Softmax

final class GuidedPermissionsTests: XCTestCase {
    @MainActor
    func testExplicitButtonReopensEveryCurrentPaneWithoutAdvancingOrRemembering() async throws {
        let suite = "GuidedPermissionsTests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let model = ShellModel(testing: true)
        model.permissions = .init(microphone: .denied, inputMonitoring: .notGranted)
        for permission in GuidedPermission.allCases {
            var panes: [String] = []
            let flow = GuidedPermissions(defaults: defaults, openPrivacy: { panes.append($0) }, requestMicrophone: {})
            defer { flow.stop() }
            flow.begin(model: model, skipping: Set(GuidedPermission.allCases.prefix(permission.rawValue)))
            await flow.advance()
            XCTAssertEqual(panes, [permission.privacyPane])
            await flow.advance()
            XCTAssertEqual(panes.count, 1, "polling must not repeatedly open Settings")
            await flow.openCurrentSettings()
            await flow.openCurrentSettings()
            XCTAssertEqual(panes, Array(repeating: permission.privacyPane, count: 3))
            XCTAssertEqual(flow.step, permission)
            XCTAssertEqual(flow.declined, [])
            flow.stop()
            await flow.openCurrentSettings()
            XCTAssertEqual(panes.count, 3, "a retired button cannot reopen Settings")
        }
    }

    @MainActor
    func testUnaskedMicrophoneButtonPromptsInsteadOfOpeningSettings() async {
        let model = ShellModel(testing: true)
        model.permissions = .init(microphone: .notDetermined, inputMonitoring: .notGranted)
        var prompts = 0
        var panes: [String] = []
        // Suppress only the automatic first-step request, so this exercises the
        // same explicit action as the button with a still-unasked microphone.
        let flow = GuidedPermissions(requestOverride: { _ in }, openPrivacy: { panes.append($0) },
                                     requestMicrophone: { prompts += 1 })
        defer { flow.stop() }
        flow.begin(model: model)
        await flow.advance()
        await flow.openCurrentSettings()
        XCTAssertEqual(prompts, 1)
        XCTAssertTrue(panes.isEmpty)
        model.permissions.microphone = .denied
        await flow.openCurrentSettings()
        XCTAssertEqual(prompts, 1)
        XCTAssertEqual(panes, [GuidedPermission.microphone.privacyPane])
    }

    @MainActor
    func testPanelTracksHostedContentAtEveryTextSizeAndAppearance() async throws {
        // Exercise the production SoftmaxWindowRoot, not a duplicate theme.
        let defaults = UserDefaults.standard
        let saved = ["textScale", "appearance"].map { ($0, defaults.object(forKey: $0)) }
        defer { for (key, value) in saved {
            if let value { defaults.set(value, forKey: key) } else { defaults.removeObject(forKey: key) }
        } }
        let model = ShellModel(testing: true)
        let flow = GuidedPermissions(requestOverride: { _ in })
        defer { flow.stop() }
        flow.begin(model: model, skipping: [.microphone, .accessibility, .inputMonitoring])
        await flow.advance()
        let panel = try XCTUnwrap(flow.panel)
        let hosted = try XCTUnwrap(panel.contentView)
        XCTAssertTrue(SoftmaxWindowExclusionRegistry.shared
            .currentExcludedWindowNumbers(includeApplicationWindows: false).contains(panel.windowNumber))
        var standardHeight: CGFloat = 0
        for appearance in ["Light", "Dark"] {
            for scale in [1.0, 1.3, 1.6] {
                defaults.set(appearance, forKey: "appearance")
                defaults.set(scale, forKey: "textScale")
                // Allow AppStorage, SwiftUI layout and the geometry callback to settle.
                for _ in 0..<10 {
                    try await Task.sleep(for: .milliseconds(30))
                    hosted.layoutSubtreeIfNeeded()
                }
                let fit = hosted.fittingSize
                XCTAssertEqual(hosted.bounds.width, 460 + 160 * (scale - 1), accuracy: 1)
                XCTAssertGreaterThan(fit.height, 235, "longest step must not retain the old fixed height")
                XCTAssertLessThanOrEqual(fit.height, hosted.bounds.height + 1)
                XCTAssertLessThanOrEqual(fit.width, hosted.bounds.width + 1)
                XCTAssertEqual(panel.contentLayoutRect.height, hosted.bounds.height, accuracy: 1)
                if scale == 1 { standardHeight = hosted.bounds.height }
                else { XCTAssertGreaterThan(hosted.bounds.height, standardHeight) }
                // Start at the window: AppKit can expose the SwiftUI AX root
                // as a window child rather than as a native hosting subview.
                let elements = accessibilityElements(panel)
                let identifiers = elements.compactMap { accessibilityAttribute(.identifier, of: $0) as? String }
                let screenBounds = panel.convertToScreen(hosted.convert(hosted.bounds, to: nil))
                for id in ["permissions.heading", "permissions.explanation", "permissions.relaunch", "permissions.open_settings"] {
                    let element = try XCTUnwrap(elements.first {
                        accessibilityAttribute(.identifier, of: $0) as? String == id
                    }, "\(id); exposed identifiers: \(identifiers); node types: \(elements.map { String(describing: type(of: $0)) })")
                    let position = try XCTUnwrap(accessibilityAttribute(.position, of: element) as? NSValue, id)
                    let size = try XCTUnwrap(accessibilityAttribute(.size, of: element) as? NSValue, id)
                    let rect = NSRect(origin: position.pointValue, size: size.sizeValue)
                    XCTAssertGreaterThan(rect.height, 0, id)
                    XCTAssertTrue(screenBounds.insetBy(dx: -1, dy: -1).contains(rect), "\(id) clipped at \(appearance) \(scale)")
                }
                // A 1x renderer is intentional: Retina-only raster checks can
                // hide weak small-text contrast. Verify actual shared token pairs.
                try assertContrastAtOneX(appearance: appearance)
            }
        }
        let number = panel.windowNumber
        flow.stop()
        XCTAssertNil(flow.panel)
        XCTAssertFalse(SoftmaxWindowExclusionRegistry.shared
            .currentExcludedWindowNumbers(includeApplicationWindows: false).contains(number))
    }

    @MainActor
    private func accessibilityAttribute(_ attribute: NSAccessibility.Attribute, of object: NSObject) -> Any? {
        // SwiftUI's internal AX nodes can implement the informal AppKit API
        // without declaring NSAccessibilityProtocol conformance. Do not prune
        // those nodes (or the ignored hosting views leading to them).
        // SwiftUI also exposes modern selectors on objects that do not declare
        // the protocol. Query those before the legacy attribute API. Inherited
        // protocol stubs may return nil, so conformance alone is not a result.
        let modernName: String?
        switch attribute {
        case .children: modernName = "accessibilityChildren"
        case .identifier: modernName = "accessibilityIdentifier"
        default: modernName = nil
        }
        if let modernName {
            let selector = NSSelectorFromString(modernName)
            if object.responds(to: selector),
               let value = object.perform(selector)?.takeUnretainedValue() {
                if attribute != .children || !(value as? [Any] ?? []).isEmpty { return value }
            }
        }
        if let element = object as? NSAccessibilityProtocol {
            switch attribute {
            case .position: return NSValue(point: element.accessibilityFrame().origin)
            case .size: return NSValue(size: element.accessibilityFrame().size)
            default: break
            }
        }
        let selector = NSSelectorFromString("accessibilityAttributeValue:")
        guard object.responds(to: selector) else { return nil }
        return object.perform(selector, with: attribute.rawValue)?.takeUnretainedValue()
    }

    @MainActor
    private func accessibilityElements(_ object: Any) -> [NSObject] {
        var visited: Set<ObjectIdentifier> = []
        func visit(_ object: Any) -> [NSObject] {
            guard let node = object as? NSObject,
                  visited.insert(ObjectIdentifier(node)).inserted else { return [] }
            let children = accessibilityAttribute(.children, of: node) as? [Any] ?? []
            // NSHostingView may itself be ignored by AX. Its native descendants
            // still lead to SwiftUI's exposed elements.
            let subviews = (node as? NSView)?.subviews ?? []
            let content = (node as? NSWindow)?.contentView.map { [$0] } ?? []
            return [node] + (children + subviews + content).flatMap { visit($0) }
        }
        return visit(object)
    }

    @MainActor
    func testAccessibilityTraversalIncludesInformalNodesAndIgnoredViewDescendants() {
        let heading = InformalAccessibilityNode(attributes: [
            NSAccessibility.Attribute.identifier.rawValue: "permissions.heading"
        ])
        let group = InformalAccessibilityNode(attributes: [
            NSAccessibility.Attribute.children.rawValue: [heading]
        ])
        XCTAssertFalse(group is NSAccessibilityProtocol)
        XCTAssertTrue(accessibilityElements(group).contains { $0 === heading })
        XCTAssertEqual(accessibilityAttribute(.identifier, of: heading) as? String, "permissions.heading")

        let host = NSView()
        let child = NSView()
        host.addSubview(child)
        let elements = accessibilityElements(host)
        XCTAssertEqual(elements.filter { $0 === child }.count, 1)

        let modern = ModernAccessibilityNode(children: [heading])
        XCTAssertFalse(modern is NSAccessibilityProtocol)
        XCTAssertEqual(accessibilityAttribute(.identifier, of: modern) as? String, "modern.group")
        XCTAssertTrue(accessibilityElements(modern).contains { $0 === heading })

        // An NSView conforms to the modern protocol but can implement the
        // legacy bridge instead. Nil modern values must not hide that bridge.
        let legacyView = LegacyAccessibilityView()
        legacyView.nodes = [heading]
        XCTAssertTrue(accessibilityElements(legacyView).contains { $0 === heading })
        let window = NSWindow(contentRect: .zero, styleMask: [], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = legacyView
        defer { window.close() }
        XCTAssertTrue(accessibilityElements(window).contains { $0 === heading })
    }

    private final class ModernAccessibilityNode: NSObject {
        let nodes: [NSObject]
        init(children: [NSObject]) { nodes = children }
        @objc func accessibilityChildren() -> [NSObject] { nodes }
        @objc func accessibilityIdentifier() -> String { "modern.group" }
    }

    private final class LegacyAccessibilityView: NSView {
        var nodes: [NSObject] = []
        override func accessibilityChildren() -> [Any]? { nil }
        override func accessibilityAttributeValue(_ attribute: NSAccessibility.Attribute) -> Any? {
            attribute == .children ? nodes : super.accessibilityAttributeValue(attribute)
        }
    }

    // Deliberately does not conform to NSAccessibilityProtocol: this is the
    // informal Objective-C interface used by the SwiftUI AX bridge.
    private final class InformalAccessibilityNode: NSObject {
        let attributes: [String: Any]
        init(attributes: [String: Any]) { self.attributes = attributes }
        override func accessibilityAttributeValue(_ attribute: NSAccessibility.Attribute) -> Any? {
            attributes[attribute.rawValue]
        }
    }

    @MainActor
    private func assertContrastAtOneX(appearance: String) throws {
        let dark = appearance == "Dark"
        let background = dark ? SoftmaxDesignTokens.Dark.background : SoftmaxDesignTokens.Light.background
        let surface = dark ? SoftmaxDesignTokens.Dark.surface : SoftmaxDesignTokens.Light.surface
        let ink = dark ? SoftmaxDesignTokens.Dark.ink : SoftmaxDesignTokens.Light.ink
        let muted = dark ? SoftmaxDesignTokens.Dark.muted : SoftmaxDesignTokens.Light.muted
        for pair in [(ink, background), (muted, background), (ink, surface), (muted, surface)] {
            let renderer = ImageRenderer(content: HStack(spacing: 0) {
                Rectangle().fill(pair.0).frame(width: 1, height: 1)
                Rectangle().fill(pair.1).frame(width: 1, height: 1)
            })
            renderer.scale = 1
            let image = try XCTUnwrap(renderer.cgImage)
            XCTAssertEqual(image.width, 2)
            let bitmap = NSBitmapImageRep(cgImage: image)
            func luminance(_ x: Int) throws -> Double {
                let color = try XCTUnwrap(bitmap.colorAt(x: x, y: 0)?.usingColorSpace(.sRGB))
                let channels = [color.redComponent, color.greenComponent, color.blueComponent].map { value in
                    value <= 0.04045 ? value / 12.92 : pow((value + 0.055) / 1.055, 2.4)
                }
                return 0.2126 * channels[0] + 0.7152 * channels[1] + 0.0722 * channels[2]
            }
            let (a, b) = try (luminance(0), luminance(1))
            XCTAssertGreaterThanOrEqual((max(a, b) + 0.05) / (min(a, b) + 0.05), 4.5)
        }
    }

    @MainActor
    func testStoppedFlowCannotBeRestartedByQueuedAdvance() async {
        var requests = 0
        let flow = GuidedPermissions(requestOverride: { _ in requests += 1 })
        let model = ShellModel()
        flow.begin(model: model)
        // Same ordering as focus/skip enqueue followed by Stop: the task does
        // not execute until this actor yields, after stop invalidates the flow.
        let queued = Task { await flow.advance() }
        flow.stop()
        await queued.value
        XCTAssertNil(flow.step)
        XCTAssertEqual(requests, 0)
        XCTAssertFalse(NSApp.windows.contains { $0.title == "Softmax permissions" && $0.isVisible })
    }

    @MainActor
    func testPassedOverPermissionsAreRememberedUntilGranted() async throws {
        let suite = "GuidedPermissionsTests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let model = ShellModel(testing: true)
        model.permissions = .init(microphone: .granted, inputMonitoring: .granted)
        let flow = GuidedPermissions(defaults: defaults, requestOverride: { _ in })
        XCTAssertEqual(flow.declined, [])
        flow.begin(model: model)
        flow.decline()
        XCTAssertEqual(flow.declined, [.accessibility, .screenRecording])
        let next = GuidedPermissions(defaults: defaults)
        XCTAssertEqual(next.declined, flow.declined, "a relaunch must not ask again")
        next.forgetDeclined(granted: [.accessibility])
        XCTAssertEqual(next.declined, [.screenRecording])
    }
}
