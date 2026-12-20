import Foundation

// Operator Send Event / Join LLM Session contract for the Softmax Console.
//
// The Console page is an untrusted renderer: everything it posts through
// `window.webkit.messageHandlers.softmaxOperator` is parsed here, validated
// against the host-owned `ConsoleOperatorAuthority`, and only then handed to a
// `ConsoleOperatorDispatcher`. Nothing in this file touches the network. With no
// authority or no dispatcher every request fails closed with a generic code.

/// Wire limits. The page enforces nothing; the host enforces all of these.
enum ConsoleOperatorLimits {
    static let maxMessageBytes = 64 * 1024
    static let maxAddressLength = 512
    static let maxEventTypeLength = 128
    static let maxSessionIDLength = 128
    static let maxPayloadDepth = 8
    static let maxPayloadNodes = 2_000
    static let maxPayloadStringLength = 16 * 1024
}

/// Generic, non-leaking result codes returned to the page.
enum ConsoleOperatorFailure: String, Error, Equatable, Sendable {
    case malformed          // not a well-formed request
    case unauthorized       // unknown node / event type / session, or operator not allowed
    case unavailable        // no dispatcher installed or runtime not ready
    case failed             // dispatcher refused or threw
}

/// A validated operator request. Cannot be built except via `ConsoleOperatorBridge.parse`.
enum ConsoleOperatorCommand: Equatable, Sendable {
    case sendEvent(address: String, eventType: String, payload: ConsoleOperatorPayload)
    case joinSession(address: String, sessionID: String)
}

/// JSON payload restricted to a small, depth/size-bounded value tree.
indirect enum ConsoleOperatorPayload: Equatable, Sendable {
    case null
    case bool(Bool)
    case number(Double)
    case string(String)
    case array([ConsoleOperatorPayload])
    case object([String: ConsoleOperatorPayload])

    /// Foundation form for JSON serialization by a dispatcher.
    var foundationValue: Any {
        switch self {
        case .null: return NSNull()
        case .bool(let value): return value
        case .number(let value): return value
        case .string(let value): return value
        case .array(let values): return values.map(\.foundationValue)
        case .object(let values): return values.mapValues(\.foundationValue)
        }
    }
}

/// Host-owned allowlist. The page can only name things the host already published.
struct ConsoleOperatorAuthority: Equatable, Sendable {
    struct Node: Equatable, Sendable {
        /// Declared inbound event names for this node (its `ioContract.requests`).
        var eventTypes: Set<String>
        /// Joinable LLM session ids for this node.
        var sessionIDs: Set<String>
        init(eventTypes: Set<String> = [], sessionIDs: Set<String> = []) {
            self.eventTypes = eventTypes
            self.sessionIDs = sessionIDs
        }
    }

    /// Dotted node address (`Softmax.Runtime.Foo`) -> grants.
    var nodes: [String: Node]
    init(nodes: [String: Node] = [:]) { self.nodes = nodes }
    static let none = ConsoleOperatorAuthority()
}

/// Host-side effect. Implementations must not widen what was validated.
@MainActor
protocol ConsoleOperatorDispatcher: AnyObject {
    func perform(_ command: ConsoleOperatorCommand) async throws
}

enum ConsoleOperatorBridge {
    static let handlerName = "softmaxOperator"

    // MARK: Parsing

    /// Parses the body of one script message. `body` is untrusted `WKScriptMessage.body`.
    static func parse(_ body: Any, authority: ConsoleOperatorAuthority) -> Result<ConsoleOperatorCommand, ConsoleOperatorFailure> {
        guard let dict = body as? [String: Any],
              let kind = dict["kind"] as? String,
              let address = dict["address"] as? String,
              validAddress(address) else { return .failure(.malformed) }

        switch kind {
        case "sendEvent":
            guard Set(dict.keys) == ["kind", "address", "eventType", "payload"],
                  let eventType = dict["eventType"] as? String,
                  validToken(eventType, max: ConsoleOperatorLimits.maxEventTypeLength),
                  let rawPayload = dict["payload"],
                  let payload = sanitize(rawPayload) else { return .failure(.malformed) }
            guard authority.nodes[address]?.eventTypes.contains(eventType) == true else {
                return .failure(.unauthorized)
            }
            return .success(.sendEvent(address: address, eventType: eventType, payload: payload))
        case "joinSession":
            guard Set(dict.keys) == ["kind", "address", "sessionId"],
                  let sessionID = dict["sessionId"] as? String,
                  validToken(sessionID, max: ConsoleOperatorLimits.maxSessionIDLength) else {
                return .failure(.malformed)
            }
            guard authority.nodes[address]?.sessionIDs.contains(sessionID) == true else {
                return .failure(.unauthorized)
            }
            return .success(.joinSession(address: address, sessionID: sessionID))
        default:
            return .failure(.malformed)
        }
    }

