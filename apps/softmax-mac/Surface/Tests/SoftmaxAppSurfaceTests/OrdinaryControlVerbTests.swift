import CogletSurface
import CogletTypes
import XCTest
@testable import SoftmaxAppSurface

/// Generic registry contract. Native app coverage separately exercises the four
/// currently mounted verbs; no production UI currently registers set_value.
final class OrdinaryControlVerbTests: XCTestCase, @unchecked Sendable {
    private func obj(_ fields: [String: CBORValue]) -> CBORValue {
        .map(fields.sorted { $0.key < $1.key }.map { .init($0.key, $0.value) })
    }
    func testEveryOrdinaryVerbUsesSharedSetterAndPublishesCommittedValueOnce() async throws {
        try await MainActor.run {
            let registry = ControlRegistry(revision: 0, currentRoute: { _ in "general" })
            let cases: [(String, String, CBORValue, CBORValue)] = [
                ("toggle", "toggle", obj(["kind": .text("boolean"), "value": .boolean(false)]), .boolean(true)),
                ("select", "picker", obj(["kind": .text("selection"), "value": .text("System")]), .text("Light")),
                ("type_text", "text_field", obj(["kind": .text("text"), "value": .text("")]), .text("héllo")),
                ("set_value", "slider", obj(["kind": .text("integer"), "value": .unsigned(1)]), obj(["kind": .text("integer"), "value": .unsigned(7)]))
            ]
            var events: [(String, CBORValue)] = []
            registry.onChange = { events.append(($0, $1)) }
            for (verb, role, initial, argument) in cases {
                var current = initial, setterCalls = 0
                // Both user edits and registered invocation use this exact setter.
                func setter(_ value: CBORValue) { current = value; setterCalls += 1 }
                let mount = try registry.mount(id: "test." + verb, window: "settings", route: "general",
                    role: role, label: verb, verbs: [verb], value: { current }, invoke: { args in
                        let value = try XCTUnwrap(args["value"])
                        if verb == "set_value" { setter(value) }
                        else { setter(self.obj(["kind": try XCTUnwrap(initial["kind"]), "value": value])) }
                    })
                let request = obj(["verb": .text(verb), "window": .text("settings"),
                    "control": .text("test." + verb), "value": argument])
                let count = events.count
                try registry.perform(registry.prepare(request, sensitive: false), authorized: { true })
                XCTAssertEqual(setterCalls, 1)
                XCTAssertEqual(events.count, count + 1)
                XCTAssertEqual(events.last?.0, "softmax.app.control_changed")
                XCTAssertEqual(events.last?.1["value"], current)
                let page = try registry.page(window: "settings", limit: 128)
                guard case .array(let rows)? = page["controls"] else { return XCTFail("missing controls") }
                XCTAssertEqual(rows.first { $0["id"] == .text("test." + verb) }?["value"], current)
                // SwiftUI onChange and native polling must not duplicate the event.
                try registry.controlChanged(mount)
                XCTAssertEqual(events.count, count + 1)
                setter(initial) // equivalent user-side change, same bound setter
                try registry.controlChanged(mount)
                XCTAssertEqual(setterCalls, 2)
                XCTAssertEqual(events.count, count + 2)
                XCTAssertEqual(events.last?.1["value"], initial)
            }
            var presses = 0
            _ = try registry.mount(id: "test.press", window: "settings", route: "general", role: "button",
                label: "Press", verbs: ["press"], value: { self.obj(["kind": .text("none")]) },
                invoke: { _ in presses += 1 })
            let count = events.count
            try registry.perform(registry.prepare(obj(["verb": .text("press"), "window": .text("settings"),
                "control": .text("test.press")]), sensitive: false), authorized: { true })
            XCTAssertEqual(presses, 1)
            XCTAssertEqual(events.count, count, "a valueless press must not fabricate a value change")
        }
    }
}
