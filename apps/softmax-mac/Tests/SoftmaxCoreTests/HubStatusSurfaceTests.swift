#if canImport(Combine)
import XCTest
import Combine
@testable import SoftmaxCore

/// RC7 acceptance (t_18f3867c8a7f4065): with the dev router paused, the status
/// item read "Router offline" while the hub popover kept "Router connected".
/// Every hub surface must invalidate from the connection itself, before the
/// mutation (SwiftUI's ObservableObject contract), and render the same string.
@MainActor
final class HubStatusSurfaceTests: XCTestCase {
    /// Stand-in for a SwiftUI view observing the connection: it is told only
    /// that something WILL change and re-reads on the next main-actor turn.
    @MainActor
    private final class ObservingSurface {
        private(set) var text: String
        private(set) var name: String?
        private(set) var invalidations = 0
        private(set) var stateAtNotice: [HubConnectionState] = []
        private var subscription: AnyCancellable?
        init(_ hub: HubConnection) {
            text = HubConnection.routerStatus(hub.state)
            name = hub.pairing?.name
            subscription = hub.objectWillChange.sink { [weak self, weak hub] _ in
                MainActor.assumeIsolated {
                    guard let self, let hub else { return }
                    self.invalidations += 1
                    self.stateAtNotice.append(hub.state)
                    Task { @MainActor [weak self, weak hub] in
                        guard let self, let hub else { return }
                        self.text = HubConnection.routerStatus(hub.state)
                        self.name = hub.pairing?.name
                    }
                }
            }
        }
    }

    /// Let deferred re-renders run (well before the hub's ≥0.8 s retry timer).
    private func settle() async {
        for _ in 0..<20 { await Task.yield() }
    }

    private func enrolled() async throws -> (HubConnection, FakeHubLink) {
        let store = MemoryHubStore(), link = FakeHubLink()
        store.key = Data(repeating: 8, count: 32)
        let hub = HubConnection(account: HubAccount(store: store), link: link)
        hub.start(); link.emit(.ready(device: String(repeating: "a", count: 64)))
        let target = try HubPairing.parse(#"{"name":"Acceptance dev router","hub":"\#(String(repeating: "b", count: 64))","addresses":["127.0.0.1:1234"],"invite":"\#(String(repeating: "c", count: 64))"}"#)
        // RC7 path: Settings' Connect router runs enrollOnce on a fresh helper.
        link.didStart = { link.emit(.ready(device: String(repeating: "a", count: 64))) }
        let task = Task { try await hub.enrollOnce(target) }
        while link.connects == 0 { await Task.yield() }
        link.didStart = nil
        link.emit(.connected)
        try await task.value
        XCTAssertEqual(hub.state, .connected)
        return (hub, link)
    }

    func testPausedRouterTakesStatusItemAndPopoverOfflineTogether() async throws {
        let (hub, link) = try await enrolled()
        defer { hub.stop() }
        let statusItem = ObservingSurface(hub), popover = ObservingSurface(hub)
        XCTAssertEqual(statusItem.text, "Router connected")
        XCTAssertEqual(popover.text, statusItem.text)
        XCTAssertEqual(popover.name, "Acceptance dev router")

        link.emit(.offline) // dev router endpoint paused
        await settle()
        XCTAssertGreaterThan(popover.invalidations, 0, "offline transition must invalidate observing surfaces")
        XCTAssertEqual(popover.stateAtNotice.first, .connected, "notice must precede the mutation (willChange)")
        XCTAssertEqual(statusItem.text, "Router offline")
        XCTAssertEqual(popover.text, statusItem.text, "popover and status item disagree")
        XCTAssertEqual(popover.name, "Acceptance dev router")

        link.emit(.connected) // endpoint resumed (normal lifecycle after enrollment)
        await settle()
        XCTAssertEqual(statusItem.text, "Router connected")
        XCTAssertEqual(popover.text, statusItem.text)

        link.emit(.failed) // helper exit takes the restart path
        await settle()
        XCTAssertEqual(statusItem.text, "Router offline")
        XCTAssertEqual(popover.text, statusItem.text)
    }

    func testRouterStatusIsTheSingleDerivation() {
        XCTAssertEqual(HubConnection.routerStatus(nil), "Router offline")
        XCTAssertEqual(HubConnection.routerStatus(.offline), "Router offline")
        XCTAssertEqual(HubConnection.routerStatus(.connecting), "Router connecting…")
        XCTAssertEqual(HubConnection.routerStatus(.connected), "Router connected")
    }
}
#endif
