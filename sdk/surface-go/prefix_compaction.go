package surface

import (
	"errors"
	"math"
	"math/bits"
	"strings"
	"unicode/utf8"
)

// These are local allocation bounds, not wire limits or token estimates.
const (
	MaxPrefixCompactionBytes = 192 * 1024
	MaxPrefixSummaryBytes    = 16 * 1024
	MaxPrefixSummaryRunes    = 6000
)

var (
	ErrPrefixCompactionInvalid = errors.New("prefix compaction: invalid value")
	ErrPrefixCompactionClock   = errors.New("prefix compaction: logical clock regressed")
	ErrPrefixCompactionBinding = errors.New("prefix compaction: wrong binding")
	ErrPrefixCompactionStaged  = errors.New("prefix compaction: already staged")
)

// PrefixOccupancy uses caller-supplied consistent units. Capacity must be
// positive and Used <= Capacity. No token count is inferred from text.
type PrefixOccupancy struct{ Used, Capacity uint64 }

// PrefixBinding binds externally produced work to exact UTF-8 bytes, byte cut,
// and generation. It is a value, not an authorization or cache-hit assertion.
type PrefixBinding struct {
	Generation uint64
	Prefix     string
	CutBytes   int
}

// Input returns the exact bytes to summarize, or an error for an invalid cut.
func (b PrefixBinding) Input() (string, error) {
	if !validPrefixCut(b.Prefix, b.CutBytes) {
		return "", ErrPrefixCompactionInvalid
	}
	return b.Prefix[:b.CutBytes], nil
}

// PrefixSummary is supplied by the caller; this package produces no summaries.
type PrefixSummary struct {
	Binding PrefixBinding
	Text    string
}

// PrefixCompactionDecision describes this observation, not submission safety.
type PrefixCompactionDecision uint8

const (
	PrefixCompactionPreserved PrefixCompactionDecision = iota
	PrefixCompactionNeedsSummary
	PrefixCompactionActivated
)

// PrefixCompactionSnapshot is a versioned restart value. Call RestorePrefixCompaction
// to validate it before use. A snapshot is not authenticated; trusted caller
// storage is required. No historical clock or generation can be proven from it.
type PrefixCompactionSnapshot struct {
	Version        uint32
	SourcePrefix   string
	SourceCutBytes int
	Prefix         string
	CutBytes       int
	Generation     uint64
	LastMS         uint64
	ExpiresMS      uint64
	HardCeilingBPS uint16
	Staged         *PrefixSummary
}

// PrefixCompaction is an opt-in, caller-owned pure value controller. The zero
// value is invalid. Copies are independent; serialize access to each mutable
// instance. All time is explicit logical milliseconds, with equal times allowed.
// Failed operations leave the entire state unchanged. No prompt/catalog utility
// or live integration uses this controller automatically.
type PrefixCompaction struct {
	sourcePrefix string
	sourceCut    int
	prefix       string
	cut          int
	generation   uint64
	lastMS       uint64
	expiresMS    uint64
	ceilingBPS   uint16
	staged       PrefixSummary
	hasStaged    bool
}

// NewPrefixCompaction accepts a UTF-8 byte cut in 1..len(prefix) and a ceiling
// in 1..10000 basis points (9000 means 90%). Expiry may already be reached.
func NewPrefixCompaction(prefix string, cutBytes int, nowMS, trustedExpiresMS uint64, hardCeilingBPS uint16) (PrefixCompaction, error) {
	c := PrefixCompaction{sourcePrefix: prefix, sourceCut: cutBytes, prefix: prefix,
		cut: cutBytes, lastMS: nowMS, expiresMS: trustedExpiresMS, ceilingBPS: hardCeilingBPS}
	if err := c.validate(); err != nil {
		return PrefixCompaction{}, err
	}
	return c, nil
}

func validPrefixCut(prefix string, cut int) bool {
	return len(prefix) <= MaxPrefixCompactionBytes && utf8.ValidString(prefix) &&
		cut > 0 && cut <= len(prefix) && (cut == len(prefix) || utf8.RuneStart(prefix[cut]))
}

func (c PrefixCompaction) validate() error {
	if !validPrefixCut(c.sourcePrefix, c.sourceCut) || !validPrefixCut(c.prefix, c.cut) ||
		c.ceilingBPS == 0 || c.ceilingBPS > 10000 {
		return ErrPrefixCompactionInvalid
	}
	// Every reachable state retains the original suffix byte-for-byte. An
	// unactivated state must also retain the original prefix and cut exactly.
	if c.prefix[c.cut:] != c.sourcePrefix[c.sourceCut:] ||
		(c.generation == 0 && (c.prefix != c.sourcePrefix || c.cut != c.sourceCut)) ||
		(c.generation > 0 && !validPrefixSummaryText(c.prefix[:c.cut])) {
		return ErrPrefixCompactionInvalid
	}
	if c.hasStaged {
		return c.validateSummary(c.staged)
	}
	return nil
}

func validPrefixSummaryText(s string) bool {
	return utf8.ValidString(s) && strings.TrimSpace(s) != "" &&
		len(s) <= MaxPrefixSummaryBytes && utf8.RuneCountInString(s) <= MaxPrefixSummaryRunes
}

