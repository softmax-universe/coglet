package surface

import (
	"fmt"
	"unicode"
	"unicode/utf8"
)

// Local selector bounds match sdk/memory/src/diary.rs, not wire permissions.
const (
	MaxRunCompactionBatches = 8192
	MaxRunCompactionIDBytes = 128
)

// RunCompactionBatch describes one caller-owned transcript batch, oldest first.
// Cost has Rust's u32 domain; Seq has its u64 domain and is opaque metadata:
// ordering and grouping use slice position and RunID, never Seq.
// Text is deliberately absent: this utility neither stores nor rewrites history.
type RunCompactionBatch struct {
	RunID string
	Seq   uint64
	Cost  uint32
}

// SelectRunCut returns the index of the first batch retained. The caller may
// treat batches[:cut] as an older prefix and batches[cut:] as the retained tail.
// It retains at most runsKept whole contiguous runs, newest first, while their
// combined cost fits budget. The newest run is always retained, even over budget.
// It never skips an intervening run to fit an older one.
//
// runsKept must be positive (uint64 matches a 64-bit Rust usize). Budget is u64.
// At most 8192 batches are accepted. IDs must be nonempty valid UTF-8, at most
// 128 bytes and free of Unicode controls. A run may not reappear after another
// run begins. All inputs are validated, including the prefix that would be cut.
// Empty input returns zero if runsKept is positive. On error cut is zero and
// must not be used. No inputs are modified or retained; concurrent caller writes
// to the input slice require caller synchronization.
//
// This opt-in pure selector confers no authority and performs no compaction,
// summarization, provider calls, transcript access, persistence or live wiring.
func SelectRunCut(batches []RunCompactionBatch, runsKept, budget uint64) (int, error) {
	if runsKept == 0 {
		return 0, fmt.Errorf("run compaction: runsKept must be positive")
	}
	if len(batches) > MaxRunCompactionBatches {
		return 0, fmt.Errorf("run compaction: batch limit exceeded")
	}
	starts := make([]int, 0)
	seen := make(map[string]struct{})
	for i, batch := range batches {
		if !validRunCompactionID(batch.RunID) {
			return 0, fmt.Errorf("run compaction: invalid run ID at batch %d", i)
		}
		if i == 0 || batches[i-1].RunID != batch.RunID {
			if _, exists := seen[batch.RunID]; exists {
				return 0, fmt.Errorf("run compaction: interleaved run at batch %d", i)
			}
			seen[batch.RunID] = struct{}{}
			starts = append(starts, i)
		}
	}
	cut, end := 0, len(batches)
	var kept, cost uint64
	for i := len(starts) - 1; i >= 0; i-- {
		start := starts[i]
		var group uint64
		for _, batch := range batches[start:end] {
			group += uint64(batch.Cost)
		}
		// MAX_BATCHES * u32::MAX < u64::MAX, so neither group nor
		// cumulative cost can overflow. This equals Rust's saturating add
		// throughout the accepted domain, including budget == u64::MAX.
		if kept == runsKept || (kept > 0 && cost+group > budget) {
			return end, nil
		}
		kept++
		cost += group
		end, cut = start, start
	}
	return cut, nil
}

func validRunCompactionID(id string) bool {
	if id == "" || len(id) > MaxRunCompactionIDBytes || !utf8.ValidString(id) {
		return false
	}
	for _, r := range id {
		if unicode.IsControl(r) {
			return false
		}
	}
	return true
}
