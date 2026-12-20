/// Caller-owned, opt-in lint for changes to consecutive accepted system strings.
///
/// Keep one instance per planning stream and serialize its use. Build and submit
/// the request yourself; only after your submission API reports acceptance call
/// `commitAcceptedRequest(system:)` with the exact system string that was sent.
/// Do not call it for refused, failed, or merely prepared attempts. Acceptance
/// means submission accepted, not successful generation or reply validation.
///
/// The first accepted prefix and unchanged prefixes are silent. Each changed
/// accepted prefix returns one warning, then becomes the new baseline even if
/// the caller discards the warning. Returning to an older prefix is a new change.
/// The caller decides whether/how to log the returned warning; there are no
/// transport hooks, logging callbacks, prompt mutations, or cache-hit claims.
///
/// Only one SHA-256 digest is retained, never prompt text or a history of prefixes.
/// Hashing uses the exact UTF-8 bytes without Unicode normalization or JSON
/// reserialization. Bound request size before calling (as for submission itself).
/// Volatile user/tail data is deliberately not an input. Disabled calls neither
/// hash nor change the baseline; disabling/re-enabling preserves the last baseline.
/// Create a fresh instance to start a new stream.
///
///     var lint = PromptPrefixLint(enabled: true)
///     let request = prompt.build()
///     // Submit request; if and only if accepted:
///     if let warning = lint.commitAcceptedRequest(system: request.system) {
///         // Log warning.level, warning.message, warning.fields as desired.
///     }
public struct PromptPrefixLint: Sendable {
    public var enabled: Bool
    public private(set) var baselineSHA256: String?

    public init(enabled: Bool = false) {
        self.enabled = enabled
        self.baselineSHA256 = nil
    }

    /// Explicit caller assertion that this exact system string was accepted.
    /// Returns a digest-only warning on change, otherwise nil. Constant retained
    /// state; hashing work is linear in the caller-bounded system UTF-8 length.
    public mutating func commitAcceptedRequest(system: String) -> PromptPrefixWarning? {
        guard enabled else { return nil }
        let digest = catalogDigest(Array(system.utf8))
        let previous = baselineSHA256
        baselineSHA256 = digest
        guard let previous, previous != digest else { return nil }
        return PromptPrefixWarning(previousSHA256: previous, systemSHA256: digest)
    }
}

/// Fixed warning metadata plus two lowercase, 64-character SHA-256 hex digests.
/// No prompt, kit, user data, caller labels, or variable-length values are logged.
/// Construction is restricted to the lint so arbitrary strings cannot become
/// digest fields through this API. This is local diagnostic data, not a wire type.
public struct PromptPrefixWarning: Sendable, Equatable {
    public let previousSHA256: String
    public let systemSHA256: String
    public var level: String { "warn" }
    public var message: String { "fast-loop prompt prefix changed" }
    public var fields: [String: String] {
        ["previous_sha256": previousSHA256, "system_sha256": systemSHA256]
    }

    fileprivate init(previousSHA256: String, systemSHA256: String) {
        self.previousSHA256 = previousSHA256
        self.systemSHA256 = systemSHA256
    }
}
