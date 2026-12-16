import CogletTypes

/// Standalone L8 coordination data, not a Surface message or authorization.
/// Callers must bind identities to authenticated transport and enforce grants.
/// No routing, retry, conversation state or L9 grounding is implied.
public enum SpeechAct {
    public static let maxEnvelopeBytes = 65_536
    /// The payload root map is depth zero and counts as one value.
    public static let maxPayloadDepth = 16
    public static let maxPayloadValues = 1024
    public static let maxTextBytes = 8192
    public static let maxKeyBytes = 128

    public enum Performative: String, CaseIterable, Sendable {
        case request = "REQUEST", agree = "AGREE", refuse = "REFUSE"
        case inform = "INFORM", propose = "PROPOSE", accept = "ACCEPT"
        case reject = "REJECT", counterPropose = "COUNTER_PROPOSE"
        case query = "QUERY", subscribe = "SUBSCRIBE", publish = "PUBLISH"
    }

    public enum Failure: Error, Equatable {
        case bounds, invalidCBOR, invalidEnvelope, unknownPerformative
    }

    /// Entries preserve exact UTF-8 keys (Swift Dictionary normalizes Unicode).
    /// Construction is unchecked; encode always preflights caller-owned values.
    public struct Envelope: Sendable {
        public var performative: Performative
        public var correlationID: String
        public var sender: String
        public var recipient: String
        public var payload: [CBORMapEntry]

        public init(performative: Performative, correlationID: String,
                    sender: String, recipient: String, payload: [CBORMapEntry]) {
            self.performative = performative
            self.correlationID = correlationID
            self.sender = sender
            self.recipient = recipient
            self.payload = payload
        }
    }

    private static func hexID(_ text: String, count: Int) -> Bool {
        text.utf8.count == count && text.utf8.allSatisfy {
            (48...57).contains($0) || (97...102).contains($0)
        }
    }

    private static func cogletID(_ text: String) -> Bool {
        text.utf8.count == 71 && text.hasPrefix("coglet:")
            && hexID(String(text.dropFirst(7)), count: 64)
    }

    private static func headerSize(_ n: Int) -> Int {
        n < 24 ? 1 : n <= 255 ? 2 : n <= 65535 ? 3 : n <= 0xffff_ffff ? 5 : 9
    }

    private static func record(_ envelope: Envelope) -> CBORValue {
        .map([
            CBORMapEntry("performative", .text(envelope.performative.rawValue)),
            CBORMapEntry("correlation_id", .text(envelope.correlationID)),
            CBORMapEntry("sender", .text(envelope.sender)),
            CBORMapEntry("recipient", .text(envelope.recipient)),
            CBORMapEntry("payload", .map(envelope.payload))
        ])
    }

    // Compute exact encoded size before CBORCodec allocates/sorts/recurses.
    // Work is bounded by the value budget, even for caller-built wide trees.
    private static func validate(_ envelope: Envelope) throws {
        guard hexID(envelope.correlationID, count: 32), cogletID(envelope.sender),
              cogletID(envelope.recipient) else { throw Failure.invalidEnvelope }
        var remaining = maxEnvelopeBytes
        func charge(_ bytes: Int) throws {
            guard bytes <= remaining else { throw Failure.bounds }
            remaining -= bytes
        }
        // Fixed closed record, excluding the payload value itself.
        try charge(1)
        for (key, text) in [
            ("performative", envelope.performative.rawValue),
            ("correlation_id", envelope.correlationID),
            ("sender", envelope.sender), ("recipient", envelope.recipient)
        ] {
            try charge(headerSize(key.utf8.count) + key.utf8.count)
            try charge(headerSize(text.utf8.count) + text.utf8.count)
        }
        try charge(8) // encoded text key "payload"
        var values = maxPayloadValues
        func walk(_ value: CBORValue, _ depth: Int) throws {
            guard depth <= maxPayloadDepth, values > 0 else { throw Failure.bounds }
            values -= 1
            switch value {
            case .text(let text):
                let size = text.utf8.count
                guard size <= maxTextBytes else { throw Failure.bounds }
                try charge(headerSize(size) + size)
            case .unsigned(let n):
                try charge(n < 24 ? 1 : n <= 255 ? 2 : n <= 65535 ? 3 : n <= 0xffff_ffff ? 5 : 9)
            case .negative(let n):
                guard n < 0 else { throw Failure.invalidEnvelope }
                let magnitude = UInt64(-(n + 1))
                try charge(magnitude < 24 ? 1 : magnitude <= 255 ? 2 : magnitude <= 65535 ? 3 : magnitude <= 0xffff_ffff ? 5 : 9)
            case .boolean, .null: try charge(1)
            case .array(let items):
                guard items.count <= values else { throw Failure.bounds }
                try charge(headerSize(items.count))
                for item in items { try walk(item, depth + 1) }
            case .map(let entries):
                guard entries.count <= values else { throw Failure.bounds }
                try charge(headerSize(entries.count))
                var keys = Set<[UInt8]>()
                for entry in entries {
                    let size = entry.key.utf8.count
                    guard size <= maxKeyBytes else { throw Failure.bounds }
                    guard keys.insert(Array(entry.key.utf8)).inserted else {
                        throw Failure.invalidEnvelope
                    }
                    try charge(headerSize(size) + size)
                    try walk(entry.value, depth + 1)
                }
            }
        }
        try walk(.map(envelope.payload), 0)
    }

