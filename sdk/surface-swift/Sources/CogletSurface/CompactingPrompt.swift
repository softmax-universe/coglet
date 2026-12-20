import Foundation

/// A local decision and, only when ready, the gateway's existing two-string input.
/// `needsSummary` never carries a submittable input, even if the byte budget fits.
public struct CompactingPromptAssembly: Sendable {
    public let decision: PrefixDecision
    public let input: [String: String]?
}

/// Opt-in caller-owned assembly, with no provider calls or automatic summarizer.
/// Only `controller`'s caller-selected prose is eligible for compaction. Keep
/// structured identity, kit and schema outside it: pass `PlanningPrompt.build()`'s
/// system as `stableSystem`, and its user as each assembly's volatile `userTail`.
/// Nothing is parsed or re-encoded. System is exactly controller.prefix + stableSystem;
/// the caller includes any desired separator in those strings.
///
/// Occupancy and cache expiry remain trusted caller observations, not token
/// estimates or cache-hit claims. Codable snapshots are local, not authenticated.
public struct CompactingPrompt: Codable, Equatable, Sendable {
    /// Combined UTF-8 bytes of the two input strings, excluding transport framing.
    public static let maxInputBytes = 256 * 1024

    public private(set) var controller: PrefixController
    public let stableSystem: String
    public let inputByteLimit: Int

    public init(controller: PrefixController, stableSystem: String,
                inputByteLimit: Int = Self.maxInputBytes) throws {
        self.controller = controller
        self.stableSystem = stableSystem
        self.inputByteLimit = inputByteLimit
        try validate()
    }

    private func validate() throws {
        guard (1...Self.maxInputBytes).contains(inputByteLimit) else {
            throw PrefixCompactionError.invalid("input byte limit")
        }
        guard stableSystem.utf8.count <= inputByteLimit else {
            throw PrefixCompactionError.limit("stable system")
        }
    }

    public mutating func stage(nowMilliseconds: UInt64, summary: PrefixSummary) throws {
        try controller.stage(nowMilliseconds: nowMilliseconds, summary: summary)
    }

    public mutating func setExpiry(nowMilliseconds: UInt64, trustedExpiresMilliseconds: UInt64) throws {
        try controller.setExpiry(nowMilliseconds: nowMilliseconds,
                                 trustedExpiresMilliseconds: trustedExpiresMilliseconds)
    }

    /// Observe and assemble atomically. Any error leaves the controller, clock,
    /// generation and staged summary unchanged, including an oversized activation.
    /// Missing required work returns needsSummary with nil input (no fallback).
    public mutating func assemble(nowMilliseconds: UInt64, occupancy: PrefixOccupancy,
                                  userTail: String) throws -> CompactingPromptAssembly {
        var candidate = controller
        let decision = try candidate.observe(nowMilliseconds: nowMilliseconds, occupancy: occupancy)
        // Subtract after checking each component to avoid arithmetic overflow.
        var remaining = inputByteLimit
        for text in [candidate.prefix, stableSystem, userTail] {
            let count = text.utf8.count
            guard count <= remaining else { throw PrefixCompactionError.limit("assembled input") }
            remaining -= count
        }
        let input: [String: String]? = decision == .needsSummary ? nil : [
            "system": candidate.prefix + stableSystem,
            "user": userTail
        ]
        controller = candidate
        return CompactingPromptAssembly(decision: decision, input: input)
    }

    public static func == (lhs: Self, rhs: Self) -> Bool {
        lhs.controller == rhs.controller && lhs.inputByteLimit == rhs.inputByteLimit
            && lhs.stableSystem.utf8.elementsEqual(rhs.stableSystem.utf8)
    }

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case controller, stableSystem, inputByteLimit
    }

    private struct SnapshotKey: CodingKey {
        let stringValue: String
        let intValue: Int? = nil
        init?(stringValue: String) { self.stringValue = stringValue }
        init?(intValue: Int) { return nil }
    }

    public init(from decoder: Decoder) throws {
        let keys = try decoder.container(keyedBy: SnapshotKey.self)
        guard keys.allKeys.allSatisfy({ key in CodingKeys.allCases.contains { $0.rawValue == key.stringValue } }) else {
            throw PrefixCompactionError.invalid("unknown assembly field")
        }
        let c = try decoder.container(keyedBy: CodingKeys.self)
        controller = try c.decode(PrefixController.self, forKey: .controller)
        stableSystem = try c.decode(String.self, forKey: .stableSystem)
        inputByteLimit = try c.decode(Int.self, forKey: .inputByteLimit)
        try validate()
    }
}
