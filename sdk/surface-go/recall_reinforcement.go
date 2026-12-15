package surface

import "fmt"

// MaxRecallStabilityMS is the Rust store's ten-memory-year growth ceiling.
const MaxRecallStabilityMS uint64 = 3650 * RecallDayMS

// RecallMemoryKind controls initial stability, not authority or selection.
type RecallMemoryKind string

const (
	RecallEpisode RecallMemoryKind = "episode"
	RecallFact    RecallMemoryKind = "fact"
)

// RecallInitialRecord contains already-authorized caller data. Initialization
// assigns times, stability and a zero use count; it never infers witnesses.
type RecallInitialRecord struct {
	ID             string
	Text           string
	Tags           []string
	WeightPermille uint32
	Pinned         bool
	Kind           RecallMemoryKind
}

// RecallReinforcementRecord owns a selection record plus explicit-use metadata.
// Record may be passed to SelectRecall, which never increments Uses.
type RecallReinforcementRecord struct {
	Record    RecallRecord
	Kind      RecallMemoryKind
	CreatedMS uint64
	Uses      uint32
}

// RecallReinforcementSnapshot is a caller-owned, JSON-roundtrippable value.
// ClockMS tracks successful initialization/touch calls, including empty touches.
// Retain the returned clock across calls: discarding it discards ordering proof.
// No helper stores state, reads a clock, authorizes data, or injects prompts.
type RecallReinforcementSnapshot struct {
	ClockMS uint64
	Records []RecallReinforcementRecord
}

// InitializeRecallReinforcement initializes at most MaxRecallRecords records at
// one logical time. Episodes start at one memory-day, facts at four, multiplied
// by weight/1000 and clamped to [1, MaxRecallStabilityMS]. All inputs are checked
// before any result is returned; failure returns nil. Output owns its tag slices.
func InitializeRecallReinforcement(records []RecallInitialRecord, nowMS uint64) (*RecallReinforcementSnapshot, error) {
	if len(records) > MaxRecallRecords {
		return nil, fmt.Errorf("recall reinforcement: record limit exceeded")
	}
	next := &RecallReinforcementSnapshot{ClockMS: nowMS, Records: make([]RecallReinforcementRecord, len(records))}
	for i, r := range records {
		days := uint64(1)
		switch r.Kind {
		case RecallEpisode:
		case RecallFact:
			days = 4
		default:
			return nil, fmt.Errorf("recall reinforcement: invalid kind")
		}
		// Bounds on days and validated weight keep this product within uint64.
		if r.WeightPermille == 0 || r.WeightPermille > MaxRecallWeightPermille {
			return nil, fmt.Errorf("recall reinforcement: invalid weight")
		}
		stability := days * RecallDayMS * uint64(r.WeightPermille) / 1000
		if stability < 1 {
			stability = 1
		}
		if stability > MaxRecallStabilityMS {
			stability = MaxRecallStabilityMS
		}
		next.Records[i] = RecallReinforcementRecord{
			Record: RecallRecord{ID: r.ID, Text: r.Text, Tags: r.Tags, WeightPermille: r.WeightPermille, Pinned: r.Pinned, LastUsedMS: nowMS, StabilityMS: stability},
			Kind:   r.Kind, CreatedMS: nowMS,
		}
	}
	if err := validateRecallReinforcement(*next); err != nil {
		return nil, err
	}
	// Clone only after every bound is checked: malformed tag counts must not
	// cause allocation proportional to caller-owned, potentially shared slices.
	for i := range next.Records {
		next.Records[i].Record.Tags = cloneRecallTags(next.Records[i].Record.Tags)
	}
	return next, nil
}

// TouchRecall explicitly reinforces selected IDs in one atomic batch. Selection
// alone is not use. All snapshot rows (even untouched ones), IDs, configuration
// and time are validated before output. Duplicate/unknown IDs are refused.
// Neither input nor nested tags are mutated or shared with the returned value.
// Callers must not concurrently mutate inputs while either helper runs.
//
// Chance uses elapsed event time scaled by forgetfulnessPermille (0..1000000).
// Growth is floor(stability * (1000000 + 15*(1000000-chance))/1000000), capped at
// ten memory-years. Pinned chance is 1000000: stability stays unchanged, while
// LastUsedMS and saturating Uses still advance. Same-time touches are allowed.
func TouchRecall(snapshot RecallReinforcementSnapshot, ids []string, nowMS uint64, forgetfulnessPermille uint32) (*RecallReinforcementSnapshot, error) {
	if len(ids) > MaxRecallRecords || forgetfulnessPermille > MaxRecallForgetfulnessPermille {
		return nil, fmt.Errorf("recall reinforcement: touch limit or configuration invalid")
	}
	if err := validateRecallReinforcement(snapshot); err != nil {
		return nil, err
	}
	if nowMS < snapshot.ClockMS {
		return nil, fmt.Errorf("recall reinforcement: event time regressed")
	}
	positions := make(map[string]int, len(snapshot.Records))
	for i, r := range snapshot.Records {
		positions[r.Record.ID] = i
	}
	seen := make(map[string]bool, len(ids))
	for _, id := range ids {
		if !validRecallID(id) || seen[id] {
			return nil, fmt.Errorf("recall reinforcement: invalid or duplicate touch ID")
		}
		if _, ok := positions[id]; !ok {
			return nil, fmt.Errorf("recall reinforcement: unknown touch ID")
		}
		seen[id] = true
	}
	next := &RecallReinforcementSnapshot{ClockMS: nowMS, Records: make([]RecallReinforcementRecord, len(snapshot.Records))}
	for i, r := range snapshot.Records {
		r.Record.Tags = cloneRecallTags(r.Record.Tags)
		if seen[r.Record.ID] {
			chance := RecallPPM
			if !r.Record.Pinned {
				chance = RecallChancePPM(recallElapsed(nowMS-r.Record.LastUsedMS, forgetfulnessPermille), r.Record.StabilityMS)
			}
			// Valid stability <= 3650 days; even the 16x product fits uint64.
			grown := r.Record.StabilityMS * (RecallPPM + 15*(RecallPPM-chance)) / RecallPPM
			if grown > MaxRecallStabilityMS {
				grown = MaxRecallStabilityMS
			}
			r.Record.StabilityMS = grown
			r.Record.LastUsedMS = nowMS
			if r.Uses < ^uint32(0) {
				r.Uses++
			}
		}
		next.Records[i] = r
	}
	return next, nil
}

func validateRecallReinforcement(snapshot RecallReinforcementSnapshot) error {
	if len(snapshot.Records) > MaxRecallRecords {
		return fmt.Errorf("recall reinforcement: record limit exceeded")
	}
	records := make([]RecallRecord, len(snapshot.Records))
	for i, r := range snapshot.Records {
		if (r.Kind != RecallEpisode && r.Kind != RecallFact) || r.CreatedMS > r.Record.LastUsedMS || r.Record.StabilityMS == 0 || r.Record.StabilityMS > MaxRecallStabilityMS {
			return fmt.Errorf("recall reinforcement: malformed state")
		}
		records[i] = r.Record
	}
	// Reuse selection's full record validation (including untouched rows and tag
	// terms), with no ranking/draw/output and no implicit reinforcement.
	_, err := SelectRecall(records, RecallQuery{Limit: 0}, snapshot.ClockMS)
	return err
}

func cloneRecallTags(tags []string) []string {
	if tags == nil {
		return nil
	}
	return append(make([]string, 0, len(tags)), tags...)
}