    public static func encode(_ envelope: Envelope) throws -> [UInt8] {
        try validate(envelope)
        do { return try CBORCodec.encodeProfile(record(envelope)) }
        catch { throw Failure.invalidEnvelope }
    }

    // A no-allocation wire walk enforces payload bounds before decodeProfile
    // materializes strings/arrays/maps. CBORCodec still owns UTF-8, key ordering
    // and duplicate validation; this is not a second serializer or wire format.
    private struct WirePreflight {
        let bytes: [UInt8]
        var position = 0
        var values = maxPayloadValues

        mutating func byte() throws -> UInt8 {
            guard position < bytes.count else { throw Failure.invalidCBOR }
            defer { position += 1 }
            return bytes[position]
        }

        mutating func head() throws -> (UInt8, UInt64) {
            let b = try byte(), major = b >> 5, ai = b & 31
            guard [0, 1, 3, 4, 5, 7].contains(major), ai < 28 else { throw Failure.invalidCBOR }
            if major == 7 {
                guard (20...22).contains(ai) else { throw Failure.invalidCBOR }
                return (major, UInt64(ai))
            }
            var n = UInt64(ai)
            if ai >= 24 {
                let width = 1 << Int(ai - 24)
                n = 0
                for _ in 0..<width { n = (n << 8) | UInt64(try byte()) }
                let minimum: UInt64 = width == 1 ? 24 : 1 << (8 * (width / 2))
                guard n >= minimum else { throw Failure.invalidCBOR }
            }
            return (major, n)
        }

        mutating func textBody(_ n: UInt64, limit: Int?) throws -> ArraySlice<UInt8> {
            if let limit, n > UInt64(limit) { throw Failure.bounds }
            guard n <= UInt64(bytes.count - position) else { throw Failure.invalidCBOR }
            let start = position
            position += Int(n)
            return bytes[start..<position]
        }

        mutating func walk(depth: Int = 0, payloadDepth: Int? = nil) throws {
            guard depth <= CBORCodec.maxDepth else { throw Failure.invalidCBOR }
            if let payloadDepth {
                guard payloadDepth <= maxPayloadDepth, values > 0 else { throw Failure.bounds }
                values -= 1
            }
            let (major, n) = try head()
            switch major {
            case 0, 7: break
            case 1:
                guard n <= UInt64(Int64.max) else { throw Failure.invalidCBOR }
            case 3:
                _ = try textBody(n, limit: payloadDepth == nil ? nil : maxTextBytes)
            case 4, 5:
                guard n <= UInt64((bytes.count - position) / (major == 5 ? 2 : 1)) else {
                    throw Failure.invalidCBOR
                }
                if payloadDepth != nil, n > UInt64(values) { throw Failure.bounds }
                for _ in 0..<Int(n) {
                    var childDepth = payloadDepth.map { $0 + 1 }
                    if major == 5 {
                        let (keyMajor, keySize) = try head()
                        guard keyMajor == 3 else { throw Failure.invalidCBOR }
                        let key = try textBody(keySize, limit: payloadDepth == nil ? nil : maxKeyBytes)
                        if depth == 0, key.elementsEqual("payload".utf8) { childDepth = 0 }
                    }
                    try walk(depth: depth + 1, payloadDepth: childDepth)
                }
            default: throw Failure.invalidCBOR
            }
        }
    }

    /// Rejects nonshortest, unsorted, duplicate, trailing and non-profile CBOR.
    public static func decode(_ bytes: [UInt8]) throws -> Envelope {
        guard bytes.count <= maxEnvelopeBytes else { throw Failure.bounds }
        var preflight = WirePreflight(bytes: bytes)
        try preflight.walk()
        guard preflight.position == bytes.count else { throw Failure.invalidCBOR }
        let value: CBORValue
        do { value = try CBORCodec.decodeProfile(bytes) }
        catch { throw Failure.invalidCBOR }
        guard case .map(let entries) = value, entries.count == 5,
              case .text(let name) = value["performative"] else { throw Failure.invalidEnvelope }
        guard let performative = Performative(rawValue: name) else { throw Failure.unknownPerformative }
        guard case .text(let correlationID) = value["correlation_id"],
              case .text(let sender) = value["sender"],
              case .text(let recipient) = value["recipient"],
              case .map(let payload) = value["payload"] else { throw Failure.invalidEnvelope }
        let envelope = Envelope(performative: performative, correlationID: correlationID,
                                sender: sender, recipient: recipient, payload: payload)
        try validate(envelope)
        return envelope
    }
}
