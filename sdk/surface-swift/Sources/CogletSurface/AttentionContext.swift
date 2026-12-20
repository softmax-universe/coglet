/// Pure caller-owned working context. No clock, tokenizer, I/O, scheduling or
/// persistence is implicit. Record inputs (including successful persistence
/// acknowledgments) to replay. Serialize access at the caller.
public struct AttentionContext: Equatable, Sendable {
    /// Text includes all separators. Tokens are an exact caller-supplied charge,
    /// not a claim about any provider's tokenizer. Bounds use UTF-8 bytes.
    public struct Fragment: Codable, Equatable, Sendable {
        public let text: String
        public let tokens: UInt64
        public init(_ text: String, tokens: UInt64) {
            self.text = text
            self.tokens = tokens
        }
        fileprivate func validate() throws {
            guard !text.isEmpty, text.utf8.count <= 8192,
                  (1...8192).contains(tokens) else { throw Refusal.invalidFragment }
        }
    }

    public struct Limits: Equatable, Sendable {
        public let recentMicroseconds: UInt64
        public let recentBytes: Int
        public let recentTokens: UInt64
        public let recentMax: Int
        public let notesMax: Int
        public let noteBytes: Int
        public let noteTokens: UInt64
        public init(recentMicroseconds: UInt64, recentBytes: Int, recentTokens: UInt64,
                    recentMax: Int, notesMax: Int, noteBytes: Int, noteTokens: UInt64) {
            self.recentMicroseconds = recentMicroseconds
            self.recentBytes = recentBytes
            self.recentTokens = recentTokens
            self.recentMax = recentMax
            self.notesMax = notesMax
            self.noteBytes = noteBytes
            self.noteTokens = noteTokens
        }
        fileprivate func validate() throws {
            guard (1...3_600_000_000).contains(recentMicroseconds),
                  (1...32768).contains(recentBytes), (1...32768).contains(recentTokens),
                  (1...256).contains(recentMax), (1...32).contains(notesMax),
                  (1...2048).contains(noteBytes), (1...2048).contains(noteTokens)
            else { throw Refusal.invalidLimits }
        }
    }

    public enum Refusal: Error, Equatable, Sendable {
        case invalidLimits, invalidFragment, backwardsTime, capacity
        case busy, noCompletedPrefix, staleGeneration, acknowledgmentMismatch, exhausted
    }
    public struct Prompt: Equatable, Sendable {
        public let text: String
        public let tokens: UInt64
    }
    public struct Snapshot: Equatable, Sendable {
        public let generation: UInt64
        public let first: UInt64
        public let through: UInt64
        /// Only the completed prefix captured at begin, not the whole prompt.
        public let prompt: Prompt
    }
    public struct Note: Equatable, Sendable {
        public let generation: UInt64
        public let first: UInt64
        public let through: UInt64
        public let fragment: Fragment
    }
    public struct Eviction: Equatable, Sendable {
        public let oldest: Note
        public let replacement: Note
    }
    public enum Input: Codable, Equatable, Sendable {
        case event(Fragment, completed: Bool)
        case begin
        case note(generation: UInt64, fragment: Fragment)
        /// Supply only AFTER successful durable persistence of the oldest note.
        /// Failure, timeout and a queued write are not acknowledgments.
        case acknowledge(evictedGeneration: UInt64, replacementGeneration: UInt64)
        case prompt
    }
    public enum Output: Equatable, Sendable {
        case event(sequence: UInt64)
        case summarize(Snapshot)
        case noted(generation: UInt64)
        case awaitingAcknowledgment(Eviction)
        case prompt(Prompt)
    }
    private struct Recent: Equatable, Sendable {
        let sequence: UInt64
        let at: UInt64
        let completed: Bool
        let fragment: Fragment
    }
    public let limits: Limits
    public let system: Fragment
    public let presence: Fragment
    public private(set) var now: UInt64 = 0
    public private(set) var notes: [Note] = []
    private var recent: [Recent] = []
    private var nextSequence: UInt64 = 1
    private var generation: UInt64 = 0
    private var flight: Snapshot?
    private var pending: Note?

