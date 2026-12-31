import AppKit
import MapKit
import SoftmaxCore
import SwiftUI
import XCTest
@testable import Softmax

/// Native geometry and 1x rendering, not a fittingSize-only test. No Maps launch/directions.
@MainActor final class MapSurfaceShortWindowTests: XCTestCase {
    private let minimum = NSSize(width: 320, height: 240)
    private let pinLabel = String(repeating: "Long selected location label ", count: 35) + "PIN END"
    private let routeLabel = String(repeating: "Long supplied route label ", count: 35) + "ROUTE END"

    func testMinimumViewportSelectionAndResizeInBothAppearancesAndTextSizes() async throws {
        for scheme in [ColorScheme.light, .dark] {
            for scale in [1.0, 1.6] { // Standard and the maximum supported Settings Text size.
                for hasRoute in [false, true] {
                    try await check(scheme: scheme, scale: scale, hasRoute: hasRoute)
                }
            }
        }
    }

    private func check(scheme: ColorScheme, scale: Double, hasRoute: Bool) async throws {
        let coordinate = DisplayMap.Coordinate(latitude: 10, longitude: 20)
        let map = DisplayMap(pins: [.init(coordinate: coordinate, label: pinLabel)],
            region: .init(center: coordinate, latitudeDelta: 1, longitudeDelta: 1),
            route: hasRoute ? .init(coordinates: [coordinate, .init(latitude: 11, longitude: 21)],
                                    label: routeLabel, etaSeconds: 120) : nil)
        var opened: MKMapItem?
        let session = MapSurfaceSession(map: map, opener: { item, _ in opened = item })
        var frames: [MapSurfaceElement: CGRect] = [:]
        let host = NSHostingView(rootView: MapSurfaceView(session: session, onFrame: { frames[$0] = $1 })
            .environment(\.softmaxTextScale, scale)
            .environment(\.colorScheme, scheme))
        host.sizingOptions = []
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 640, height: 480),
                              styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.appearance = NSAppearance(named: scheme == .dark ? .darkAqua : .aqua)
        window.contentView = host
        defer { window.contentView = nil; window.close(); session.release() }
        window.orderBack(nil)
        try await settle(host)
        let native = try XCTUnwrap(session.nativeMap)
        XCTAssertTrue(native.isScrollEnabled)
        XCTAssertTrue(native.isZoomEnabled)
        // Simulate the person's pan before resizing and selecting; layout must not reset it.
        native.setRegion(MKCoordinateRegion(center: CLLocationCoordinate2D(latitude: 12, longitude: 22),
            span: MKCoordinateSpan(latitudeDelta: 0.5, longitudeDelta: 0.5)), animated: false)
        let revision = session.revision
        window.setContentSize(minimum)
        try await settle(host)
        try assertViewport(frames, details: hasRoute)
        if hasRoute { try await assertDetails(host, frames: { frames }, text: routeLabel + " — supplied ETA: 2 min", scale: scale) }

        // Hold the map's visible area fixed across selection: MapKit may naturally adjust its
        // span as its viewport changes, so identity/revision and center are the stable contract.
        let panned = native.region
        session.select(session.annotations[0]) // Introduces a callout *after* the window was shrunk.
        try await settle(host)
        try assertViewport(frames, details: true)
        let detail = pinLabel + (hasRoute ? "\n" + routeLabel + " — supplied ETA: 2 min" : "")
        try await assertDetails(host, frames: { frames }, text: detail, scale: scale)
        session.openInMaps()
        XCTAssertEqual(opened?.name, pinLabel)
        XCTAssertEqual(opened?.placemark.coordinate.latitude, coordinate.latitude)
        XCTAssertEqual(opened?.placemark.coordinate.longitude, coordinate.longitude)
        XCTAssertTrue(session.nativeMap === native)
        XCTAssertEqual(session.revision, revision)
        XCTAssertEqual(native.region.center.latitude, panned.center.latitude, accuracy: 0.0001)
        XCTAssertEqual(native.region.center.longitude, panned.center.longitude, accuracy: 0.0001)

