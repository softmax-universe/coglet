package surface

import (
	"fmt"
	"slices"
)

// UnbiddenCooldown is a caller-owned per-record suppression deadline in logical
// milliseconds. The exact deadline is eligible again.
type UnbiddenCooldown struct {
	ID      string
	UntilMS uint64
}

// UnbiddenRecallState is explicit replayable caller-owned state. Its zero value
// starts a new history. Preserve Revision and LastCommittedMS even when entries
// expire: they fence stale previews and backwards time. Entries are bounded by
// MaxRecallRecords; callers may persist/copy this value, but must also copy its
// slice when making independent histories. This is not an authorization boundary.
type UnbiddenRecallState struct {
	Revision        uint64
	LastCommittedMS uint64
	Entries         []UnbiddenCooldown
}

// UnbiddenRecallPreview is an immutable proposal, not an insertion into a prompt.
// Discard it to reject it. Record returns literal text; callers must decide how
// to safely include it in their own bounded planning context before Commit.
// A preview must not be committed concurrently with other state operations.
type UnbiddenRecallPreview struct {
	hit    RecallHit
	before UnbiddenRecallState
	after  UnbiddenRecallState
}

// Record returns the single selected positive match, with no rendering or I/O.
func (p *UnbiddenRecallPreview) Record() RecallHit { return p.hit }

// Commit records acceptance only if state still exactly matches the preview's
// input snapshot. Call only after accepting Record into planning. Stale/nil
// previews and malformed/changed state are refused without mutation. This local
// comparison is not a grant, authenticity check, or concurrency primitive.
func (p *UnbiddenRecallPreview) Commit(state *UnbiddenRecallState) error {
	if p == nil || state == nil || p.after.Revision == 0 ||
		state.Revision != p.before.Revision || state.LastCommittedMS != p.before.LastCommittedMS ||
		!slices.Equal(state.Entries, p.before.Entries) {
		return fmt.Errorf("unbidden recall: stale or invalid preview/state")
	}
	*state = cloneUnbiddenState(p.after)
	return nil
}

// UnbiddenRecall previews at most one eligible positive match over explicitly
// supplied, already-authorized records. perception.Text/Tags describe what the
// caller currently perceives; all ranking/forgetting/seed semantics are those of
// SelectRecall. Limit must be 0 or 1 (0 validates but disables output). This API
// does not fetch memory, infer grants, consult a clock, call providers, mutate
// records/state, or inject a prompt. Opting in and accepting remain caller acts.
//
// Cooldown is per record, not global. Suppressed records are excluded BEFORE
// ranking, so an eligible lower-ranked match can win. All records and state are
// validated even when disabled/suppressed/unmatched. Time must not precede any
// record LastUsedMS or the last accepted commit. Rejected previews leave no time
// watermark; the caller owns ordering among uncommitted events. A successful
// commit increments Revision even at the same time or with zero cooldown.
//
// Overflow of nowMS+cooldownMS, revision exhaustion, duplicate IDs, and bounds
// violations refuse atomically (nil preview). Expired entries are pruned only
// on successful commit; at most MaxRecallRecords deadlines are retained. Caller
// inputs must not be concurrently mutated. The result owns all retained values.
func UnbiddenRecall(records []RecallRecord, perception RecallQuery, nowMS, cooldownMS uint64, state UnbiddenRecallState) (*UnbiddenRecallPreview, error) {
	if len(state.Entries) > MaxRecallRecords || perception.Limit < 0 || perception.Limit > 1 {
		return nil, fmt.Errorf("unbidden recall: state or output limit exceeded")
	}
	if state.Revision == ^uint64(0) || cooldownMS > ^uint64(0)-nowMS {
		return nil, fmt.Errorf("unbidden recall: time or revision overflow")
	}
	if nowMS < state.LastCommittedMS || (state.Revision == 0 && (state.LastCommittedMS != 0 || len(state.Entries) != 0)) {
		return nil, fmt.Errorf("unbidden recall: invalid state or backwards time")
	}
	deadlines := make(map[string]uint64, len(state.Entries))
	for _, e := range state.Entries {
		if !validRecallID(e.ID) || e.UntilMS <= state.LastCommittedMS {
			return nil, fmt.Errorf("unbidden recall: invalid cooldown")
		}
		if _, exists := deadlines[e.ID]; exists {
			return nil, fmt.Errorf("unbidden recall: duplicate cooldown ID")
		}
		deadlines[e.ID] = e.UntilMS
	}
	// Reuse the landed validator even for records suppressed by cooldown. Do not
	// duplicate its tokenization, integer scorer, forgetting draw, or tie rules.
	validation := perception
	validation.Limit = 0
	if _, err := SelectRecall(records, validation, nowMS); err != nil {
		return nil, err
	}
	eligible := make([]RecallRecord, 0, len(records))
	for _, r := range records {
		if until, exists := deadlines[r.ID]; !exists || nowMS >= until {
			eligible = append(eligible, r)
		}
	}
	hits, err := SelectRecall(eligible, perception, nowMS)
	if err != nil || len(hits) == 0 {
		return nil, err
	}
	next := UnbiddenRecallState{Revision: state.Revision + 1, LastCommittedMS: nowMS}
	for _, e := range state.Entries {
		if nowMS < e.UntilMS {
			next.Entries = append(next.Entries, e)
		}
	}
	if cooldownMS != 0 {
		if len(next.Entries) == MaxRecallRecords {
			return nil, fmt.Errorf("unbidden recall: cooldown capacity exceeded")
		}
		next.Entries = append(next.Entries, UnbiddenCooldown{ID: hits[0].ID, UntilMS: nowMS + cooldownMS})
	}
	// Canonical state makes persistence/replay independent of caller entry order.
	slices.SortFunc(next.Entries, func(a, b UnbiddenCooldown) int {
		if a.ID < b.ID {
			return -1
		}
		if a.ID > b.ID {
			return 1
		}
		return 0
	})
	return &UnbiddenRecallPreview{hit: hits[0], before: cloneUnbiddenState(state), after: next}, nil
}

func cloneUnbiddenState(s UnbiddenRecallState) UnbiddenRecallState {
	s.Entries = slices.Clone(s.Entries)
	return s
}
