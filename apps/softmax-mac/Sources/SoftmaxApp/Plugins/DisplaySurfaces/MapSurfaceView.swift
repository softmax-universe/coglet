import AppKit
import MapKit
import SoftmaxCore
import SwiftUI

extension DisplayMap.Coordinate {
    var native: CLLocationCoordinate2D { CLLocationCoordinate2D(latitude: latitude, longitude: longitude) }
}

final class MapPinAnnotation: MKPointAnnotation {
    let pin: DisplayMap.Pin
    init(pin: DisplayMap.Pin) {
        self.pin = pin
        super.init()
        coordinate = pin.coordinate.native
        title = pin.label
    }
}

@MainActor final class MapSurfaceSession: ObservableObject {
    @Published private(set) var map: DisplayMap
    @Published private(set) var selectedPin: MapPinAnnotation?
    var selectedLabel: String? { selectedPin?.pin.label }
    private(set) var annotations: [MapPinAnnotation]
    private(set) var revision = UUID()
    private let opener: (MKMapItem, [String: Any]) -> Void
    private(set) var released = false
    weak var nativeMap: MKMapView?

    init(map: DisplayMap, opener: @escaping (MKMapItem, [String: Any]) -> Void = {
        item, options in _ = item.openInMaps(launchOptions: options)
    }) {
        self.map = map
        annotations = map.pins.map(MapPinAnnotation.init)
        self.opener = opener
    }
    func select(_ annotation: (any MKAnnotation)?) {
        guard !released, let pin = annotation as? MapPinAnnotation,
              annotations.contains(where: { $0 === pin }) else { return }
        selectedPin = pin
    }
    func deselect(_ annotation: (any MKAnnotation)?) {
        guard let pin = annotation as? MapPinAnnotation, selectedPin === pin else { return }
        selectedPin = nil
    }
    func update(_ map: DisplayMap) {
        guard !released else { return }
        selectedPin = nil
        annotations = map.pins.map(MapPinAnnotation.init)
        revision = UUID()
        self.map = map
    }
    func release() {
        guard !released else { return }
        released = true
        if let view = nativeMap {
            view.delegate = nil
            view.removeAnnotations(view.annotations)
            view.removeOverlays(view.overlays)
        }
        nativeMap = nil
        selectedPin = nil
        annotations = []
    }
    func openInMaps() {
        guard !released else { return }
        let pin = selectedPin?.pin ?? map.pins.first
        let coordinate = pin?.coordinate ?? map.region.center
        let item = MKMapItem(placemark: MKPlacemark(coordinate: coordinate.native))
        item.name = pin?.label ?? "Map location"
        opener(item, [MKLaunchOptionsMapCenterKey: NSValue(mkCoordinate: map.region.center.native),
            MKLaunchOptionsMapSpanKey: NSValue(mkCoordinateSpan: MKCoordinateSpan(
                latitudeDelta: map.region.latitudeDelta, longitudeDelta: map.region.longitudeDelta))])
    }
}

enum MapSurfaceElement: Hashable { case toolbar, action, map, details, text }

struct MapSurfaceView: View {
    @ObservedObject var session: MapSurfaceSession
    var onFrame: ((MapSurfaceElement, CGRect) -> Void)? = nil

    var body: some View {
        MapSurfaceLayout {
            // At the 320-point window minimum, large Text size must scroll, not clip actions.
            VStack(spacing: 0) {
                ScrollView(.horizontal) {
                    HStack(spacing: 16) {
                        Text("Map").softmaxFont(SoftmaxDesignTokens.fontBody, weight: .semibold)
                        Button("Open in Maps") { session.openInMaps() }
                            .softmaxFont(SoftmaxDesignTokens.fontBody)
                            .background { reporter(.action) }
                    }.padding(12)
                }.fixedSize(horizontal: false, vertical: true)
                Divider()
            }.background { reporter(.toolbar) }
            NativeMapSurface(session: session)
                .background { reporter(.map) }
            if !callout.isEmpty {
                MapSurfaceCallout(text: callout, height: nil, onTextFrame: { onFrame?(.text, $0) })
                    .background { reporter(.details) }
            }
        }
    }
    @ViewBuilder private func reporter(_ element: MapSurfaceElement) -> some View {
        if let onFrame {
            Color.clear.onGeometryChange(for: CGRect.self) { $0.frame(in: .global) }
                action: { onFrame(element, $0) }
        }
    }

