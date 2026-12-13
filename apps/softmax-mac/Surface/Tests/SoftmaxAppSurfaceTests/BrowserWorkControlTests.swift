import CogletTypes
import XCTest
@testable import SoftmaxAppSurface

final class BrowserWorkControlTests: XCTestCase, @unchecked Sendable {
    @MainActor func testBothDecisionKindsRegisterRedactedAndRemainNativeOnly() async throws {
        let registry = ControlRegistry(revision: 0, currentRoute: { _ in "connectedapps" })
        let request = String(repeating: "a", count: 64)
        var ids = Set<String>()
        for disclosure in [false, true] {
            for allow in [false, true] {
                let id = BrowserWorkControlIDs.decision(disclosure: disclosure, request: request, allow: allow)
                XCTAssertTrue(ids.insert(id).inserted)
                let label = (allow ? "Allow " : "Deny ") + (disclosure ? "provider disclosure" : "execution")
                _ = try registry.mount(id: id, window: "settings", route: "connectedapps", role: "button",
                    label: label, sensitive: true, verbs: ["press"],
                    value: { .map([.init("kind", .text("redacted"))]) },
                    invoke: { _ in throw ControlRegistryFailure.unsupported })
                let invocation = CBORValue.map([.init("window", .text("settings")), .init("control", .text(id)), .init("verb", .text("press"))])
                XCTAssertThrowsError(try registry.prepare(invocation, sensitive: false))
                let prepared = try registry.prepare(invocation, sensitive: true)
                XCTAssertThrowsError(try registry.perform(prepared, authorized: { true })) {
                    XCTAssertEqual($0 as? ControlRegistryFailure, .unsupported)
                }
            }
        }
        let page = String(decoding: try CBORCodec.encodeProfile(registry.page(window: "settings", limit: 128)), as: UTF8.self)
        for id in ids { XCTAssertTrue(page.contains(id)) }
        XCTAssertTrue(page.contains("redacted"))
        // Original regression: a display label must never become a machine ID.
        XCTAssertThrowsError(try registry.mount(id: "settings.connectedapps.work.provider disclosure.\(request).allow",
            window: "settings", route: "connectedapps", role: "button", label: "Allow provider disclosure",
            verbs: ["press"], value: { .null }, invoke: { _ in })) {
                XCTAssertEqual($0 as? ControlRegistryFailure, .invalidRegistration)
        }
    }
}
