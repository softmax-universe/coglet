import Foundation

/// Ephemeral vector data. No scripts, URLs, images or external renderers are evaluated.
public struct DisplayWhiteboard: Codable, Equatable, Sendable {
    public struct Point: Codable, Equatable, Sendable {
        public var x: Double
        public var y: Double
        public init(_ x: Double, _ y: Double) { self.x = x; self.y = y }
        var valid: Bool { x.isFinite && y.isFinite && abs(x) <= 1_000_000 && abs(y) <= 1_000_000 }
    }
    public struct Element: Codable, Equatable, Sendable, Identifiable {
        public enum Kind: String, Codable, Sendable { case stroke, arrow, box, circle, label, sticky, math }
        public var id: String
        public var kind: Kind
        public var points: [Point]
        public var text: String
        public var step: Int
        public var author: String
        /// Exact diagram membership, independent of caller-controlled element ID prefixes.
        public var diagramID: String?
        public init(id: String = UUID().uuidString, kind: Kind, points: [Point], text: String = "",
                    step: Int = 0, author: String = "cogent") {
            self.id = id; self.kind = kind; self.points = points; self.text = text
            self.step = step; self.author = author
        }
        public func validate() throws {
            let count: ClosedRange<Int>
            switch kind {
            case .stroke: count = 2...512
            case .box, .circle, .arrow: count = 2...2
            default: count = 1...1
            }
            guard !id.isEmpty, id.utf8.count <= 80, count.contains(points.count), points.allSatisfy(\.valid),
                  diagramID.map({ !$0.isEmpty && $0.utf8.count <= 80 }) ?? true,
                  text.utf8.count <= 2048, text.unicodeScalars.allSatisfy({
                      !CharacterSet.controlCharacters.contains($0) || $0 == "\n" || $0 == "\t"
                  }), (0...1000).contains(step), ["cogent", "user"].contains(author)
            else { throw WhiteboardError.invalid }
        }
    }
    public var elements: [Element]
    public var step: Int
    public var highlighted: [String]
    public init(elements: [Element] = [], step: Int = 1000, highlighted: [String] = []) {
        self.elements = elements; self.step = step; self.highlighted = highlighted
    }
    public func validate() throws {
        guard elements.count <= 256, elements.reduce(0, { $0 + $1.points.count }) <= 8192,
              Set(elements.map(\.id)).count == elements.count, (0...1000).contains(step),
              highlighted.count <= 256, highlighted.allSatisfy({ $0.utf8.count <= 80 }),
              try JSONEncoder().encode(self).count <= 48 * 1024 else { throw WhiteboardError.invalid }
        try elements.forEach { try $0.validate() }
    }
}

public enum WhiteboardError: Error { case invalid, unsupportedDiagram, unsupportedMath, closed }

