package surface

import (
	"fmt"
	"math"
	"sort"
)

// RetentionKind selects explicit initial stability in logical memory-days.
// This local float API is not the fixed-point RecallRecord store profile.
type RetentionKind string

const (
	RetentionEpisode    RetentionKind = "episode"
	RetentionFact       RetentionKind = "fact"
	MaxRetentionRecords               = MaxRecallRecords
)

// RetentionSeed is already authorized by the caller. Weight must be finite and
// positive; episode stability is Weight, fact stability is 4*Weight.
type RetentionSeed struct {
	ID     string
	Kind   RetentionKind
	Weight float64
	Pinned bool
}

// RetentionRecord is caller-owned state, not a wire or persistence schema.
// LastUsed and Stability use the same caller-defined logical memory-day unit.
// No helper tracks time across calls: the caller owns ordering and snapshots.
type RetentionRecord struct {
	ID        string
	LastUsed  float64
	Stability float64
	Pinned    bool
}

// RetentionDecay returns (1 + 19/81 * elapsed/stability)^-0.5 in [0,1].
// It uses the same FSRS curve as RecallChancePPM, but preserves fractional
// logical days rather than quantizing to integer milliseconds or ppm. Invalid
// inputs and nonrepresentable intermediate ratios are refused, not clamped.
func RetentionDecay(elapsed, stability float64) (float64, error) {
	if !retentionTime(elapsed) || !retentionPositive(stability) {
		return 0, fmt.Errorf("retention: invalid elapsed or stability")
	}
	// Divide first to preserve subnormal inputs; scale first only when that
	// ratio overflows but the scaled ratio may still be representable.
	x := elapsed / stability
	if math.IsInf(x, 0) {
		x = (elapsed * (19.0 / 81.0)) / stability
	} else {
		x *= 19.0 / 81.0
	}
	if math.IsInf(x, 0) {
		return 0, fmt.Errorf("retention: decay overflow")
	}
	return 1 / math.Sqrt(1+x), nil
}

// InitializeRetention returns a new bounded snapshot. IDs follow the existing
// recall ID grammar. Any refusal returns nil without changing seeds.
func InitializeRetention(seeds []RetentionSeed, now float64) ([]RetentionRecord, error) {
	if len(seeds) > MaxRetentionRecords || !retentionTime(now) {
		return nil, fmt.Errorf("retention: capacity or time invalid")
	}
	out := make([]RetentionRecord, 0, len(seeds))
	ids := make(map[string]bool, len(seeds))
	for _, s := range seeds {
		if !validRecallID(s.ID) || ids[s.ID] || !retentionPositive(s.Weight) {
			return nil, fmt.Errorf("retention: invalid seed or duplicate ID")
		}
		ids[s.ID] = true
		stability := s.Weight
		switch s.Kind {
		case RetentionEpisode:
		case RetentionFact:
			stability *= 4
		default:
			return nil, fmt.Errorf("retention: unknown kind")
		}
		if !retentionPositive(stability) {
			return nil, fmt.Errorf("retention: initial stability overflow")
		}
		out = append(out, RetentionRecord{s.ID, now, stability, s.Pinned})
	}
	return out, nil
}

// UseRetention explicitly reinforces selected IDs with stability multiplied by
// 1+15*(1-retention), and moves LastUsed to now. Pinned retention is always 1,
// so pinned stability does not grow. Every record and ID is validated even for
// an empty selection. Unknown/duplicate IDs, regressions and overflow refuse the
// entire batch (nil output). Input slices are never modified or retained.
// Callers must not concurrently mutate inputs during any helper call.
func UseRetention(records []RetentionRecord, usedIDs []string, now float64) ([]RetentionRecord, error) {
	if len(usedIDs) > MaxRetentionRecords {
		return nil, fmt.Errorf("retention: use capacity exceeded")
	}
	chances, err := retentionSnapshot(records, now)
	if err != nil {
		return nil, err
	}
	byID := make(map[string]int, len(records))
	for i, r := range records {
		byID[r.ID] = i
	}
	seen := make(map[string]bool, len(usedIDs))
	out := append([]RetentionRecord{}, records...)
	for _, id := range usedIDs {
		i, ok := byID[id]
		if !ok || seen[id] {
			return nil, fmt.Errorf("retention: unknown or duplicate use ID")
		}
		seen[id] = true
		stability := records[i].Stability * (1 + 15*(1-chances[i]))
		if !retentionPositive(stability) {
			return nil, fmt.Errorf("retention: reuse stability overflow")
		}
		out[i].Stability = stability
		out[i].LastUsed = now
	}
	return out, nil
}

// SweepRetention returns at most limit IDs whose retention is strictly below
// .25, sorted by ID bytes. limit must be 0..MaxRetentionRecords. It validates
// the whole bounded snapshot even for limit=0; no records are deleted, touched,
// merged or injected into prompts. The caller explicitly chooses what to keep
// and how already-authorized surviving content enters its planning context.
// This helper is not an authorization boundary, and has no storage or clocks.
func SweepRetention(records []RetentionRecord, now float64, limit int) ([]string, error) {
	if limit < 0 || limit > MaxRetentionRecords {
		return nil, fmt.Errorf("retention: sweep limit invalid")
	}
	chances, err := retentionSnapshot(records, now)
	if err != nil {
		return nil, err
	}
	out := make([]string, 0)
	for i, r := range records {
		if chances[i] < .25 {
			out = append(out, r.ID)
		}
	}
	sort.Strings(out)
	if len(out) > limit {
		out = out[:limit]
	}
	return out, nil
}

func retentionSnapshot(records []RetentionRecord, now float64) ([]float64, error) {
	if len(records) > MaxRetentionRecords || !retentionTime(now) {
		return nil, fmt.Errorf("retention: capacity or time invalid")
	}
	chances := make([]float64, len(records))
	ids := make(map[string]bool, len(records))
	for i, r := range records {
		if !validRecallID(r.ID) || ids[r.ID] || !retentionTime(r.LastUsed) || now < r.LastUsed || !retentionPositive(r.Stability) {
			return nil, fmt.Errorf("retention: invalid record, duplicate ID or time regression")
		}
		ids[r.ID] = true
		chance, err := RetentionDecay(now-r.LastUsed, r.Stability)
		if err != nil {
			return nil, err
		}
		if r.Pinned {
			chance = 1
		}
		chances[i] = chance
	}
	return chances, nil
}

func retentionTime(x float64) bool {
	return x >= 0 && !math.IsInf(x, 0) && !math.IsNaN(x)
}

func retentionPositive(x float64) bool { return x > 0 && retentionTime(x) }
