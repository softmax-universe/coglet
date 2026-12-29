import Foundation
import XCTest
@testable import SoftmaxCore

@MainActor final class DisplayWhiteboardTests: XCTestCase {
    final class Window: DisplaySurfaceWindow {
        let whiteboardSession: WhiteboardSession?
        init(_ content: DisplayContent) {
            if case .whiteboard(let board) = content { whiteboardSession = WhiteboardSession(board) }
            else { whiteboardSession = nil }
        }
        func close() { whiteboardSession?.release() }
    }
    final class Host: DisplaySurfaceHost {
        var onClosed: ((SurfaceID) -> Void)?
        func makeWindow(id: SurfaceID, content: DisplayContent, title: String,
                        onClosed: @escaping @MainActor (SurfaceID) -> Void) -> any DisplaySurfaceWindow {
            self.onClosed = onClosed; return Window(content)
        }
    }
    func testBatchAtomicitySharedHistoryAndUserRevision() throws {
        let session = WhiteboardSession(DisplayWhiteboard())
        let element = DisplayWhiteboard.Element(id: "a", kind: .stroke, points: [.init(0, 0), .init(100, 100)])
        try session.apply([.put(element)])
        XCTAssertEqual(session.revision, 1)
        XCTAssertThrowsError(try session.apply([.clear, .step(-1)]))
        XCTAssertEqual(session.board.elements, [element])
        XCTAssertEqual(session.revision, 1)
        try session.apply([.clear], user: true)
        XCTAssertEqual(session.userRevision, 2)
        try session.apply([.undo], user: true)
        XCTAssertEqual(session.board.elements, [element])
        try session.apply([.highlight(["a"]), .step(3)])
        XCTAssertEqual(session.board.highlighted, ["a"])
        XCTAssertEqual(session.board.step, 3)
        session.release()
        XCTAssertTrue(session.board.elements.isEmpty)
        XCTAssertThrowsError(try session.apply([.put(element)]))
    }
    func testBoundsAndResourceLimits() throws {
        for point in [DisplayWhiteboard.Point(.nan, 0), .init(0, .infinity), .init(1_000_001, 0)] {
            XCTAssertThrowsError(try DisplayWhiteboard.Element(kind: .label, points: [point]).validate())
        }
        XCTAssertThrowsError(try DisplayWhiteboard(elements: [.init(id: "x", kind: .label, points: [.init(0, 0)]),
                                                            .init(id: "x", kind: .label, points: [.init(0, 0)])]).validate())
        XCTAssertThrowsError(try DisplayWhiteboard.Element(kind: .stroke, points: [.init(0, 0)]).validate())
        let session = WhiteboardSession(DisplayWhiteboard())
        for i in 0..<256 {
            try session.apply([.put(.init(id: String(i), kind: .label, points: [.init(0, 0)]))])
        }
        XCTAssertThrowsError(try session.apply([.put(.init(id: "overflow", kind: .label, points: [.init(0, 0)]))]))
        XCTAssertEqual(session.board.elements.count, 256)
    }
    func testNotationAndEscapedExport() throws {
        let elements = try WhiteboardNotation.mermaid("flowchart LR\nA[Client] --> B[Server]", origin: .init(0, 0), prefix: "d", step: 2)
        XCTAssertEqual(elements.map(\.kind), [.box, .box, .arrow])
        XCTAssertEqual(elements[1].text, "Server")
        XCTAssertThrowsError(try WhiteboardNotation.mermaid("click A https://example.org", origin: .init(0, 0), prefix: "d", step: 0))
        XCTAssertThrowsError(try WhiteboardNotation.math(#"\href{https://example.org}{x}"#))
        XCTAssertEqual(try WhiteboardNotation.math(#"\alpha + \frac{1}{2}"#), "α + (1)/(2)")
        XCTAssertEqual(try WhiteboardNotation.math(#"x^{2} + y_1 + \sqrt{4}"#), "x² + y₁ + √(4)")
        let board = DisplayWhiteboard(elements: [.init(kind: .label, points: [.init(-10, -20)], text: "<script>&\"")])
        let svg = String(decoding: WhiteboardExport.svg(board), as: UTF8.self)
        XCTAssertTrue(svg.contains("&lt;script&gt;&amp;&quot;"))
        XCTAssertFalse(svg.contains("<script>"))
        XCTAssertLessThan(WhiteboardExport.bounds(board).minX, -10)
        XCTAssertFalse(String(decoding: WhiteboardExport.svg(DisplayWhiteboard(elements: elements, step: 1)), as: UTF8.self).contains("Client"))
    }
    func testDiagramNodeAndEdgeIDsStayDistinctInSession() throws {
        let elements = try WhiteboardNotation.mermaid("graph TD\nA --> edge0", origin: .init(0, 0), prefix: "d", step: 0)
        let session = WhiteboardSession(DisplayWhiteboard())
        try session.apply([.replaceDiagram(id: "d", elements: elements)])
        XCTAssertEqual(session.board.elements.map(\.id), ["d.node.A", "d.node.edge0", "d.edge.0"])
        XCTAssertEqual(session.board.elements.map(\.kind), [.box, .box, .arrow])
        XCTAssertEqual(session.board.elements.map(\.text), ["A", "edge0", ""])
        try session.board.validate()
    }
    func testDiagramReplacementIsAtomicAndUndoable() throws {
        let session = WhiteboardSession(DisplayWhiteboard())
        let original = try WhiteboardNotation.mermaid("graph TD\nA --> B", origin: .init(0, 0), prefix: "d", step: 0)
        let replacement = try WhiteboardNotation.mermaid("graph TD\nA", origin: .init(0, 0), prefix: "d", step: 0)
        let unrelated = DisplayWhiteboard.Element(id: "d.node.unrelated", kind: .label, points: [.init(0, 0)])
        try session.apply([.put(unrelated), .replaceDiagram(id: "d", elements: original), .highlight(["d.node.B"])])
        let before = session.board
        try session.apply([.replaceDiagram(id: "d", elements: replacement)])
        XCTAssertEqual(session.board.elements.map(\.id), [unrelated.id, "d.node.A"])
        XCTAssertTrue(session.board.highlighted.isEmpty)
        try session.apply([.undo])
        XCTAssertEqual(session.board, before)
        let revision = session.revision
        XCTAssertThrowsError(try session.apply([.replaceDiagram(id: "d", elements: replacement), .step(-1)]))
        XCTAssertEqual(session.board, before)
        XCTAssertEqual(session.revision, revision)
        // Membership survives snapshots, and clear/undo restores it along with the drawing.
        let restored = try JSONDecoder().decode(DisplayWhiteboard.self, from: JSONEncoder().encode(before))
        let resumed = WhiteboardSession(restored)
        try resumed.apply([.clear, .undo, .replaceDiagram(id: "d", elements: replacement)])
        XCTAssertEqual(resumed.board.elements.map(\.id), [unrelated.id, "d.node.A"])
    }
    func testSameIDDiagramToolUpdateRemovesObsoleteMembers() async throws {
        let manager = DisplaySurfaceManager(host: Host())
        let tools = DisplayTools(surfaces: manager).toolSet.tools
        let draw = try XCTUnwrap(tools.first { $0.name == "display.draw" })
        let diagram: [String: Any] = ["op": "mermaid", "id": "d", "points": [["x": 0, "y": 0]], "text": "graph TD\nA --> B"]
        let result = try await draw.perform(["commands": [diagram]])
        let id = try XCTUnwrap((result["id"] as? String).flatMap(UUID.init(uuidString:)))
        let session = try XCTUnwrap(manager.whiteboard(id))
        let before = session.board
        var replacement = diagram
        replacement["text"] = "graph TD\nA"
        _ = try await draw.perform(["id": id.uuidString, "commands": [replacement]])
        XCTAssertEqual(session.board.elements.map(\.id), ["d.node.A"])
        let read = try XCTUnwrap(tools.first { $0.name == "display.read_whiteboard" })
        let snapshot = try await read.perform(["id": id.uuidString])
        let board = try XCTUnwrap(snapshot["untrusted_snapshot"] as? [String: Any])
        XCTAssertEqual((board["elements"] as? [[String: Any]])?.count, 1)
        _ = try await draw.perform(["id": id.uuidString, "commands": [["op": "undo"]]])
        XCTAssertEqual(session.board, before)
    }
    func testMathMatchesWholeControlWords() throws {
        let symbols = [("alpha", "α"), ("beta", "β"), ("gamma", "γ"), ("theta", "θ"),
                       ("pi", "π"), ("sum", "∑"), ("infty", "∞"), ("times", "×"),
                       ("cdot", "·"), ("leq", "≤"), ("geq", "≥"), ("neq", "≠"), ("sqrt", "√")]
        for (command, symbol) in symbols {
            XCTAssertEqual(try WhiteboardNotation.math("\\" + command), symbol)
            XCTAssertEqual(try WhiteboardNotation.math("\\" + command + "+1"), symbol + "+1")
            for suffix in ["beta", "X"] {
                XCTAssertThrowsError(try WhiteboardNotation.math("\\" + command + suffix)) { error in
                    guard case WhiteboardError.unsupportedMath = error else {
                        return XCTFail("Unexpected error for \(command + suffix): \(error)")
                    }
                }
            }
        }
        XCTAssertEqual(try WhiteboardNotation.math(#"\alpha\beta + \frac{\pi}{2} + \sqrt{\theta}"#), "αβ + (π)/(2) + √(θ)")
        for source in [#"\alphabeta"#, #"\sqrtExtra{4}"#, #"\fracExtra{1}{2}"#] {
            XCTAssertThrowsError(try WhiteboardNotation.math(source))
        }
    }
    func testWideUnicodeWrappingAndExportExtents() {
        let text = String(repeating: "漢", count: 24)
        let layout = WhiteboardExport.textLayout(text)
        XCTAssertGreaterThan(layout.count, 1)
        XCTAssertEqual(layout.map(\.text).joined(), text)
        XCTAssertTrue(layout.allSatisfy { $0.width <= 256 })
        let element = DisplayWhiteboard.Element(kind: .label, points: [.init(0, 0)], text: text)
        XCTAssertEqual(WhiteboardExport.textBounds(element).height, layout.reduce(24) { $0 + $1.height })
        let svg = String(decoding: WhiteboardExport.svg(DisplayWhiteboard(elements: [element])), as: UTF8.self)
        XCTAssertEqual(svg.components(separatedBy: "<tspan ").count - 1, layout.count)
        for line in layout { XCTAssertTrue(svg.contains(">\(line.text)</tspan>")) }
    }
    func testTextNeverResizesShapes() throws {
        let box = DisplayWhiteboard.Element(id: "box", kind: .box, points: [.init(0, 0), .init(200, 80)], text: "Client")
        XCTAssertEqual(WhiteboardExport.shape(box), CGRect(x: 0, y: 0, width: 200, height: 80))
        XCTAssertEqual(WhiteboardExport.bounds(box).width, 280)
        var circle = box
        circle.id = "circle"; circle.kind = .circle
        let svg = String(decoding: WhiteboardExport.svg(DisplayWhiteboard(elements: [box, circle])), as: UTF8.self)
        XCTAssertTrue(svg.contains("width=\"200.0\" height=\"80.0\""))
        XCTAssertTrue(svg.contains("rx=\"100.0\" ry=\"40.0\""))
        let long = String(repeating: "w", count: 100)
        let diagram = try WhiteboardNotation.mermaid("graph TD\nA[\(long)] --> B", origin: .init(0, 0), prefix: "d", step: 0)
        XCTAssertEqual(WhiteboardExport.bounds(diagram[0]), WhiteboardExport.shape(diagram[0]))
        XCTAssertEqual(diagram[2].points[0].y, Double(WhiteboardExport.shape(diagram[0]).maxY))
        XCTAssertEqual(diagram[2].points[1].y, Double(WhiteboardExport.shape(diagram[1]).minY))
    }
    func testUndoAfterOpeningRemovesOnlyTheLastInitialCommand() async throws {
        let manager = DisplaySurfaceManager(host: Host())
        let tools = DisplayTools(surfaces: manager).toolSet.tools
        let draw = try XCTUnwrap(tools.first { $0.name == "display.draw" })
        let commands: [[String: Any]] = ["first", "second"].map {
            ["op": "label", "id": $0, "points": [["x": 0, "y": 0]]]
        }
        let result = try await draw.perform(["commands": commands])
        let id = try XCTUnwrap((result["id"] as? String).flatMap(UUID.init(uuidString:)))
        let session = try XCTUnwrap(manager.whiteboard(id))
        _ = try await draw.perform(["id": id.uuidString, "commands": [["op": "undo"]]])
        XCTAssertEqual(session.board.elements.map(\.id), ["first"])
        let diagram: [String: Any] = ["op": "mermaid", "id": "d", "points": [["x": 0, "y": 0]], "text": "graph TD\nA --> B"]
        _ = try await draw.perform(["id": id.uuidString, "commands": [diagram]])
        XCTAssertEqual(session.board.elements.count, 4)
        _ = try await draw.perform(["id": id.uuidString, "commands": [["op": "undo"]]])
        XCTAssertEqual(session.board.elements.map(\.id), ["first"])
    }
    func testToolOwnershipSnapshotUserEditsAndTeardown() async throws {
        let host = Host(), manager = DisplaySurfaceManager(host: Host())
        let tools = DisplayTools(surfaces: manager).toolSet.tools
        func call(_ name: String, _ args: [String: Any]) async throws -> [String: Any] {
            try await XCTUnwrap(tools.first { $0.name == name }).perform(args)
        }
        let command: [String: Any] = ["op": "label", "id": "label", "points": [["x": 0, "y": 0]], "text": "Hello"]
        let result = try await call("display.draw", ["commands": [command]])
        let id = try XCTUnwrap((result["id"] as? String).flatMap(UUID.init(uuidString:)))
        let session = try XCTUnwrap(manager.whiteboard(id))
        try session.apply([.put(.init(id: "note", kind: .sticky, points: [.init(50, 50)], text: "Why?"))], user: true)
        let read = try await call("display.read_whiteboard", ["id": id.uuidString])
        let snapshot = try XCTUnwrap(read["untrusted_snapshot"] as? [String: Any])
        XCTAssertEqual((snapshot["elements"] as? [[String: Any]])?.last?["author"] as? String, "user")
        XCTAssertEqual(read["user_revision"] as? Int, 2)
        let foreign = try manager.open(.whiteboard(DisplayWhiteboard()))
        let denied = try await call("display.draw", ["id": foreign.uuidString, "commands": [command]])
        XCTAssertEqual(denied["error"] as? String, "Denied")
        let oldCount = manager.list().count
        do { _ = try await call("display.draw", ["commands": [["op": "clear"], ["op": "step", "step": -1]]]); XCTFail() } catch { }
        XCTAssertEqual(manager.list().count, oldCount)
        do { _ = try await call("display.draw", ["commands": [["op": "clear", "extra": 1]]]); XCTFail() } catch { }
        manager.setEnabled(false)
        XCTAssertTrue(session.released)
        XCTAssertNil(manager.whiteboard(id))
        let unavailable = try await call("display.draw", ["commands": [command]])
        XCTAssertEqual(unavailable["error"] as? String, "Unavailable")
        let userManager = DisplaySurfaceManager(host: host)
        let userID = try userManager.open(.whiteboard(DisplayWhiteboard()))
        let userSession = try XCTUnwrap(userManager.whiteboard(userID))
        host.onClosed?(userID)
        XCTAssertTrue(userSession.released)
        XCTAssertTrue(userManager.list().isEmpty)
    }
}
