package surface

import (
	"fmt"
	"unicode"
	"unicode/utf8"
)

// Last-seen bounds match the memory SDK's local recall utility. They are not
// wire limits or permissions.
const (
	MaxLastSeenIDBytes    = 128
	MaxLastSeenStateBytes = 2048
	MaxLastSeenRows       = 4096
)

// LastSeenDiff is a change from one reader's previous observation. Now is nil
// for disappearance; a pointer to an empty string is a present, empty state.
// Returned diffs own their values and can be edited without changing the table.
type LastSeenDiff struct {
	Thing string
	Was   string
	Now   *string
}

// Render uses the memory SDK's literal rendering, including "gone" for absence.
// It does not escape text for HTML, terminals, or other output contexts.
func (d LastSeenDiff) Render() string {
	now := "gone"
	if d.Now != nil {
		now = *d.Now
	}
	return fmt.Sprintf("%s was %s when you last saw it. Now it is %s.", d.Thing, d.Was, now)
}

type lastSeenKey struct{ reader, thing string }
type lastSeenRow struct {
	state  string
	seenMS uint64
}

// LastSeenTable is a bounded caller-owned per-reader observation table, not an
// authority, ranking store, capability, or persistence/transport integration.
// Its zero value is ready to use. Do not copy a table after first use. The caller
// must serialize access and supply recorded logical time; no wall clock is read.
// All readers share one nondecreasing clock. Equal timestamps are permitted.
type LastSeenTable struct {
	rows  map[lastSeenKey]lastSeenRow
	nowMS uint64
}

// Len returns the number of retained (reader, thing) rows across all readers.
func (t *LastSeenTable) Len() int { return len(t.rows) }

// LogicalTime returns the most recent successful Look time (initially zero).
func (t *LastSeenTable) LogicalTime() uint64 { return t.nowMS }

func validLastSeenID(id string) bool {
	if id == "" || len(id) > MaxLastSeenIDBytes || !utf8.ValidString(id) {
		return false
	}
	for _, r := range id {
		if unicode.IsControl(r) {
			return false
		}
	}
	return true
}

// Look records what reader sees of thing at logical time nowMS. A nil state
// means absent. The first present observation establishes a silent baseline;
// unchanged and unknown-absent observations also return nil. Changes return one
// diff and replace the baseline. Disappearance returns one diff and removes the
// row, freeing capacity; reappearance establishes a fresh silent baseline.
//
// IDs must be nonempty UTF-8, at most 128 bytes, with no Unicode control
// characters. Present state must be UTF-8 of at most 2048 bytes (empty is valid).
// At most 4096 rows may be retained across all readers. Invalid inputs, clock
// regression, and capacity refusal leave both rows and logical time unchanged.
// Even a successful unknown-absent observation advances logical time.
func (t *LastSeenTable) Look(reader, thing string, state *string, nowMS uint64) (*LastSeenDiff, error) {
	if !validLastSeenID(reader) || !validLastSeenID(thing) {
		return nil, fmt.Errorf("last seen: invalid reader or thing ID")
	}
	if state != nil && (len(*state) > MaxLastSeenStateBytes || !utf8.ValidString(*state)) {
		return nil, fmt.Errorf("last seen: invalid state")
	}
	key := lastSeenKey{reader, thing}
	prior, exists := t.rows[key]
	if !exists && state != nil && len(t.rows) >= MaxLastSeenRows {
		return nil, fmt.Errorf("last seen: row capacity exceeded")
	}
	if nowMS < t.nowMS {
		return nil, fmt.Errorf("last seen: logical clock regressed")
	}
	// Everything that can refuse is checked before either clock or rows change.
	t.nowMS = nowMS
	if state == nil {
		if !exists {
			return nil, nil
		}
		delete(t.rows, key)
		return &LastSeenDiff{Thing: thing, Was: prior.state}, nil
	}
	next := *state
	if t.rows == nil {
		t.rows = make(map[lastSeenKey]lastSeenRow)
	}
	t.rows[key] = lastSeenRow{state: next, seenMS: nowMS}
	if !exists || prior.state == next {
		return nil, nil
	}
	return &LastSeenDiff{Thing: thing, Was: prior.state, Now: &next}, nil
}