    public init(limits: Limits, system: Fragment, presence: Fragment) throws {
        try limits.validate()
        try system.validate()
        try presence.validate()
        self.limits = limits
        self.system = system
        self.presence = presence
    }
    public var recentSequences: [UInt64] { recent.map(\.sequence) }
    /// At most one bounded replacement; the oldest remains in the prompt until ack.
    public var eviction: Eviction? {
        guard let pending, let oldest = notes.first else { return nil }
        return Eviction(oldest: oldest, replacement: pending)
    }
    /// Inspection at the last accepted logical time. Use .prompt to advance TTL.
    public var prompt: Prompt {
        Self.join([system, presence] + notes.map(\.fragment) + recent.map(\.fragment))
    }
    private static func join(_ fragments: [Fragment]) -> Prompt {
        Prompt(text: fragments.map(\.text).joined(), tokens: fragments.reduce(0) { $0 + $1.tokens })
    }
    /// TTL is inclusive at exactly recentMicroseconds. Sliding capacity evicts raw
    /// events oldest-first; callers retain their journal outside this bounded value.
    /// Every refusal is atomic, including logical time and expiration.
    @discardableResult
    public mutating func apply(at time: UInt64, _ input: Input) throws -> Output {
        guard time >= now else { throw Refusal.backwardsTime }
        var next = self
        next.now = time
        let cutoff = time > limits.recentMicroseconds ? time - limits.recentMicroseconds : 0
        next.recent.removeAll { $0.at < cutoff }
        let output = try next.accept(input)
        self = next
        return output
    }
    private mutating func accept(_ input: Input) throws -> Output {
        switch input {
        case .prompt:
            return .prompt(prompt)
        case let .event(fragment, completed):
            try fragment.validate()
            guard fragment.text.utf8.count <= limits.recentBytes,
                  fragment.tokens <= limits.recentTokens else { throw Refusal.capacity }
            guard nextSequence < UInt64.max else { throw Refusal.exhausted }
            while recent.count >= limits.recentMax
                    || recent.reduce(0, { $0 + $1.fragment.text.utf8.count }) + fragment.text.utf8.count > limits.recentBytes
                    || recent.reduce(UInt64(0), { $0 + $1.fragment.tokens }) + fragment.tokens > limits.recentTokens {
                recent.removeFirst()
            }
            let sequence = nextSequence
            nextSequence += 1
            recent.append(Recent(sequence: sequence, at: now, completed: completed, fragment: fragment))
            return .event(sequence: sequence)
        case .begin:
            guard flight == nil, pending == nil else { throw Refusal.busy }
            let prefix = recent.prefix { $0.completed }
            guard let first = prefix.first, let last = prefix.last else { throw Refusal.noCompletedPrefix }
            guard generation < UInt64.max else { throw Refusal.exhausted }
            generation += 1
            let snapshot = Snapshot(generation: generation, first: first.sequence, through: last.sequence,
                                    prompt: Self.join(prefix.map(\.fragment)))
            flight = snapshot
            return .summarize(snapshot)
        case let .note(generation, fragment):
            guard let snapshot = flight, snapshot.generation == generation else { throw Refusal.staleGeneration }
            try fragment.validate()
            guard fragment.text.utf8.count <= limits.noteBytes,
                  fragment.tokens <= limits.noteTokens else { throw Refusal.capacity }
            let note = Note(generation: generation, first: snapshot.first, through: snapshot.through, fragment: fragment)
            flight = nil
            if notes.count == limits.notesMax {
                pending = note
                return .awaitingAcknowledgment(eviction!)
            }
            install(note)
            return .noted(generation: generation)
        case let .acknowledge(evictedGeneration, replacementGeneration):
            guard let eviction, eviction.oldest.generation == evictedGeneration,
                  eviction.replacement.generation == replacementGeneration
            else { throw Refusal.acknowledgmentMismatch }
            notes.removeFirst()
            pending = nil
            install(eviction.replacement)
            return .noted(generation: replacementGeneration)
        }
    }
    private mutating func install(_ note: Note) {
        recent.removeAll { $0.sequence >= note.first && $0.sequence <= note.through }
        notes.append(note)
    }
}