func (c PrefixCompaction) validateSummary(s PrefixSummary) error {
	if !validPrefixCut(s.Binding.Prefix, s.Binding.CutBytes) || !validPrefixSummaryText(s.Text) {
		return ErrPrefixCompactionInvalid
	}
	if s.Binding != c.Binding() {
		return ErrPrefixCompactionBinding
	}
	if c.generation == math.MaxUint64 || len(s.Text)+len(c.prefix)-c.cut > MaxPrefixCompactionBytes {
		return ErrPrefixCompactionInvalid
	}
	return nil
}

// Prefix returns bytes for caller assembly; no tail or other prompt state is read.
func (c PrefixCompaction) Prefix() string { return c.prefix }

// Binding returns an independent value describing the current summary input.
func (c PrefixCompaction) Binding() PrefixBinding {
	return PrefixBinding{Generation: c.generation, Prefix: c.prefix, CutBytes: c.cut}
}

func (c PrefixCompaction) check(nowMS uint64) error {
	if err := c.validate(); err != nil {
		return err
	}
	if nowMS < c.lastMS {
		return ErrPrefixCompactionClock
	}
	return nil
}

// Stage retains one produced job. Even when already eligible, staging alone
// never rewrites prefix bytes. A second job is refused, not replaced.
func (c *PrefixCompaction) Stage(nowMS uint64, s PrefixSummary) error {
	if err := c.check(nowMS); err != nil {
		return err
	}
	if err := c.validateSummary(s); err != nil {
		return err
	}
	if c.hasStaged {
		return ErrPrefixCompactionStaged
	}
	c.staged, c.hasStaged, c.lastMS = s, true, nowMS
	return nil
}

// SetExpiry records trusted caller input without rewriting bytes or dropping
// work. It performs no keepalive and infers no provider cache reuse.
func (c *PrefixCompaction) SetExpiry(nowMS, trustedExpiresMS uint64) error {
	if err := c.check(nowMS); err != nil {
		return err
	}
	c.expiresMS, c.lastMS = trustedExpiresMS, nowMS
	return nil
}

// Observe activates at now >= expiry OR used/capacity >= ceiling/10000.
// Multiplication uses full 128-bit products to avoid overflow or rounding.
// Missing work is explicit and is not permission to submit an oversized prompt.
// Activation consumes the staged job once and advances its generation even for
// a byte-identical replacement. Callers explicitly stage any subsequent job.
func (c *PrefixCompaction) Observe(nowMS uint64, occupancy PrefixOccupancy) (PrefixCompactionDecision, error) {
	if err := c.check(nowMS); err != nil {
		return PrefixCompactionPreserved, err
	}
	if occupancy.Capacity == 0 || occupancy.Used > occupancy.Capacity {
		return PrefixCompactionPreserved, ErrPrefixCompactionInvalid
	}
	lh, ll := bits.Mul64(occupancy.Used, 10000)
	rh, rl := bits.Mul64(occupancy.Capacity, uint64(c.ceilingBPS))
	eligible := nowMS >= c.expiresMS || lh > rh || (lh == rh && ll >= rl)
	decision := PrefixCompactionPreserved
	if eligible {
		decision = PrefixCompactionNeedsSummary
		if c.hasStaged {
			c.prefix = c.staged.Text + c.prefix[c.cut:]
			c.cut = len(c.staged.Text)
			c.generation++
			c.staged, c.hasStaged = PrefixSummary{}, false
			decision = PrefixCompactionActivated
		}
	}
	c.lastMS = nowMS
	return decision, nil
}

// Snapshot returns independent restart data, including an independent staged job.
func (c PrefixCompaction) Snapshot() PrefixCompactionSnapshot {
	s := PrefixCompactionSnapshot{Version: 1, SourcePrefix: c.sourcePrefix, SourceCutBytes: c.sourceCut,
		Prefix: c.prefix, CutBytes: c.cut, Generation: c.generation, LastMS: c.lastMS,
		ExpiresMS: c.expiresMS, HardCeilingBPS: c.ceilingBPS}
	if c.hasStaged {
		job := c.staged
		s.Staged = &job
	}
	return s
}

// RestorePrefixCompaction validates restart data and copies staged work. On
// refusal it returns an invalid zero controller, never a partially restored one.
// Callers persist/decode the snapshot themselves and retain trusted clock state.
func RestorePrefixCompaction(s PrefixCompactionSnapshot) (PrefixCompaction, error) {
	if s.Version != 1 {
		return PrefixCompaction{}, ErrPrefixCompactionInvalid
	}
	c := PrefixCompaction{sourcePrefix: s.SourcePrefix, sourceCut: s.SourceCutBytes,
		prefix: s.Prefix, cut: s.CutBytes, generation: s.Generation, lastMS: s.LastMS,
		expiresMS: s.ExpiresMS, ceilingBPS: s.HardCeilingBPS}
	if s.Staged != nil {
		c.staged, c.hasStaged = *s.Staged, true
	}
	if err := c.validate(); err != nil {
		return PrefixCompaction{}, err
	}
	return c, nil
}
