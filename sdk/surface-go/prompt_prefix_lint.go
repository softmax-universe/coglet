package surface

import "crypto/sha256"

// PromptPrefixState is a caller-owned, comparable baseline for one request
// stream. Its zero value has no baseline. Copying it creates an independent
// stream; it retains only baseline presence and a SHA-256 digest, not plaintext.
type PromptPrefixState struct {
	present bool
	digest  [sha256.Size]byte
}

// PromptPrefixWarning describes a change between accepted system strings.
// These are digests of the exact supplied bytes, not cache-hit claims.
type PromptPrefixWarning struct {
	PreviousSHA256 [sha256.Size]byte
	CurrentSHA256  [sha256.Size]byte
}

// ObservePromptPrefix returns the next baseline and, when an established
// baseline changes, a digest-only warning. The caller supplies acceptance after
// submitting the request and stores the returned state separately per stream.
// A rejected request or nil system leaves state unchanged; an accepted empty
// string is a valid baseline. Only system bytes are hashed, without parsing or
// normalization. User tails, envelopes, and kit sets are not inputs.
//
// This helper performs no I/O or logging and does not mutate the request or
// infer provider acceptance or cache behavior.
func ObservePromptPrefix(state PromptPrefixState, system *string, accepted bool) (PromptPrefixState, *PromptPrefixWarning) {
	if !accepted || system == nil {
		return state, nil
	}
	next := PromptPrefixState{present: true, digest: sha256.Sum256([]byte(*system))}
	if !state.present || state.digest == next.digest {
		return next, nil
	}
	return next, &PromptPrefixWarning{
		PreviousSHA256: state.digest,
		CurrentSHA256:  next.digest,
	}
}
