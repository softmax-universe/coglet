import AppKit
import MapKit
import SoftmaxCore
import XCTest
@testable import Softmax

/// Offline delegate fixtures: the injected opener never launches Maps or requests directions.
@MainActor final class MapSurfaceSelectionTests: XCTestCase {
    private func map(duplicateLabels: Bool = false) -> DisplayMap {
        DisplayMap(pins: [
            .init(coordinate: .init(latitude: 10, longitude: 20), label: "First"),
            .init(coordinate: .init(latitude: 30, longitude: 40), label: duplicateLabels ? "First" : "Second")
        ], region: .init(center: .init(latitude: 5, longitude: 6), latitudeDelta: 2, longitudeDelta: 3))
    }

    private func assertDestination(_ item: MKMapItem?, coordinate: DisplayMap.Coordinate,
                                   name: String, file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertEqual(item?.placemark.coordinate.latitude, coordinate.latitude, file: file, line: line)
        XCTAssertEqual(item?.placemark.coordinate.longitude, coordinate.longitude, file: file, line: line)
        XCTAssertEqual(item?.name, name, file: file, line: line)
    }

    func testSecondPinOpensItsExactDestinationIncludingDuplicateLabels() throws {
        for duplicateLabels in [false, true] {
            let data = map(duplicateLabels: duplicateLabels)
            var opened: [(MKMapItem, [String: Any])] = []
            let session = MapSurfaceSession(map: data, opener: { opened.append(($0, $1)) })
            let coordinator = NativeMapSurface.Coordinator(session: session)
            let native = MKMapView()
            let first = MKAnnotationView(annotation: session.annotations[0], reuseIdentifier: nil)
            let second = MKAnnotationView(annotation: session.annotations[1], reuseIdentifier: nil)
            coordinator.mapView(native, didSelect: first)
            coordinator.mapView(native, didSelect: second)
            // A delayed deselect for the previous pin must not clear the newer selection.
            coordinator.mapView(native, didDeselect: first)
            XCTAssertTrue(session.selectedPin === session.annotations[1])
            XCTAssertEqual(session.selectedLabel, data.pins[1].label)
            session.openInMaps()
            XCTAssertEqual(opened.count, 1)
            assertDestination(opened.first?.0, coordinate: data.pins[1].coordinate, name: data.pins[1].label)
            let options = try XCTUnwrap(opened.first?.1)
            let center = try XCTUnwrap(options[MKLaunchOptionsMapCenterKey] as? NSValue).mkCoordinateValue
            let span = try XCTUnwrap(options[MKLaunchOptionsMapSpanKey] as? NSValue).mkCoordinateSpanValue
            XCTAssertEqual(center.latitude, data.region.center.latitude)
            XCTAssertEqual(center.longitude, data.region.center.longitude)
            XCTAssertEqual(span.latitudeDelta, data.region.latitudeDelta)
            XCTAssertEqual(span.longitudeDelta, data.region.longitudeDelta)

            coordinator.mapView(native, didDeselect: second)
            XCTAssertNil(session.selectedPin)
            XCTAssertNil(session.selectedLabel)
            session.openInMaps()
            XCTAssertEqual(opened.count, 2)
            assertDestination(opened.last?.0, coordinate: data.pins[0].coordinate, name: data.pins[0].label)
        }
    }

    func testReplacementRejectsObsoleteCallbacksEvenForIdenticalMap() {
        let data = map(duplicateLabels: true)
        var opened: [MKMapItem] = []
        let session = MapSurfaceSession(map: data, opener: { item, _ in opened.append(item) })
        let coordinator = NativeMapSurface.Coordinator(session: session)
        let native = MKMapView()
        let obsolete = MKAnnotationView(annotation: session.annotations[1], reuseIdentifier: nil)
        coordinator.mapView(native, didSelect: obsolete)
        let oldRevision = session.revision
        session.update(data)
        XCTAssertNotEqual(session.revision, oldRevision)
        XCTAssertNil(session.selectedPin)
        XCTAssertNil(session.selectedLabel)
        coordinator.mapView(native, didSelect: obsolete)
        XCTAssertNil(session.selectedPin)
        session.openInMaps()
        assertDestination(opened.last, coordinate: data.pins[0].coordinate, name: data.pins[0].label)

        let current = MKAnnotationView(annotation: session.annotations[1], reuseIdentifier: nil)
        coordinator.mapView(native, didSelect: current)
        coordinator.mapView(native, didDeselect: obsolete)
        XCTAssertTrue(session.selectedPin === session.annotations[1])
        let replacement = DisplayMap(pins: [.init(coordinate: .init(latitude: -10, longitude: -20), label: "Replacement")],
                                     region: data.region)
        session.update(replacement)
        coordinator.mapView(native, didSelect: current)
        XCTAssertNil(session.selectedLabel)
        session.openInMaps()
        XCTAssertEqual(opened.count, 2)
        assertDestination(opened.last, coordinate: replacement.pins[0].coordinate, name: "Replacement")
    }

    func testRegionFallbackAndReleaseNeverDispatchObsoleteSelection() {
        let data = map()
        var opened: [MKMapItem] = []
        let session = MapSurfaceSession(map: data, opener: { item, _ in opened.append(item) })
        let coordinator = NativeMapSurface.Coordinator(session: session)
        let native = MKMapView()
        session.nativeMap = native
        native.delegate = coordinator
        native.addAnnotations(session.annotations)
        let obsolete = MKAnnotationView(annotation: session.annotations[1], reuseIdentifier: nil)
        coordinator.mapView(native, didSelect: obsolete)
        session.update(DisplayMap(pins: [], region: data.region))
        session.openInMaps()
        XCTAssertEqual(opened.count, 1)
        assertDestination(opened.last, coordinate: data.region.center, name: "Map location")
        session.update(data)
        let current = MKAnnotationView(annotation: session.annotations[1], reuseIdentifier: nil)
        coordinator.mapView(native, didSelect: current)
        session.release()
        session.release()
        coordinator.mapView(native, didSelect: current)
        coordinator.mapView(native, didDeselect: obsolete)
        session.update(data)
        session.openInMaps()
        XCTAssertEqual(opened.count, 1)
        XCTAssertNil(session.selectedPin)
        XCTAssertNil(session.selectedLabel)
        XCTAssertTrue(session.annotations.isEmpty)
        XCTAssertNil(session.nativeMap)
        XCTAssertNil(native.delegate)
        XCTAssertTrue(native.annotations.isEmpty)
    }
}
