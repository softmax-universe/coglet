import XCTest
@testable import SoftmaxCore
#if canImport(SwiftUI)
import SwiftUI
#endif

@MainActor final class DisplaySurfaceRegistryTests: XCTestCase {
    private final class Session: DisplayPresentationSession {
        #if canImport(SwiftUI)
        var view: AnyView { AnyView(Text("Fixture")) }
        #endif
        func update(_ value: DisplayPresentation) -> Bool { true }
        func close() {}
    }
    private final class Window: DisplaySurfaceWindow {
        var closes = 0
        var updates = 0
        func close() { closes += 1 }
        func updatePresentation(_ value: DisplayPresentation) -> Bool { updates += 1; return true }
    }
    private final class Host: DisplaySurfaceHost {
        var windows: [Window] = []
        var callbacks: [SurfaceID: @MainActor (SurfaceID) -> Void] = [:]
        func makeWindow(id: SurfaceID, content: DisplayContent, title: String,
                        onClosed: @escaping @MainActor (SurfaceID) -> Void) -> any DisplaySurfaceWindow {
            let window = Window(); windows.append(window); callbacks[id] = onClosed; return window
        }
    }
    private final class Plugin: DisplaySurfacePlugin {
        let descriptor = PluginDescriptor(id: "fixture", name: "Fixture", summary: "Fixture", kinds: [.surface])
        var surfaceKinds: [DisplaySurfaceKind] { [DisplaySurfaceRegistryTests.kind("fixture.card")] }
        func activate() {}
        func deactivate() {}
    }
    private static func kind(_ name: String) -> DisplaySurfaceKind {
        DisplaySurfaceKind(kind: name, summary: "Fixture", validate: { value in
            if value.text == "invalid" { throw DisplaySurfaceError.invalidText }
        }, makeSession: { _ in Session() })
    }
    private func kind(_ name: String) -> DisplaySurfaceKind { Self.kind(name) }

    func testAtomicCollisionAndUnknownKind() throws {
        let registry = DisplaySurfaceRegistry()
        XCTAssertThrowsError(try registry.register([kind("fixture.card"), kind("text")], owner: "fixture", enabled: { true }))
        XCTAssertThrowsError(try registry.definition(for: "fixture.card"))
        try registry.register([DisplaySurfaceRegistryTests.kind("fixture.card")], owner: "fixture", enabled: { true })
        XCTAssertThrowsError(try registry.register([DisplaySurfaceRegistryTests.kind("fixture.card")], owner: "other", enabled: { true }))
        XCTAssertEqual(registry.owner(of: "fixture.card"), "fixture")
        XCTAssertTrue(registry.kinds.contains("web"))
        XCTAssertTrue(registry.kinds.contains("fixture.card"))
    }

    func testNewNativeKindsRemainReservedAndDiscoverable() throws {
        let registry = DisplaySurfaceRegistry()
        for name in ["scene3d", "live_stream", "whiteboard"] {
            XCTAssertTrue(registry.kinds.contains(name))
            XCTAssertThrowsError(try registry.register([kind(name)], owner: "fixture", enabled: { true }))
            XCTAssertNil(registry.owner(of: name))
        }
        XCTAssertThrowsError(try registry.register([kind("fixture.card"), kind("scene3d")],
                                                  owner: "fixture", enabled: { true }))
        XCTAssertThrowsError(try registry.definition(for: "fixture.card"))
    }

    func testPDFIsDiscoverableAndPluginCollisionIsAtomic() throws {
        let registry = DisplaySurfaceRegistry()
        XCTAssertTrue(DisplaySurfaceRegistry.builtInKinds.contains("pdf"))
        XCTAssertEqual(registry.kinds.filter { $0 == "pdf" }, ["pdf"])
        for definitions in [[kind("pdf")], [kind("fixture.card"), kind("pdf")]] {
            XCTAssertThrowsError(try registry.register(definitions, owner: "fixture", enabled: { true })) { error in
                XCTAssertEqual(error as? DisplaySurfaceRegistrationError, .duplicateKind("pdf"))
            }
            XCTAssertNil(registry.owner(of: "pdf"))
            XCTAssertNil(registry.owner(of: "fixture.card"))
            XCTAssertThrowsError(try registry.definition(for: "fixture.card"))
        }
        XCTAssertEqual(registry.kinds.filter { $0 == "pdf" }, ["pdf"])
    }