        if scale == 1 { try assertContrast(host, frames: frames) }
        let selectedMapHeight = try XCTUnwrap(frames[.map]).height
        session.deselect(session.annotations[0])
        try await settle(host)
        try assertViewport(frames, details: hasRoute)
        XCTAssertNil(session.selectedPin)
        if hasRoute {
            try await assertDetails(host, frames: { frames }, text: routeLabel + " — supplied ETA: 2 min", scale: scale)
        } else {
            XCTAssertTrue(scrollViews(host).filter { $0.hasVerticalScroller }.isEmpty)
            XCTAssertGreaterThan(try XCTUnwrap(frames[.map]).height, selectedMapHeight + 40)
        }
    }

    private func assertViewport(_ frames: [MapSurfaceElement: CGRect], details: Bool,
                                file: StaticString = #filePath, line: UInt = #line) throws {
        let viewport = CGRect(origin: .zero, size: minimum).insetBy(dx: -0.5, dy: -0.5)
        let elements: [MapSurfaceElement] = [.toolbar, .title, .action, .map] + (details ? [.details] : [])
        for element in elements {
            let frame = try XCTUnwrap(frames[element], file: file, line: line)
            XCTAssertTrue(viewport.contains(frame), "\(element): \(frame)", file: file, line: line)
            XCTAssertGreaterThan(frame.height, 0, file: file, line: line)
        }
        let toolbar = try XCTUnwrap(frames[.toolbar])
        let map = try XCTUnwrap(frames[.map])
        XCTAssertGreaterThanOrEqual(map.height, 79.5)
        XCTAssertGreaterThanOrEqual(map.minY, toolbar.maxY - 0.5)
        if details {
            let callout = try XCTUnwrap(frames[.details])
            XCTAssertGreaterThanOrEqual(callout.minY, map.maxY - 0.5)
            XCTAssertGreaterThanOrEqual(callout.height, 40) // More than a line even at Largest.
        }
    }

    private func assertDetails(_ host: NSView, frames: () -> [MapSurfaceElement: CGRect],
                               text: String, scale: Double) async throws {
        let details = try XCTUnwrap(frames()[.details])
        let scroll = try XCTUnwrap(scrollViews(host).first {
            let rect = host.convert($0.bounds, from: $0)
            return abs(rect.midY - details.midY) < 2
        })
        let document = try XCTUnwrap(scroll.documentView)
        // Start and end of the entire untruncated text must be reachable in the actual clip view.
        scroll.contentView.scroll(to: .zero)
        scroll.reflectScrolledClipView(scroll.contentView)
        try await settle(host)
        let top = try XCTUnwrap(frames()[.text])
        let font = NSFont.systemFont(ofSize: SoftmaxDesignTokens.fontBody * scale)
        let line = NSLayoutManager().defaultLineHeight(for: font)
        let needed = (text as NSString).boundingRect(
            with: NSSize(width: top.width, height: .greatestFiniteMagnitude),
            options: [.usesLineFragmentOrigin, .usesFontLeading], attributes: [.font: font]).height
        XCTAssertGreaterThanOrEqual(top.height + line / 2, needed, "Full detail text must wrap, not truncate")
        XCTAssertGreaterThan(document.frame.height, scroll.contentView.bounds.height)
        XCTAssertGreaterThan(top.intersection(details).height, line / 2)
        let end = max(0, document.frame.height - scroll.contentView.bounds.height)
        scroll.contentView.scroll(to: NSPoint(x: 0, y: document.isFlipped ? end : 0))
        scroll.reflectScrolledClipView(scroll.contentView)
        try await settle(host)
        let bottom = try XCTUnwrap(frames()[.text])
        XCTAssertLessThan(bottom.minY, top.minY - line)
        XCTAssertLessThanOrEqual(bottom.maxY, details.maxY + 0.5)
        XCTAssertGreaterThan(bottom.maxY, details.minY + line / 2)
        // Restore top for subsequent selection transitions and contrast samples.
        scroll.contentView.scroll(to: .zero)
        scroll.reflectScrolledClipView(scroll.contentView)
        try await settle(host)
    }

    private func settle(_ host: NSView) async throws {
        host.layoutSubtreeIfNeeded()
        try await Task.sleep(for: .milliseconds(150))
        host.layoutSubtreeIfNeeded()
        host.window?.display()
    }

    private func scrollViews(_ view: NSView) -> [NSScrollView] {
        if view is MKMapView { return [] }
        return (view as? NSScrollView).map { [$0] } ?? view.subviews.flatMap { scrollViews($0) }
    }

    /// Same WCAG sRGB luminance and best-ink pixel check as the other native layout suites.
    /// Explicit pixels avoid a Retina backing scale hiding 1x text contrast.
    private func assertContrast(_ host: NSView, frames: [MapSurfaceElement: CGRect]) throws {
        let bitmap = try XCTUnwrap(NSBitmapImageRep(bitmapDataPlanes: nil,
            pixelsWide: 320, pixelsHigh: 240, bitsPerSample: 8, samplesPerPixel: 4,
            hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0))
        bitmap.size = minimum
        host.cacheDisplay(in: host.bounds, to: bitmap)
        func luminance(_ x: Int, _ y: Int) throws -> Double {
            let c = try XCTUnwrap(bitmap.colorAt(x: x, y: y)?.usingColorSpace(.sRGB))
            func linear(_ v: CGFloat) -> Double {
                v <= 0.04045 ? Double(v) / 12.92 : pow((Double(v) + 0.055) / 1.055, 2.4)
            }
            return 0.2126 * linear(c.redComponent) + 0.7152 * linear(c.greenComponent) + 0.0722 * linear(c.blueComponent)
        }
        func contrast(_ rect: CGRect, against background: Double) throws -> Double {
            let area = rect.intersection(CGRect(origin: .zero, size: minimum))
            var best = 1.0
            for y in Int(ceil(area.minY))..<Int(area.maxY) {
                for x in Int(ceil(area.minX))..<Int(area.maxX) {
                    let ink = try luminance(x, y)
                    best = max(best, (max(ink, background) + 0.05) / (min(ink, background) + 0.05))
                }
            }
            return best
        }
        let titleBackground = try luminance(4, 4)
        XCTAssertGreaterThanOrEqual(try contrast(try XCTUnwrap(frames[.title]), against: titleBackground), 4.5)
        let action = try XCTUnwrap(frames[.action])
        let bezel = try luminance(Int(action.minX + 5), Int(action.midY))
        XCTAssertGreaterThanOrEqual(try contrast(action.insetBy(dx: 8, dy: 4), against: bezel), 4.5)
        let details = try XCTUnwrap(frames[.details])
        let background = try luminance(4, Int(details.minY + 4))
        XCTAssertGreaterThanOrEqual(try contrast(try XCTUnwrap(frames[.text]).intersection(details), against: background), 4.5)
    }
}
