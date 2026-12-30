import Foundation
import XCTest
@testable import SoftmaxCore

@MainActor final class DisplayMapTests: XCTestCase {
    final class Window: DisplaySurfaceWindow {
        var closed = false
        var map: DisplayMap?
        func close() { closed = true }
        func updateMap(_ map: DisplayMap) -> Bool { self.map = map; return true }
    }
    final class Host: DisplaySurfaceHost {
        var windows: [Window] = []
        var onClosed: ((SurfaceID) -> Void)?
        func makeWindow(id: SurfaceID, content: DisplayContent, title: String,
                        onClosed: @escaping @MainActor (SurfaceID) -> Void) -> any DisplaySurfaceWindow {
            let window = Window(); windows.append(window)
            self.onClosed = onClosed
            return window
        }
    }
    private func map(latitude: Double = 0, delta: Double = 1) -> DisplayMap {
        DisplayMap(pins: [.init(coordinate: .init(latitude: latitude, longitude: 0), label: "Origin")],
            region: .init(center: .init(latitude: 0, longitude: 0), latitudeDelta: delta, longitudeDelta: 1))
    }
    func testValidationRejectsInvalidBoundsAndNonfinite() throws {
        try map().validate()
        for latitude in [91, -91, .nan, .infinity] { XCTAssertThrowsError(try map(latitude: latitude).validate()) }
        for delta in [0, -1, 181, .nan] { XCTAssertThrowsError(try map(delta: delta).validate()) }
        let base = map()
        XCTAssertThrowsError(try DisplayMap(pins: Array(repeating: base.pins[0], count: 101), region: base.region).validate())
        XCTAssertThrowsError(try DisplayMap(pins: [], region: base.region,
            route: .init(coordinates: [base.region.center], label: "Route")).validate())
        XCTAssertThrowsError(try DisplayMap(pins: [], region: base.region,
            route: .init(coordinates: [base.region.center, base.region.center], label: "Route", etaSeconds: -1)).validate())
    }
    func testUpdatePreservesIDValidatesBeforeMutationAndCloses() throws {
        let host = Host(), manager = DisplaySurfaceManager(host: Host())
        XCTAssertFalse(try manager.updateMap(UUID(), map: map()))
        let owned = DisplaySurfaceManager(host: host)
        let id = try owned.open(.map(map()))
        XCTAssertTrue(try owned.updateMap(id, map: map(latitude: 20)))
        XCTAssertEqual(owned.list().first?.id, id)
        XCTAssertThrowsError(try owned.updateMap(id, map: map(delta: 0)))
        XCTAssertEqual(host.windows.first?.map, map(latitude: 20))
        owned.setEnabled(false)
        XCTAssertTrue(host.windows[0].closed)
        XCTAssertTrue(owned.list().isEmpty)
    }
    func testMapToolsOwnershipListingAndClose() async throws {
        let host = Host(), manager = DisplaySurfaceManager(host: Host())
        _ = manager
        let owned = DisplaySurfaceManager(host: host)
        let tools = DisplayTools(surfaces: owned).toolSet.tools
        func invoke(_ name: String, _ args: [String: Any]) async throws -> [String: Any] {
            try await XCTUnwrap(tools.first { $0.name == name }).perform(args)
        }
        let raw = try XCTUnwrap(JSONSerialization.jsonObject(with: JSONEncoder().encode(map())) as? [String: Any])
        let shown = try await invoke("display.show_map", ["map": raw])
        let id = try XCTUnwrap(shown["id"] as? String)
        XCTAssertEqual(shown["kind"] as? String, "map")
        let foreign = try owned.open(.map(map()))
        let denied = try await invoke("display.update_map", ["map": raw, "id": foreign.uuidString])
        XCTAssertEqual(denied["error"] as? String, "Denied")
        let updated = try await invoke("display.update_map", ["map": raw, "id": id])
        XCTAssertEqual(updated["id"] as? String, id)
        let listed = try await invoke("display.list", [:])
        XCTAssertEqual((listed["surfaces"] as? [[String: Any]])?.count, 1)
        let closed = try await invoke("display.close", ["id": id])
        XCTAssertEqual(closed["closed"] as? Int, 1)
        XCTAssertEqual(owned.list().map(\.id), [foreign])
        let stale = try await invoke("display.update_map", ["map": raw, "id": id])
        XCTAssertEqual(stale["error"] as? String, "Denied")
    }
}
