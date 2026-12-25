import Foundation

// Read-only Patches / Memories inspection for the Softmax Console.
//
// ADR-0047 (`local-2`) gives the trusted-local operator seam exactly two read-only
// observations and ADR-0048 keeps scoped memory behind a sole-Store disclosure
// boundary (current actor/owner/scope/generation authority, rechecked at
// publication). This file adds NO new transport, wire method, credential or
// authority. It is the host-side contract between the untrusted Console page and
// a host-owned `ConsoleInspectionProvider` that is installed only by an owner
// that really holds that authority.
//
// The page may only:
//   * read `telemetry.patches` / `telemetry.memories` the host put in the snapshot,
//   * post `{kind:"queryMemories", address, query, binding}` through
//     `window.webkit.messageHandlers.softmaxInspect`.
// Every message is size/shape bounded, the address must be one the host published
// in `ConsoleInspectionAuthority`, and with no provider every request fails closed
// with a generic code. Nothing here writes, patches, pauses, steps or sends events.

/// Wire limits. The page enforces nothing; the host enforces all of these.
enum ConsoleInspectionLimits {
    static let maxMessageBytes = 8 * 1024
    static let maxAddressLength = 512
    static let maxQueryBytes = 256
    static let maxResults = 50
    static let maxPatches = 50
    static let maxFieldBytes = 512
    static let maxContentBytes = 16 * 1024
    static let maxDiffBytes = 64 * 1024
}

/// Generic, non-leaking result codes returned to the page.
enum ConsoleInspectionFailure: String, Error, Equatable, Sendable {
    case malformed      // not a well-formed request
    case unauthorized   // node not inspectable, or operator not allowed
    case unavailable    // no provider installed / authority not currently valid
    case failed         // provider refused or threw
}

/// A validated inspection request. Built only via `ConsoleInspectionBridge.parse`.
enum ConsoleInspectionCommand: Equatable, Sendable {
    case queryMemories(address: String, query: String, binding: String)
}

/// One patch-history entry as the UI renders it (`{ id, ts, summary, author, status, diff }`).
struct ConsolePatchRecord: Equatable, Sendable {
    var id: String, ts: String, summary: String, author: String, status: String, diff: String
    init(id: String, ts: String = "", summary: String = "", author: String = "",
         status: String = "", diff: String = "") {
        self.id = id; self.ts = ts; self.summary = summary
        self.author = author; self.status = status; self.diff = diff
    }
}

/// One memory entry as the UI renders it (`{ id, ts, summary, content }`).
struct ConsoleMemoryRecord: Equatable, Sendable {
    var id: String, ts: String, summary: String, content: String
    init(id: String, ts: String = "", summary: String = "", content: String = "") {
        self.id = id; self.ts = ts; self.summary = summary; self.content = content
    }
}

/// Host-owned allowlist of node addresses that may be inspected. Granting a node
/// here never grants more than the provider itself is authorized to disclose.
struct ConsoleInspectionAuthority: Equatable, Sendable {
    struct Node: Equatable, Sendable {
        var patchHistory: Bool
        var memoryQuery: Bool
        init(patchHistory: Bool = false, memoryQuery: Bool = false) {
            self.patchHistory = patchHistory
            self.memoryQuery = memoryQuery
        }
    }
    /// Dotted node address (`Softmax.Runtime.Foo`) -> inspectable surfaces.
    var nodes: [String: Node]
    init(nodes: [String: Node] = [:]) { self.nodes = nodes }
    static let none = ConsoleInspectionAuthority()
}

/// Host-side data source. Implementations must perform the ADR-0047/0048 authority
/// checks themselves (fresh at call time) and must not widen what was validated.
/// Returning nil / throwing discloses nothing; absence and denial are
/// indistinguishable to the page.
@MainActor
protocol ConsoleInspectionProvider: AnyObject {
    /// Read-only patch history for `address`, newest first.
    func patchHistory(address: String) async throws -> [ConsolePatchRecord]
    /// Scoped memory lookup for `address`; the provider authorizes the full scope.
    func queryMemories(address: String, query: String) async throws -> [ConsoleMemoryRecord]
}