    private static func validAddress(_ value: String) -> Bool {
        guard !value.isEmpty, value.utf8.count <= ConsoleOperatorLimits.maxAddressLength else { return false }
        return !value.unicodeScalars.contains { $0.properties.generalCategory == .control }
    }

    private static func validToken(_ value: String, max: Int) -> Bool {
        guard !value.isEmpty, value.utf8.count <= max else { return false }
        return !value.unicodeScalars.contains { $0.properties.generalCategory == .control }
    }

    /// Converts an untrusted JSON object graph; nil when it exceeds any bound or
    /// contains a non-JSON value.
    static func sanitize(_ raw: Any) -> ConsoleOperatorPayload? {
        var nodes = 0
        func walk(_ value: Any, depth: Int) -> ConsoleOperatorPayload? {
            nodes += 1
            guard depth <= ConsoleOperatorLimits.maxPayloadDepth,
                  nodes <= ConsoleOperatorLimits.maxPayloadNodes else { return nil }
            if value is NSNull { return .null }
            if let string = value as? String {
                return string.utf8.count <= ConsoleOperatorLimits.maxPayloadStringLength ? .string(string) : nil
            }
            if let number = value as? NSNumber {
                if CFGetTypeID(number) == CFBooleanGetTypeID() { return .bool(number.boolValue) }
                let double = number.doubleValue
                return double.isFinite ? .number(double) : nil
            }
            if let array = value as? [Any] {
                var out: [ConsoleOperatorPayload] = []
                for item in array {
                    guard let child = walk(item, depth: depth + 1) else { return nil }
                    out.append(child)
                }
                return .array(out)
            }
            if let object = value as? [String: Any] {
                var out: [String: ConsoleOperatorPayload] = [:]
                for (key, item) in object {
                    guard key.utf8.count <= ConsoleOperatorLimits.maxEventTypeLength,
                          let child = walk(item, depth: depth + 1) else { return nil }
                    out[key] = child
                }
                return .object(out)
            }
            return nil
        }
        return walk(raw, depth: 0)
    }

    // MARK: Handling

    /// Full pipeline: size gate -> parse -> authorize -> dispatch. Returns `nil` on
    /// success or the generic failure code. Never throws raw errors to the page.
    @MainActor
    static func handle(
        body: Any,
        authority: ConsoleOperatorAuthority,
        dispatcher: (any ConsoleOperatorDispatcher)?
    ) async -> ConsoleOperatorFailure? {
        guard JSONSerialization.isValidJSONObject(body),
              let data = try? JSONSerialization.data(withJSONObject: body),
              data.count <= ConsoleOperatorLimits.maxMessageBytes else { return .malformed }
        let command: ConsoleOperatorCommand
        switch parse(body, authority: authority) {
        case .failure(let failure): return failure
        case .success(let parsed): command = parsed
        }
        guard let dispatcher else { return .unavailable }
        do {
            try await dispatcher.perform(command)
            return nil
        } catch {
            return .failed
        }
    }

    // MARK: Snapshot projection

    /// Adds the host-authorized `ioContract.requests` and `sessions` to snapshot
    /// nodes (recursively by dotted address) so the UI enables Send Event / Join
    /// Session only for grants the host will actually honor.
    static func annotate(root: [String: Any], authority: ConsoleOperatorAuthority) -> [String: Any] {
        func visit(_ node: [String: Any], parentAddress: String?) -> [String: Any] {
            var out = node
            let label = (node["label"] as? String) ?? (node["id"] as? String) ?? ""
            let rawSegment = (node["segment"] as? String) ?? label.replacingOccurrences(of: " ", with: "")
            let segment = rawSegment.trimmingCharacters(in: .whitespacesAndNewlines)
            let address = parentAddress.map { "\($0).\(segment)" } ?? segment
            if let grants = authority.nodes[address] {
                var io = (out["ioContract"] as? [String: Any]) ?? [:]
                var requests = (io["requests"] as? [[String: Any]]) ?? []
                let existing = Set(requests.compactMap { $0["name"] as? String })
                for name in grants.eventTypes.sorted() where !existing.contains(name) {
                    requests.append(["name": name, "from": "Softmax.Operator", "schema": "JSON"])
                }
                io["requests"] = requests
                out["ioContract"] = io
                if !grants.sessionIDs.isEmpty {
                    out["sessions"] = grants.sessionIDs.sorted().map { ["id": $0] }
                }
            }
            if let children = node["children"] as? [[String: Any]] {
                out["children"] = children.map { visit($0, parentAddress: address) }
            }
            return out
        }
        return visit(root, parentAddress: nil)
    }
}