    private var callout: String {
        var labels = session.selectedLabel.map { [$0] } ?? []
        if let route = session.map.route {
            labels.append(route.label + (route.etaSeconds.map {
                " — supplied ETA: \(Int(($0 / 60).rounded(.up))) min"
            } ?? ""))
        }
        return labels.joined(separator: "\n")
    }
}

/// Shared, wrapping callout chrome, with an explicit height bound for very long labels.
struct MapSurfaceCallout: View {
    let text: String
    var body: some View {
        GeometryReader { geometry in
            ScrollView(.vertical) {
                Text(verbatim: text)
                    .softmaxFont(SoftmaxDesignTokens.fontBody)
                    .textSelection(.enabled)
                    .frame(width: max(0, geometry.size.width - 24), alignment: .leading)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(12)
            }
        }.frame(height: 100)
        .accessibilityLabel(text)
    }
}

struct NativeMapSurface: NSViewRepresentable {
    @ObservedObject var session: MapSurfaceSession
    @Environment(\.colorScheme) private var scheme

    func makeCoordinator() -> Coordinator { Coordinator(session: session) }
    func makeNSView(context: Context) -> MKMapView {
        let view = MKMapView()
        view.delegate = context.coordinator
        view.showsUserLocation = false
        view.showsCompass = true
        view.showsScale = true
        view.setAccessibilityLabel("Map locations and route")
        session.nativeMap = view
        return view
    }
    func updateNSView(_ view: MKMapView, context: Context) {
        guard !session.released else { return }
        view.appearance = NSAppearance(named: scheme == .dark ? .darkAqua : .aqua)
        // Appearance/text-size changes must not reset a user's pan or zoom.
        guard context.coordinator.rendered != session.revision else { return }
        context.coordinator.rendered = session.revision
        view.mapType = session.map.style == .satellite ? .satellite : session.map.style == .hybrid ? .hybrid : .standard
        view.removeAnnotations(view.annotations)
        view.removeOverlays(view.overlays)
        view.addAnnotations(session.annotations)
        if let route = session.map.route {
            var coordinates = route.coordinates.map(\.native)
            view.addOverlay(MKPolyline(coordinates: &coordinates, count: coordinates.count))
        }
        let region = session.map.region
        view.setRegion(MKCoordinateRegion(center: region.center.native,
            span: MKCoordinateSpan(latitudeDelta: region.latitudeDelta, longitudeDelta: region.longitudeDelta)), animated: false)
    }
    static func dismantleNSView(_ view: MKMapView, coordinator: Coordinator) {
        coordinator.session?.release()
        view.delegate = nil
        view.removeAnnotations(view.annotations)
        view.removeOverlays(view.overlays)
    }

    @MainActor final class Coordinator: NSObject, MKMapViewDelegate {
        weak var session: MapSurfaceSession?
        var rendered: UUID?
        init(session: MapSurfaceSession) { self.session = session }
        func mapView(_ mapView: MKMapView, viewFor annotation: any MKAnnotation) -> MKAnnotationView? {
            let view = MKMarkerAnnotationView(annotation: annotation, reuseIdentifier: nil)
            view.titleVisibility = .visible
            // Selection uses our wrapping, Settings-scaled callout rather than fixed-size MapKit bubbles.
            view.canShowCallout = false
            view.setAccessibilityLabel(annotation.title ?? "Location")
            return view
        }
        func mapView(_ mapView: MKMapView, didSelect view: MKAnnotationView) {
            session?.select(view.annotation)
        }
        func mapView(_ mapView: MKMapView, didDeselect view: MKAnnotationView) {
            session?.deselect(view.annotation)
        }
        func mapView(_ mapView: MKMapView, rendererFor overlay: any MKOverlay) -> MKOverlayRenderer {
            guard let polyline = overlay as? MKPolyline else { return MKOverlayRenderer(overlay: overlay) }
            let renderer = MKPolylineRenderer(polyline: polyline)
            renderer.strokeColor = .systemBlue
            renderer.lineWidth = 5
            return renderer
        }
    }
}
