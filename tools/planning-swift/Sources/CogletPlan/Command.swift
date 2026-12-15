import Foundation
import CogletSurface
#if canImport(Darwin)
import Darwin
#else
import Glibc
#endif

enum Refusal: Error { case invalid }

/// Small integer-only JSON reader. Preserve UTF-8 key identity and detect duplicate
/// decoded keys before any dictionary conversion. Never include input in errors.
private struct Reader {
    let bytes: [UInt8]
    var at = 0
    var nodes = 0

    mutating func parse() throws -> PlanningJSON {
        let result = try value(depth: 0)
        space()
        guard at == bytes.count else { throw Refusal.invalid }
        return result
    }

    mutating func space() {
        while at < bytes.count && [9, 10, 13, 32].contains(bytes[at]) { at += 1 }
    }

    mutating func take(_ byte: UInt8) -> Bool {
        space()
        guard at < bytes.count, bytes[at] == byte else { return false }
        at += 1
        return true
    }

    mutating func string() throws -> String {
        space()
        let start = at
        guard at < bytes.count, bytes[at] == 34 else { throw Refusal.invalid }
        at += 1
        while at < bytes.count {
            let byte = bytes[at]
            at += 1
            if byte == 34 {
                let data = Data(bytes[start..<at])
                guard let text = try JSONSerialization.jsonObject(with: data,
                    options: [.fragmentsAllowed]) as? String else { throw Refusal.invalid }
                return text
            }
            guard byte >= 32 else { throw Refusal.invalid }
            if byte == 92 {
                guard at < bytes.count else { throw Refusal.invalid }
                // The Foundation string decoder validates escapes and surrogate pairs.
                at += 1
            }
        }
        throw Refusal.invalid
    }

    mutating func value(depth: Int) throws -> PlanningJSON {
        nodes += 1
        guard depth <= 32, nodes <= 65_536 else { throw Refusal.invalid }
        space()
        guard at < bytes.count else { throw Refusal.invalid }
        switch bytes[at] {
        case 34: return .string(try string())
        case 123:
            at += 1
            var pairs: [(key: String, value: PlanningJSON)] = []
            var seen = Set<Data>()
            if take(125) { return .object(pairs) }
            repeat {
                let key = try string()
                guard seen.insert(Data(key.utf8)).inserted, take(58) else { throw Refusal.invalid }
                pairs.append((key, try value(depth: depth + 1)))
                if take(125) { return .object(pairs) }
                guard take(44) else { throw Refusal.invalid }
            } while true
        case 91:
            at += 1
            var values: [PlanningJSON] = []
            if take(93) { return .array(values) }
            repeat {
                values.append(try value(depth: depth + 1))
                if take(93) { return .array(values) }
                guard take(44) else { throw Refusal.invalid }
            } while true
        case 116, 102, 110:
            let literal: String = bytes[at] == 116 ? "true" : (bytes[at] == 102 ? "false" : "null")
            let end = at + literal.utf8.count
            guard end <= bytes.count, bytes[at..<end].elementsEqual(literal.utf8) else { throw Refusal.invalid }
            at = end
            return literal == "null" ? .null : .bool(literal == "true")
        default:
            let start = at
            if bytes[at] == 45 { at += 1 }
            let digitStart = at
            while at < bytes.count && (48...57).contains(bytes[at]) { at += 1 }
            guard at > digitStart, at - digitStart == 1 || bytes[digitStart] != 48,
                  let n = Int64(String(decoding: bytes[start..<at], as: UTF8.self)),
                  (-ToolCatalogWindow.maximumTime...ToolCatalogWindow.maximumTime).contains(n)
            else { throw Refusal.invalid }
            return .integer(n)
        }
    }
}

private extension PlanningJSON {
    func object(_ keys: [String]) throws -> [String: PlanningJSON] {
        guard case .object(let pairs) = self,
              pairs.count == keys.count,
              pairs.allSatisfy({ pair in keys.contains { $0.utf8.elementsEqual(pair.key.utf8) } })
        else { throw Refusal.invalid }
        return Dictionary(uniqueKeysWithValues: pairs.map { ($0.key, $0.value) })
    }
    func text() throws -> String {
        guard case .string(let s) = self else { throw Refusal.invalid }
        return s
    }
    func list() throws -> [PlanningJSON] {
        guard case .array(let a) = self else { throw Refusal.invalid }
        return a
    }
    func number() throws -> Int64 {
        guard case .integer(let n) = self, n >= 0 else { throw Refusal.invalid }
        return n
    }
    func flag() throws -> Bool {
        guard case .bool(let b) = self else { throw Refusal.invalid }
        return b
    }
    func window() throws -> ToolCatalogWindow {
        let o = try object(["start", "end"])
        return try ToolCatalogWindow(start: o["start"]!.number(), end: o["end"]!.number())
    }
}

