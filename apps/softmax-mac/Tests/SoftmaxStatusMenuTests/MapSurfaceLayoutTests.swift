import AppKit
import MapKit
import SoftmaxCore
import SwiftUI
import XCTest
@testable import Softmax

@MainActor final class MapSurfaceLayoutTests: XCTestCase {
    private var map: DisplayMap {
        DisplayMap(pins: [.init(coordinate: .init(latitude: 0, longitude: 0), label: "Origin")],
            region: .init(center: .init(latitude: 0, longitude: 0), latitudeDelta: 1, longitudeDelta: 1),
            route: .init(coordinates: [.init(latitude: 0, longitude: 0), .init(latitude: 1, longitude: 1)],
                         label: "Route", etaSeconds: 120))
    }

    func testReleaseClearsDelegateAnnotationsAndOverlaysIdempotently() {
        let session = MapSurfaceSession(map: map)
        let view = MKMapView()
        session.nativeMap = view
        let annotation = MKPointAnnotation(); annotation.coordinate = map.region.center.native
        view.addAnnotation(annotation)
        var coordinates = map.route!.coordinates.map(\.native)
        view.addOverlay(MKPolyline(coordinates: &coordinates, count: coordinates.count))
        session.release(); session.release()
        XCTAssertTrue(session.released)
        XCTAssertNil(session.nativeMap)
        XCTAssertNil(view.delegate)
        XCTAssertTrue(view.annotations.isEmpty)
        XCTAssertTrue(view.overlays.isEmpty)
    }

    func testWindowCloseReleasesMapAndContent() throws {
        let window = AppKitDisplaySurfaceWindow(id: UUID(), content: .map(map), title: "Map",
            policy: .standard(), after: nil, onClosed: { _ in })
        let native = try XCTUnwrap(window.window)
        XCTAssertTrue(window.updateMap(map))
        window.close()
        XCTAssertNil(native.contentView)
        XCTAssertNil(window.window)
        XCTAssertFalse(window.updateMap(map))
    }

    func testCalloutFitsMinimumWidthInBothAppearancesAndEveryTextSize() {
        for appearance in [NSAppearance.Name.aqua, .darkAqua] {
            for scale in [1.0, 1.3, 1.6] {
                let host = NSHostingView(rootView: MapSurfaceCallout(text: String(repeating: "Long location label ", count: 10))
                    .environment(\.softmaxTextScale, scale))
                host.appearance = NSAppearance(named: appearance)
                let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 320, height: 100),
                    styleMask: [.titled], backing: .buffered, defer: false)
                window.isReleasedWhenClosed = false
                window.contentView = host
                host.layoutSubtreeIfNeeded()
                XCTAssertLessThanOrEqual(host.fittingSize.width, 320.5)
                XCTAssertLessThanOrEqual(host.fittingSize.height, 100.5)
                XCTAssertGreaterThan(host.fittingSize.height, 0)
                window.contentView = nil; window.close()
            }
        }
    }
}
