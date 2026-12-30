import AppKit
import MapKit
import SoftmaxCore
import SwiftUI

extension DisplayMap.Coordinate {
    var native: CLLocationCoordinate2D { CLLocationCoordinate2D(latitude: latitude, longitude: longitude) }
}

@MainActor final class MapSurfaceSession: ObservableObject {
    @Published private(set) var map: DisplayMap
    @Published var selectedLabel: String?
    private(set) var released = false
    weak var nativeMap: MKMapView?

    init(map: DisplayMap) { self.map = map }
    func update(_ map: DisplayMap) {
        guard !released else { return }
        selectedLabel = nil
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
        selectedLabel = nil
    }
    func openInMaps() {
        guard !released else { return }
        let coordinate = map.pins.first?.coordinate ?? map.region.center
        let item = MKMapItem(placemark: MKPlacemark(coordinate: coordinate.native))
        item.name = map.pins.first?.label ?? "Map location"
        item.openInMaps(launchOptions: [MKLaunchOptionsMapCenterKey: NSValue(mkCoordinate: map.region.center.native),
            MKLaunchOptionsMapSpanKey: NSValue(mkCoordinateSpan: MKCoordinateSpan(
                latitudeDelta: map.region.latitudeDelta, longitudeDelta: map.region.longitudeDelta))])
    }
}

struct MapSurfaceView: View {
    @ObservedObject var session: MapSurfaceSession
    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            // At the 320-point window minimum, large Text size must scroll, not clip actions.
            ScrollView(.horizontal) {
                HStack(spacing: 16) {
                    Text("Map").softmaxFont(SoftmaxDesignTokens.fontBody, weight: .semibold)
                    Button("Open in Maps") { session.openInMaps() }
                        .softmaxFont(SoftmaxDesignTokens.fontBody)
                }.padding(12)
            }.fixedSize(horizontal: false, vertical: true)
            Divider()
            NativeMapSurface(session: session)
                .frame(minHeight: 80)
            if !callout.isEmpty { MapSurfaceCallout(text: callout) }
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
        guard context.coordinator.rendered != session.map else { return }
        context.coordinator.rendered = session.map
        view.mapType = session.map.style == .satellite ? .satellite : session.map.style == .hybrid ? .hybrid : .standard
        view.removeAnnotations(view.annotations)
        view.removeOverlays(view.overlays)
        view.addAnnotations(session.map.pins.map { pin in
            let annotation = MKPointAnnotation()
            annotation.coordinate = pin.coordinate.native
            annotation.title = pin.label
            return annotation
        })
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
        var rendered: DisplayMap?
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
            session?.selectedLabel = view.annotation?.title ?? nil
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