enum Command {
    static let maximumFileBytes = 1_048_576
    static let maximumInputBytes = 4_194_304
    static let maximumEnvelopeBytes = 4_194_304

    /// Read only regular files, at most limit+1 bytes even if they grow. No writes,
    /// path interpolation in diagnostics, stdin, FIFOs, sockets or device reads.
    private static func load(_ path: String, total: inout Int) throws -> PlanningJSON {
        guard !path.utf8.contains(0), path.utf8.count <= 4096 else { throw Refusal.invalid }
        let fd = open(path, O_RDONLY | O_NONBLOCK | O_CLOEXEC)
        guard fd >= 0 else { throw Refusal.invalid }
        defer { close(fd) }
        var info = stat()
        guard fstat(fd, &info) == 0, (info.st_mode & S_IFMT) == S_IFREG,
              info.st_size >= 0, info.st_size <= maximumFileBytes else { throw Refusal.invalid }
        var bytes = [UInt8](repeating: 0, count: maximumFileBytes + 1)
        var count = 0
        while count < bytes.count {
            let n = bytes.withUnsafeMutableBytes { buffer in
                read(fd, buffer.baseAddress!.advanced(by: count), buffer.count - count)
            }
            if n == 0 { break }
            if n < 0 {
                if errno == EINTR { continue }
                throw Refusal.invalid
            }
            count += n
        }
        guard count <= maximumFileBytes, count <= maximumInputBytes - total else { throw Refusal.invalid }
        total += count
        bytes.removeSubrange(count...)
        guard String(bytes: bytes, encoding: .utf8) != nil else { throw Refusal.invalid }
        var reader = Reader(bytes: bytes)
        return try reader.parse()
    }

    /// Fully buffer and validate before the only stdout write. Catalog config is
    /// an explicit local snapshot, never a model reply or grant.
    static func compile(_ arguments: [String]) throws -> Data {
        guard arguments.count == 4 || arguments.count == 6 else { throw Refusal.invalid }
        var paths: [String: String] = [:]
        for i in stride(from: 0, to: arguments.count, by: 2) {
            let key = arguments[i]
            guard ["--template", "--tail", "--catalog-config"].contains(key),
                  paths.updateValue(arguments[i + 1], forKey: key) == nil else { throw Refusal.invalid }
        }
        guard let templatePath = paths["--template"], let tailPath = paths["--tail"] else { throw Refusal.invalid }
        var total = 0
        let template = try load(templatePath, total: &total).object(["identity", "instructions", "kit", "reply_schema"])
        let tail = try load(tailPath, total: &total).object(["observations", "events", "goals", "program"])
        let prompt = try PlanningPrompt(identity: template["identity"]!.text(),
            instructions: template["instructions"]!.text(), kit: template["kit"]!.list().map { try $0.text() },
            replySchema: template["reply_schema"]!, observations: tail["observations"]!,
            events: tail["events"]!, goals: tail["goals"]!, program: tail["program"]!)
        let envelope: [String: String]
        if let path = paths["--catalog-config"] {
            let config = try load(path, total: &total).object([
                "revision", "logical_time", "window", "tools", "history", "requested_ids"
            ])
            let revision = try UInt64(config["revision"]!.number())
            let tools = try config["tools"]!.list().map { tool -> ToolCatalogSchema in
                let o = try tool.object(["id", "schema"])
                return try ToolCatalogSchema(id: o["id"]!.text(), schemaBytes: Array(o["schema"]!.text().utf8))
            }
            let catalog = try ToolCatalogProjector(revision: revision, tools: tools)
            var history: ToolCatalogHistory?
            if config["history"]! != .null {
                let h = try config["history"]!.object(["revision", "coverage", "complete", "invocations"])
                let events = try h["invocations"]!.list().map { event -> ToolCatalogInvocation in
                    let e = try event.object(["id", "tool_id", "time"])
                    return try ToolCatalogInvocation(id: e["id"]!.text(), toolID: e["tool_id"]!.text(), time: e["time"]!.number())
                }
                history = try ToolCatalogHistory(revision: UInt64(h["revision"]!.number()),
                    coverage: h["coverage"]!.window(), complete: h["complete"]!.flag(), invocations: events)
            }
            let assembler = try ProjectedPlanning(prompt: prompt, catalog: catalog,
                outputByteLimit: maximumEnvelopeBytes)
            envelope = try assembler.build(revision: revision, logicalTime: config["logical_time"]!.number(),
                window: config["window"]!.window(), history: history,
                expansionIDs: config["requested_ids"]!.list().map { try $0.text() }).gatewayInput()
        } else {
            envelope = prompt.gatewayInput()
        }
        let data = try JSONSerialization.data(withJSONObject: envelope, options: [.sortedKeys, .withoutEscapingSlashes])
        guard data.count < maximumEnvelopeBytes else { throw Refusal.invalid }
        return data + Data([10])
    }
}