enum ConsoleInspectionBridge {
    static let handlerName = "softmaxInspect"

    // MARK: Parsing

    /// Parses the body of one script message. `body` is untrusted `WKScriptMessage.body`.
    /// `currentBinding` is the live snapshot's `queryBinding` (embeds the runtime generation). A request
    /// must echo it; a stale or made-up binding is `unavailable`, never forwarded.
    static func parse(_ body: Any, authority: ConsoleInspectionAuthority, currentBinding: String?)
        -> Result<ConsoleInspectionCommand, ConsoleInspectionFailure> {
        guard let dict = body as? [String: Any],
              dict["kind"] as? String == "queryMemories",
              Set(dict.keys) == ["kind", "address", "query", "binding"],
              let address = dict["address"] as? String, validToken(address, max: ConsoleInspectionLimits.maxAddressLength),
              let binding = dict["binding"] as? String, validToken(binding, max: ConsoleInspectionLimits.maxAddressLength),
              let query = dict["query"] as? String, validQuery(query) else { return .failure(.malformed) }
        guard authority.nodes[address]?.memoryQuery == true else { return .failure(.unauthorized) }
        guard let currentBinding, binding == currentBinding else { return .failure(.unavailable) }
        return .success(.queryMemories(address: address, query: query, binding: binding))
    }

    private static func validToken(_ value: String, max: Int) -> Bool {
        guard !value.isEmpty, value.utf8.count <= max else { return false }
        return !value.unicodeScalars.contains { $0.properties.generalCategory == .control }
    }

    /// A query may be empty (list the authorized scope) but is bounded and control-free.
    private static func validQuery(_ value: String) -> Bool {
        guard value.utf8.count <= ConsoleInspectionLimits.maxQueryBytes else { return false }
        return !value.unicodeScalars.contains { $0.properties.generalCategory == .control }
    }

    // MARK: Handling

    /// Full pipeline: size gate -> parse -> authorize -> provider. Returns the
    /// bounded, JSON-safe memory array or a generic failure. Never exposes raw errors.
    @MainActor
    static func handle(
        body: Any,
        authority: ConsoleInspectionAuthority,
        provider: (any ConsoleInspectionProvider)?,
        currentBinding: String?
    ) async -> Result<[[String: String]], ConsoleInspectionFailure> {
        guard JSONSerialization.isValidJSONObject(body),
              let data = try? JSONSerialization.data(withJSONObject: body),
              data.count <= ConsoleInspectionLimits.maxMessageBytes else { return .failure(.malformed) }
        let command: ConsoleInspectionCommand
        switch parse(body, authority: authority, currentBinding: currentBinding) {
        case .failure(let failure): return .failure(failure)
        case .success(let parsed): command = parsed
        }
        guard let provider else { return .failure(.unavailable) }
        switch command {
        case .queryMemories(let address, let query, _):
            do {
                let records = try await provider.queryMemories(address: address, query: query)
                return .success(memoryJSON(records))
            } catch {
                return .failure(.failed)
            }
        }
    }

    // MARK: Bounded projection

    static func memoryJSON(_ records: [ConsoleMemoryRecord]) -> [[String: String]] {
        records.prefix(ConsoleInspectionLimits.maxResults).map {
            ["id": clip($0.id, ConsoleInspectionLimits.maxFieldBytes),
             "ts": clip($0.ts, ConsoleInspectionLimits.maxFieldBytes),
             "summary": clip($0.summary, ConsoleInspectionLimits.maxFieldBytes),
             "content": clip($0.content, ConsoleInspectionLimits.maxContentBytes)]
        }
    }