    func testAdmissionUpdateDisableAndUserClose() throws {
        let host = Host()
        let surfaces = DisplaySurfaceManager(host: host)
        let defaults = UserDefaults(suiteName: UUID().uuidString)!
        let plugins = PluginRegistry(defaults: defaults)
        plugins.attachDisplaySurfaces(surfaces)
        try plugins.registerSurfacePlugin(Plugin())
        let value = DisplayPresentation(kind: "fixture.card", text: "ok")
        let id = try surfaces.open(.presentation(value))
        XCTAssertTrue(try surfaces.updatePresentation(id, presentation: value))
        XCTAssertThrowsError(try surfaces.updatePresentation(id, presentation: .init(kind: value.kind, text: "invalid")))
        XCTAssertEqual(host.windows[0].updates, 1)
        XCTAssertThrowsError(try surfaces.open(.presentation(.init(kind: value.kind, url: URL(string: "file:///etc/passwd")!))))
        XCTAssertThrowsError(try surfaces.open(.presentation(.init(kind: "missing"))))
        plugins.setEnabled(false, id: "fixture")
        XCTAssertTrue(surfaces.list().isEmpty)
        XCTAssertEqual(host.windows[0].closes, 1)
        XCTAssertThrowsError(try surfaces.open(.presentation(value)))
        plugins.setEnabled(true, id: "fixture")
        let next = try surfaces.open(.presentation(value))
        host.callbacks[next]?(next)
        XCTAssertTrue(surfaces.list().isEmpty)
        XCTAssertEqual(host.windows[1].closes, 1)
    }

    func testCompanionToolsValidateOwnershipAndClosedArguments() async throws {
        let surfaces = DisplaySurfaceManager(host: Host())
        try surfaces.surfaceRegistry.register([kind("fixture.card")], owner: "fixture", enabled: { true })
        let tools = DisplayTools(surfaces: surfaces)
        func tool(_ name: String) -> PluginTool { tools.toolSet.tools.first { $0.name == name }! }
        let value = try await tool("display.present").perform(["kind": "fixture.card", "text": "ok"])
        let id = try XCTUnwrap(value["id"] as? String)
        let changed = try await tool("display.update_presentation").perform(["id": id, "kind": "fixture.card", "text": "next"])
        XCTAssertEqual(changed["updated"] as? Bool, true)
        let foreign = try surfaces.open(.presentation(.init(kind: "fixture.card")))
        let refused = try await tool("display.update_presentation").perform(["id": foreign.uuidString, "kind": "fixture.card"])
        XCTAssertEqual(refused["error"] as? String, "Denied")
        do {
            _ = try await tool("display.present").perform(["kind": "fixture.card", "executable": "not allowed"])
            XCTFail("Extra fields must be rejected")
        } catch {}
        let closed = try await tool("display.close").perform(["id": id])
        XCTAssertEqual(closed["closed"] as? Int, 1)
        XCTAssertEqual(surfaces.list().map(\.id), [foreign])
    }

    func testSharedCapAndMasterDisable() throws {
        let host = Host()
        let surfaces = DisplaySurfaceManager(host: host)
        try surfaces.surfaceRegistry.register([DisplaySurfaceRegistryTests.kind("fixture.card")], owner: "fixture", enabled: { true })
        for _ in 0..<9 { _ = try surfaces.open(.presentation(.init(kind: "fixture.card"))) }
        XCTAssertEqual(surfaces.list().count, 8)
        XCTAssertEqual(host.windows[0].closes, 1)
        surfaces.setEnabled(false)
        XCTAssertEqual(host.windows.map(\.closes), Array(repeating: 1, count: 9))
        XCTAssertThrowsError(try surfaces.open(.presentation(.init(kind: "fixture.card"))))
    }
}
