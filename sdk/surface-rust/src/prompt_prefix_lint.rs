//! Caller-owned lint for changes in accepted requests' exact system bytes.
//!
//! Semantics match the guest-Rust, Go, Python and Swift SDK helpers. This local
//! helper does not submit requests, infer provider acceptance or cache hits,
//! log, read clocks, or integrate with [`crate::Surface`]. User tails, request
//! envelopes and the kit are not inputs: a kit or reply-schema change is
//! flagged only because it changes the exact system bytes the caller supplies.
//! The caller decides acceptance after submission and keeps one baseline per
//! stream. There is no ABI or wire change.
//!
//! ```
//! use coglet_surface_rust::prompt_prefix_lint::{observe_prompt_prefix, PromptPrefixState};
//!
//! let baseline = PromptPrefixState::default();
//! // `accepted` is the caller's explicit decision, not inferred by the lint.
//! let (baseline, warning) = observe_prompt_prefix(baseline, Some(b"kit: walk,look"), true);
//! assert!(warning.is_none()); // First accepted system establishes the baseline.
//! let (baseline, warning) = observe_prompt_prefix(baseline, Some(b"kit: walk,look,dig"), true);
//! assert!(warning.is_some()); // Only previous/current SHA-256 digests are returned.
//! let (_, warning) = observe_prompt_prefix(baseline, Some(b"kit: walk,look,dig"), true);
//! assert!(warning.is_none());
//! ```

use sha2::{Digest, Sha256};

/// Baseline for one caller-owned stream. The default has no baseline.
///
/// Only presence and a SHA-256 digest are retained, never plaintext or
/// references to input. Copying creates an independent stream.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PromptPrefixState {
    digest: Option<[u8; 32]>,
}

impl PromptPrefixState {
    /// SHA-256 of the last accepted system bytes, if a baseline exists.
    pub fn baseline_sha256(&self) -> Option<[u8; 32]> {
        self.digest
    }
}

/// A change between established accepted system prefixes, not a cache-hit claim.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PromptPrefixWarning {
    /// SHA-256 of the previous accepted system bytes.
    pub previous_sha256: [u8; 32],
    /// SHA-256 of the current accepted system bytes.
    pub current_sha256: [u8; 32],
}

/// Return the next baseline and an optional digest-only change warning.
///
/// Rejection or a missing system leaves the baseline unchanged. An accepted
/// empty slice establishes a baseline distinct from missing. The first accepted
/// system and an unchanged digest are silent; a changed digest warns and becomes
/// the new baseline (returning to an earlier prefix is a new change). Bytes are
/// hashed exactly, without decoding, parsing or normalization, and inputs are
/// only borrowed, never mutated or retained. The caller must store the returned
/// state to advance its stream.
#[must_use = "store the returned state to advance the caller-owned baseline"]
pub fn observe_prompt_prefix(
    state: PromptPrefixState,
    system: Option<&[u8]>,
    accepted: bool,
) -> (PromptPrefixState, Option<PromptPrefixWarning>) {
    let Some(system) = system.filter(|_| accepted) else {
        return (state, None);
    };
    let current_sha256: [u8; 32] = Sha256::digest(system).into();
    let warning = state
        .digest
        .filter(|previous| *previous != current_sha256)
        .map(|previous_sha256| PromptPrefixWarning {
            previous_sha256,
            current_sha256,
        });
    (
        PromptPrefixState {
            digest: Some(current_sha256),
        },
        warning,
    )
}
