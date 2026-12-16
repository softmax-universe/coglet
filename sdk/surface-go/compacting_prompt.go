package surface

import (
	"errors"
	"unicode/utf8"
)

// MaxCompactingPromptInputBytes bounds combined UTF-8 system/user bytes, not
// transport framing, tokens, provider cost, or cache savings.
const MaxCompactingPromptInputBytes = 256 * 1024

var (
	ErrCompactingPromptInvalid = errors.New("compacting prompt: invalid value")
	ErrCompactingPromptLimit   = errors.New("compacting prompt: input byte limit")
)

// CompactingPromptAssembly carries a local decision. GatewayInput is nil when
// a summary is needed; that decision is never permission to submit a fallback.
// The zero assembly also has no gateway input.
type CompactingPromptAssembly struct {
	Decision PrefixCompactionDecision
	system   string
	user     string
	ready    bool
}

// GatewayInput returns a fresh map with exactly the gateway's existing two
// string keys, or nil if no request is ready. It sends nothing.
func (a CompactingPromptAssembly) GatewayInput() map[string]string {
	if !a.ready {
		return nil
	}
	return map[string]string{"system": a.system, "user": a.user}
}

// CompactingPrompt is an opt-in, caller-owned assembler. Its zero value is
// invalid. Copies are independent; serialize access to a mutable instance.
// Only the controller's caller-selected prose is compacted. Keep structured
// identity, kit and reply schema outside that prose: pass PlanningPrompt.Build's
// system as stableSystem and its user as each Assemble's userTail. Assembly
// concatenates controller.Prefix() + stableSystem without parsing or re-encoding;
// the caller supplies any separator. There is no automatic injection, summarizer,
// provider call, cache-hit claim, or authority derived from these local values.
type CompactingPrompt struct {
	controller   PrefixCompaction
	stableSystem string
	inputLimit   int
}

// NewCompactingPrompt validates the controller and a required inclusive byte
// limit in 1..MaxCompactingPromptInputBytes. The standing prefix may exceed the
// chosen limit until activation; every actual assembly must fit in full.
func NewCompactingPrompt(controller PrefixCompaction, stableSystem string, inputByteLimit int) (CompactingPrompt, error) {
	if inputByteLimit < 1 || inputByteLimit > MaxCompactingPromptInputBytes {
		return CompactingPrompt{}, ErrCompactingPromptLimit
	}
	if len(stableSystem) > inputByteLimit {
		return CompactingPrompt{}, ErrCompactingPromptLimit
	}
	if !utf8.ValidString(stableSystem) {
		return CompactingPrompt{}, ErrCompactingPromptInvalid
	}
	// Consume the existing controller validator and defensive snapshot semantics.
	validated, err := RestorePrefixCompaction(controller.Snapshot())
	if err != nil {
		return CompactingPrompt{}, err
	}
	return CompactingPrompt{controller: validated, stableSystem: stableSystem, inputLimit: inputByteLimit}, nil
}

// Binding describes the exact caller-selected summary job, not a grant.
func (p CompactingPrompt) Binding() PrefixBinding { return p.controller.Binding() }

// Stage retains explicitly produced work without activating it.
func (p *CompactingPrompt) Stage(nowMS uint64, summary PrefixSummary) error {
	if p == nil {
		return ErrCompactingPromptInvalid
	}
	// Bound work before the existing summary validator scans UTF-8/whitespace.
	if len(summary.Text) > MaxPrefixSummaryBytes || len(summary.Binding.Prefix) > MaxPrefixCompactionBytes {
		return ErrCompactingPromptLimit
	}
	return p.controller.Stage(nowMS, summary)
}

// SetExpiry accepts a trusted caller observation; it performs no keepalive.
func (p *CompactingPrompt) SetExpiry(nowMS, trustedExpiresMS uint64) error {
	if p == nil {
		return ErrCompactingPromptInvalid
	}
	return p.controller.SetExpiry(nowMS, trustedExpiresMS)
}

// Assemble observes on an independent candidate, bounds and validates all UTF-8
// bytes, and only then commits the controller (including clock and staged work).
// Errors return a zero assembly and leave all state unchanged. A valid missing-
// summary observation advances the clock but returns no gateway input. userTail
// is opaque bounded text: callers using structured tails build them through
// PlanningPrompt; this helper does not parse JSON or recursively traverse data.
func (p *CompactingPrompt) Assemble(nowMS uint64, occupancy PrefixOccupancy, userTail string) (CompactingPromptAssembly, error) {
	if p == nil || p.inputLimit < 1 || p.inputLimit > MaxCompactingPromptInputBytes {
		return CompactingPromptAssembly{}, ErrCompactingPromptInvalid
	}
	// Length first bounds UTF-8 validation work even for malformed caller input.
	if len(userTail) > p.inputLimit {
		return CompactingPromptAssembly{}, ErrCompactingPromptLimit
	}
	if !utf8.ValidString(userTail) {
		return CompactingPromptAssembly{}, ErrCompactingPromptInvalid
	}
	candidate := p.controller
	decision, err := candidate.Observe(nowMS, occupancy)
	if err != nil {
		return CompactingPromptAssembly{}, err
	}
	remaining := p.inputLimit
	for _, text := range [...]string{candidate.Prefix(), p.stableSystem, userTail} {
		if len(text) > remaining {
			return CompactingPromptAssembly{}, ErrCompactingPromptLimit
		}
		remaining -= len(text)
	}
	result := CompactingPromptAssembly{Decision: decision}
	if decision != PrefixCompactionNeedsSummary {
		result.system = candidate.Prefix() + p.stableSystem
		result.user, result.ready = userTail, true
	}
	p.controller = candidate
	return result, nil
}

// CompactingPromptSnapshot is bounded local restart data, not authenticated
// storage or proof of historical time, generation, grants or provider cache state.
// Persist/decode it in trusted caller storage with a bounded reader. Restore must
// be explicit: unmarshalling directly into CompactingPrompt does not restore it.
type CompactingPromptSnapshot struct {
	Version        uint32
	Controller     PrefixCompactionSnapshot
	StableSystem   string
	InputByteLimit int
}

func (p CompactingPrompt) Snapshot() CompactingPromptSnapshot {
	return CompactingPromptSnapshot{Version: 1, Controller: p.controller.Snapshot(),
		StableSystem: p.stableSystem, InputByteLimit: p.inputLimit}
}

// RestoreCompactingPrompt validates all restart fields before returning a usable
// assembler. The existing controller restore owns prefix/staging invariants.
func RestoreCompactingPrompt(s CompactingPromptSnapshot) (CompactingPrompt, error) {
	if s.Version != 1 {
		return CompactingPrompt{}, ErrCompactingPromptInvalid
	}
	// Bound caller-owned snapshot text before controller validation scans it.
	if len(s.Controller.SourcePrefix) > MaxPrefixCompactionBytes || len(s.Controller.Prefix) > MaxPrefixCompactionBytes ||
		(s.Controller.Staged != nil && (len(s.Controller.Staged.Text) > MaxPrefixSummaryBytes || len(s.Controller.Staged.Binding.Prefix) > MaxPrefixCompactionBytes)) {
		return CompactingPrompt{}, ErrCompactingPromptLimit
	}
	controller, err := RestorePrefixCompaction(s.Controller)
	if err != nil {
		return CompactingPrompt{}, err
	}
	return NewCompactingPrompt(controller, s.StableSystem, s.InputByteLimit)
}