/// Whole batches validate before mutation, including undo/clear. User edits and agent edits share
/// one bounded history; revision counters let a caller detect a new annotation without consuming it.
@MainActor public final class WhiteboardSession: ObservableObject {
    @Published public private(set) var board: DisplayWhiteboard
    @Published public private(set) var revision = 0
    @Published public private(set) var userRevision = 0
    public private(set) var released = false
    private var history: [DisplayWhiteboard] = []
    public enum Command: Sendable {
        /// Replacing a diagram removes its old members and draws the new ones in one undo step.
        case replaceDiagram(id: String, elements: [DisplayWhiteboard.Element])
        case put(DisplayWhiteboard.Element), clear, undo, step(Int), highlight([String])
    }
    public init(_ board: DisplayWhiteboard) { self.board = board }
    public func apply(_ commands: [Command], user: Bool = false) throws {
        guard !released else { throw WhiteboardError.closed }
        guard !commands.isEmpty, commands.count <= 64 else { throw WhiteboardError.invalid }
        var next = board, past = history
        for command in commands {
            if case .undo = command {
                if let previous = past.popLast() { next = previous }
            } else {
                past.append(next)
                if past.count > 20 { past.removeFirst() }
                switch command {
                case .put(let element): try Self.put(element, into: &next, user: user)
                case .replaceDiagram(let id, let elements):
                    guard !id.isEmpty, id.utf8.count <= 80 else { throw WhiteboardError.invalid }
                    let removed = Set(next.elements.filter { $0.diagramID == id }.map(\.id))
                    next.elements.removeAll { $0.diagramID == id }
                    for var element in elements {
                        element.diagramID = id
                        try Self.put(element, into: &next, user: user)
                    }
                    let retained = Set(next.elements.map(\.id))
                    next.highlighted.removeAll { removed.contains($0) && !retained.contains($0) }
                case .clear: next = DisplayWhiteboard()
                case .step(let step): next.step = step
                case .highlight(let ids): next.highlighted = ids
                case .undo: break
                }
            }
            try next.validate()
        }
        board = next; history = past; revision += 1
        if user { userRevision = revision }
    }
    private static func put(_ element: DisplayWhiteboard.Element, into board: inout DisplayWhiteboard, user: Bool) throws {
        var element = element
        element.author = user ? "user" : "cogent"
        try element.validate()
        if let index = board.elements.firstIndex(where: { $0.id == element.id }) { board.elements[index] = element }
        else { board.elements.append(element) }
    }
    public func release() {
        released = true; history.removeAll(); board = DisplayWhiteboard()
    }
}

/// Deliberately small offline Mermaid flowchart grammar: A[Label] --> B[Label], one edge
/// or node per line. Unsupported syntax fails explicitly rather than executing embedded HTML.
public enum WhiteboardNotation {
    public static func mermaid(_ source: String, origin: DisplayWhiteboard.Point,
                               prefix: String, step: Int) throws -> [DisplayWhiteboard.Element] {
        guard source.utf8.count <= 2048 else { throw WhiteboardError.invalid }
        var nodes: [(String, String)] = [], edges: [(String, String)] = []
        func node(_ raw: String) throws -> String {
            let text = raw.trimmingCharacters(in: .whitespaces)
            let parts = text.split(separator: "[", maxSplits: 1, omittingEmptySubsequences: false)
            let id = String(parts[0])
            guard !id.isEmpty, id.count <= 40, id.unicodeScalars.allSatisfy({
                CharacterSet.alphanumerics.union(CharacterSet(charactersIn: "_")).contains($0)
            }) else { throw WhiteboardError.unsupportedDiagram }
            var label = id
            if parts.count == 2 {
                guard parts[1].hasSuffix("]") else { throw WhiteboardError.unsupportedDiagram }
                label = String(parts[1].dropLast())
                guard !label.contains("["), !label.contains("]"), label.count <= 100 else { throw WhiteboardError.unsupportedDiagram }
            }
            if let index = nodes.firstIndex(where: { $0.0 == id }) {
                if parts.count == 2 { nodes[index].1 = label }
            } else { nodes.append((id, label)) }
            return id
        }
        for line in source.components(separatedBy: .newlines) {
            let line = line.trimmingCharacters(in: .whitespacesAndNewlines)
            if line.isEmpty || ["graph TD", "flowchart TD", "graph LR", "flowchart LR"].contains(line) { continue }
            let pair = line.components(separatedBy: "-->")
            guard (1...2).contains(pair.count) else { throw WhiteboardError.unsupportedDiagram }
            let from = try node(pair[0])
            if pair.count == 2 { edges.append((from, try node(pair[1]))) }
        }
        guard !nodes.isEmpty, nodes.count <= 16, edges.count <= 32 else { throw WhiteboardError.unsupportedDiagram }
        let horizontal = source.contains("graph LR") || source.contains("flowchart LR")
        // One height that holds the longest label, so arrows meet the drawn box edges.
        let height = nodes.reduce(80.0) { max($0, WhiteboardExport.textLayout($1.1).reduce(24) { $0 + $1.height }) }
        func point(_ id: String) -> DisplayWhiteboard.Point {
            let index = nodes.firstIndex(where: { $0.0 == id }) ?? 0
            return .init(origin.x + (horizontal ? Double(index) * 340 : 0),
                         origin.y + (horizontal ? 0 : Double(index) * (height + 50)))
        }
        var result = nodes.map { id, label -> DisplayWhiteboard.Element in
            let p = point(id)
            return .init(id: prefix + ".node." + id, kind: .box, points: [p, .init(p.x + 280, p.y + height)], text: label, step: step)
        }
        for (index, edge) in edges.enumerated() {
            let a = point(edge.0), b = point(edge.1)
            result.append(.init(id: prefix + ".edge.\(index)", kind: .arrow,
                points: [.init(a.x + (horizontal ? 280 : 140), a.y + (horizontal ? height / 2 : height)),
                         .init(b.x + (horizontal ? 0 : 140), b.y + (horizontal ? height / 2 : 0))], step: step))
        }
        try result.forEach { try $0.validate() }
        return result
    }