    static func patchJSON(_ records: [ConsolePatchRecord]) -> [[String: String]] {
        records.prefix(ConsoleInspectionLimits.maxPatches).map {
            ["id": clip($0.id, ConsoleInspectionLimits.maxFieldBytes),
             "ts": clip($0.ts, ConsoleInspectionLimits.maxFieldBytes),
             "summary": clip($0.summary, ConsoleInspectionLimits.maxFieldBytes),
             "author": clip($0.author, ConsoleInspectionLimits.maxFieldBytes),
             "status": clip($0.status, ConsoleInspectionLimits.maxFieldBytes),
             "diff": clip($0.diff, ConsoleInspectionLimits.maxDiffBytes)]
        }
    }

    /// UTF-8-safe truncation at a scalar boundary.
    static func clip(_ value: String, _ maxBytes: Int) -> String {
        guard value.utf8.count > maxBytes else { return value }
        var out = String.UnicodeScalarView()
        var used = 0
        for scalar in value.unicodeScalars {
            let size = String(scalar).utf8.count
            if used + size > maxBytes { break }
            out.append(scalar); used += size
        }
        return String(out)
    }

    // MARK: Address derivation

    /// Mirrors `surfaces/observability-ui/model.mjs` exactly so host and page agree on addresses:
    ///   label   = n.label.trim() if non-empty else n.id
    ///   segment = n.segment.trim() if non-empty else label.replace(/\s+/g, '')
    /// JS `\s` and `trim()` use the same Unicode White_Space + line-terminator (+ BOM) set.
    static func nodeSegment(_ node: [String: Any]) -> String {
        let id = (node["id"] as? String) ?? ""
        let trimmedLabel = jsTrim((node["label"] as? String) ?? "")
        let label = trimmedLabel.isEmpty ? id : trimmedLabel
        let trimmedSegment = jsTrim((node["segment"] as? String) ?? "")
        if !trimmedSegment.isEmpty { return trimmedSegment }
        return String(String.UnicodeScalarView(label.unicodeScalars.filter { !isJSWhitespace($0) }))
    }

    private static func isJSWhitespace(_ scalar: Unicode.Scalar) -> Bool {
        scalar.properties.isWhitespace || scalar == "\u{FEFF}"
    }

    private static func jsTrim(_ value: String) -> String {
        var scalars = Substring(value).unicodeScalars
        while let first = scalars.first, isJSWhitespace(first) { scalars.removeFirst() }
        while let last = scalars.last, isJSWhitespace(last) { scalars.removeLast() }
        return String(String.UnicodeScalarView(scalars))
    }

    // MARK: Snapshot projection

    /// Adds host-supplied `telemetry.patches` to authorized nodes (by dotted
    /// address). `patches` holds records the host already fetched under its own
    /// authority; nodes without patch authority get nothing, and `telemetry.memories`
    /// is never populated here (absence keeps "Memory access not enabled by host";
    /// memories are only fetched on explicit, user-triggered query).
    static func annotate(root: [String: Any], authority: ConsoleInspectionAuthority,
                         patches: [String: [ConsolePatchRecord]]) -> [String: Any] {
        func visit(_ node: [String: Any], parentAddress: String?) -> [String: Any] {
            var out = node
            let segment = nodeSegment(node)
            let address = parentAddress.map { "\($0).\(segment)" } ?? segment
            if authority.nodes[address]?.patchHistory == true, let records = patches[address] {
                var telemetry = (out["telemetry"] as? [String: Any]) ?? [:]
                telemetry["patches"] = patchJSON(records)
                out["telemetry"] = telemetry
            }
            if authority.nodes[address]?.memoryQuery == true {
                var telemetry = (out["telemetry"] as? [String: Any]) ?? [:]
                if telemetry["memories"] == nil { telemetry["memories"] = [] as [[String: String]] }
                out["telemetry"] = telemetry
            }
            if let children = node["children"] as? [[String: Any]] {
                out["children"] = children.map { visit($0, parentAddress: address) }
            }
            return out
        }
        return visit(root, parentAddress: nil)
    }
}
