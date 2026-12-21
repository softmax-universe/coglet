import XCTest
@testable import SoftmaxCore

@MainActor final class DisplaySurfaceManagerTests: XCTestCase {
    /// Fake window: records close and models a movie player that must be released on close.
    private final class FakeWindow: DisplaySurfaceWindow {
        let id: SurfaceID
        let content: DisplayContent
        private(set) var closeCalls = 0
        private(set) var playerReleased = false
        var hasPlayer: Bool { if case .movie = content { return true } else { return false } }
        init(id: SurfaceID, content: DisplayContent) { self.id = id; self.content = content }
        func close() {
            closeCalls += 1
            if hasPlayer { playerReleased = true }
        }
    }

    private final class FakeHost: DisplaySurfaceHost {
        var windows: [FakeWindow] = []
        var onClosed: [SurfaceID: @MainActor (SurfaceID) -> Void] = [:]
        func makeWindow(id: SurfaceID, content: DisplayContent, title: String,
                        onClosed: @escaping @MainActor (SurfaceID) -> Void) -> any DisplaySurfaceWindow {
            let window = FakeWindow(id: id, content: content)
            windows.append(window)
            self.onClosed[id] = onClosed
            return window
        }
    }

    private func make(enabled: Bool = true) -> (DisplaySurfaceManager, FakeHost) {
        let host = FakeHost()
        return (DisplaySurfaceManager(host: host, policy: DisplayURLPolicy(allowedFolders: []), isEnabled: enabled), host)
    }

    private func page(_ n: Int) -> DisplayContent { .web(URL(string: "https://example.com/\(n)")!) }

    func testOpenListClose() throws {
        let (manager, host) = make()
        let id = try manager.open(page(1), title: "One")
        XCTAssertEqual(manager.list().map(\.id), [id])
        XCTAssertEqual(manager.list().first?.title, "One")
        XCTAssertTrue(manager.close(id))
        XCTAssertFalse(manager.close(id))
        XCTAssertTrue(manager.list().isEmpty)
        XCTAssertEqual(host.windows.first?.closeCalls, 1)
    }

    func testDefaultTitleFromURL() throws {
        let (manager, _) = make()
        _ = try manager.open(.image(URL(string: "https://example.com/cat.png")!))
        XCTAssertEqual(manager.list().first?.title, "example.com")
    }

    func testCapOfEightClosesOldest() throws {
        let (manager, host) = make()
        var ids: [SurfaceID] = []
        for n in 0..<(DisplaySurfaceManager.maxSurfaces + 2) { ids.append(try manager.open(page(n))) }
        XCTAssertEqual(manager.list().count, 8)
        XCTAssertEqual(manager.list().map(\.id), Array(ids.suffix(8)))
        XCTAssertEqual(host.windows.prefix(2).map(\.closeCalls), [1, 1])
        XCTAssertEqual(host.windows.suffix(8).map(\.closeCalls), Array(repeating: 0, count: 8))
    }

    func testRefusedWhenDisabled() {
        let (manager, host) = make(enabled: false)
        XCTAssertThrowsError(try manager.open(page(1))) { XCTAssertEqual($0 as? DisplaySurfaceError, .pluginDisabled) }
        XCTAssertTrue(host.windows.isEmpty)
    }

    func testDisablingClosesAllAndReenableAllowsOpen() throws {
        let (manager, host) = make()
        for n in 0..<3 { _ = try manager.open(page(n)) }
        manager.setEnabled(false)
        XCTAssertTrue(manager.list().isEmpty)
        XCTAssertEqual(host.windows.map(\.closeCalls), [1, 1, 1])
        XCTAssertThrowsError(try manager.open(page(9)))
        manager.setEnabled(true)
        XCTAssertNoThrow(try manager.open(page(9)))
    }

    func testPolicyRejectionDoesNotOpenWindow() {
        let (manager, host) = make()
        XCTAssertThrowsError(try manager.open(.web(URL(string: "http://example.com/")!))) {
            XCTAssertEqual($0 as? DisplaySurfaceError, .rejected(.insecureHTTP))
        }
        XCTAssertThrowsError(try manager.open(urlString: "javascript:alert(1)"))
        XCTAssertThrowsError(try manager.open(.image(URL(fileURLWithPath: "/etc/passwd"))))
        XCTAssertTrue(host.windows.isEmpty)
    }

    func testMoviePlayerReleasedOnCloseDisableAndEviction() throws {
        let (manager, host) = make()
        let movie = try manager.open(.movie(URL(string: "https://example.com/a.mp4")!))
        manager.close(movie)
        XCTAssertEqual(host.windows[0].playerReleased, true)

        _ = try manager.open(.movie(URL(string: "https://example.com/b.mp4")!))
        manager.setEnabled(false)
        XCTAssertEqual(host.windows[1].playerReleased, true)

        manager.setEnabled(true)
        _ = try manager.open(.movie(URL(string: "https://example.com/c.mp4")!))
        for n in 0..<8 { _ = try manager.open(page(n)) }
        XCTAssertEqual(host.windows[2].playerReleased, true) // evicted as the oldest
    }

    func testUserClosingWindowRemovesSurfaceAndReleases() throws {
        let (manager, host) = make()
        let id = try manager.open(.movie(URL(string: "https://example.com/a.mp4")!))
        host.onClosed[id]?(id)
        XCTAssertTrue(manager.list().isEmpty)
        XCTAssertEqual(host.windows[0].playerReleased, true)
    }

    func testKindInferenceFromURLString() throws {
        let (manager, _) = make()
        _ = try manager.open(urlString: "https://example.com/a.png")
        _ = try manager.open(urlString: "https://example.com/a.mp4")
        _ = try manager.open(urlString: "https://example.com/index.html")
        _ = try manager.open(urlString: "https://example.com/a.png", kind: "web")
        XCTAssertEqual(manager.list().map(\.content.kindName), ["image", "movie", "web", "web"])
    }

    func testPluginWrapperTogglesManager() throws {
        let (manager, _) = make()
        let plugin = DisplaySurfacesPlugin(manager: manager)
        XCTAssertEqual(plugin.descriptor.id, "display-surfaces")
        XCTAssertTrue(plugin.descriptor.enabledByDefault)
        XCTAssertEqual(plugin.descriptor.kinds, [.surface])
        _ = try manager.open(page(1))
        plugin.deactivate()
        XCTAssertTrue(manager.list().isEmpty)
        plugin.activate()
        XCTAssertNoThrow(try manager.open(page(2)))
    }

    func testRegistryDisableClosesSurfaces() throws {
        let suite = "DisplaySurfaceManagerTests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let (manager, _) = make()
        let registry = PluginRegistry(defaults: defaults)
        registry.register(DisplaySurfacesPlugin(manager: manager))
        XCTAssertTrue(registry.isEnabled("display-surfaces"))
        _ = try manager.open(page(1))
        registry.setEnabled(false, id: "display-surfaces")
        XCTAssertTrue(manager.list().isEmpty)
        XCTAssertThrowsError(try manager.open(page(2)))
    }
}