    /// Inline TeX symbols, superscripts/subscripts and simple fractions, without a web engine.
    /// Reject unsupported control sequences so a source block is never misrepresented as rendered math.
    public static func math(_ source: String) throws -> String {
        guard source.utf8.count <= 2048 else { throw WhiteboardError.invalid }
        let radical = try NSRegularExpression(pattern: #"\\sqrt\{([^{}]+)\}"#)
        var text = radical.stringByReplacingMatches(in: source, range: NSRange(source.startIndex..., in: source), withTemplate: "√($1)")
        for (command, symbol) in [("alpha", "α"), ("beta", "β"), ("gamma", "γ"), ("theta", "θ"),
                                  ("pi", "π"), ("sum", "∑"), ("infty", "∞"), ("times", "×"),
                                  ("cdot", "·"), ("leq", "≤"), ("geq", "≥"), ("neq", "≠"), ("sqrt", "√")] {
            // TeX control words consume the entire ASCII letter sequence, not a known prefix.
            let expression = try NSRegularExpression(
                pattern: NSRegularExpression.escapedPattern(for: "\\" + command) + "(?![A-Za-z])")
            text = expression.stringByReplacingMatches(in: text, range: NSRange(text.startIndex..., in: text), withTemplate: symbol)
        }
        let fraction = try NSRegularExpression(pattern: #"\\frac\{([^{}]+)\}\{([^{}]+)\}"#)
        text = fraction.stringByReplacingMatches(in: text, range: NSRange(text.startIndex..., in: text), withTemplate: "($1)/($2)")
        guard !text.contains("\\"), !text.contains("<") else { throw WhiteboardError.unsupportedMath }
        let scripts: [(String, [Character: Character])] = [
            ("^", Dictionary(uniqueKeysWithValues: zip(Array("0123456789+-=()in"), Array("⁰¹²³⁴⁵⁶⁷⁸⁹⁺⁻⁼⁽⁾ⁱⁿ")))),
            ("_", Dictionary(uniqueKeysWithValues: zip(Array("0123456789+-=()"), Array("₀₁₂₃₄₅₆₇₈₉₊₋₌₍₎"))))
        ]
        for (marker, alphabet) in scripts {
            let expression = try NSRegularExpression(pattern: NSRegularExpression.escapedPattern(for: marker) + #"(?:\{([^{}]+)\}|([0-9in]))"#)
            for match in expression.matches(in: text, range: NSRange(text.startIndex..., in: text)).reversed() {
                let capture = match.range(at: match.range(at: 1).location == NSNotFound ? 2 : 1)
                guard let range = Range(capture, in: text), let whole = Range(match.range, in: text) else { continue }
                let source = text[range]
                guard source.allSatisfy({ alphabet[$0] != nil }) else { throw WhiteboardError.unsupportedMath }
                text.replaceSubrange(whole, with: String(source.compactMap { alphabet[$0] }))
            }
        }
        guard !text.contains("^"), !text.contains("_"), !text.contains("{"), !text.contains("}")
        else { throw WhiteboardError.unsupportedMath }
        return text.replacingOccurrences(of: "$", with: "")
    }
}
