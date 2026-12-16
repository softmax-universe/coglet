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

// MaxLastSeenBatch bounds both observations and emitted diffs per batch.
const MaxLastSeenBatch = 256

// MaxLastSeenOutputBytes bounds the sum of reader, thing, was and present now
// UTF-8 bytes in batch diffs, not Render formatting or escaped output bytes.
const MaxLastSeenOutputBytes = MaxLastSeenBatch * (2*MaxLastSeenIDBytes + 2*MaxLastSeenStateBytes)

// LastSeenObservation is one explicit observation at caller-recorded logical time.
// A nil State means absent; omission from a batch never implies disappearance.
type LastSeenObservation struct {
	Reader string
	Thing  string
	State  *string
	NowMS  uint64
}

// LastSeenReaderDiff retains the emitting reader even when other inputs are silent.
type LastSeenReaderDiff struct {
	Reader string
	Diff   LastSeenDiff
}

// LastSeenOutputLimits sets inclusive batch output bounds. Zero permits only
// silent results. Limits above the hard maxima (or below zero) are invalid.
// For the hard maxima use DefaultLastSeenOutputLimits.
type LastSeenOutputLimits struct {
	Diffs     int
	TextBytes int
}

// DefaultLastSeenOutputLimits returns the hard batch output maxima.
func DefaultLastSeenOutputLimits() LastSeenOutputLimits {
	return LastSeenOutputLimits{Diffs: MaxLastSeenBatch, TextBytes: MaxLastSeenOutputBytes}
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

// ObserveBatch atomically applies at most MaxLastSeenBatch observations in input
// order, with the same validation and nondecreasing logical time as Look (equal
// times are allowed). Each (reader, thing) pair may occur only once; the same
// thing for different readers is valid. Only changes emit reader-labelled diffs,
// in input order. All returned values are detached from retained rows.
//
// State is staged in a bounded copy and committed only after every observation
// and output limit validates. Any error returns nil output and preserves rows
// and logical time. Empty batches do not advance time. Nothing is inferred from
// omission. The caller must serialize access just as for Look.
func (t *LastSeenTable) ObserveBatch(observations []LastSeenObservation, limits LastSeenOutputLimits) ([]LastSeenReaderDiff, error) {
	if len(observations) > MaxLastSeenBatch {
		return nil, fmt.Errorf("last seen: batch limit exceeded")
	}
	if limits.Diffs < 0 || limits.Diffs > MaxLastSeenBatch || limits.TextBytes < 0 || limits.TextBytes > MaxLastSeenOutputBytes {
		return nil, fmt.Errorf("last seen: invalid output limits")
	}
	keys := make(map[lastSeenKey]struct{}, len(observations))
	for _, o := range observations {
		key := lastSeenKey{o.Reader, o.Thing}
		if _, exists := keys[key]; exists {
			return nil, fmt.Errorf("last seen: duplicate reader/thing pair")
		}
		keys[key] = struct{}{}
	}
	if len(observations) == 0 {
		return nil, nil
	}
	candidate := LastSeenTable{nowMS: t.nowMS, rows: make(map[lastSeenKey]lastSeenRow, len(t.rows))}
	for key, row := range t.rows {
		candidate.rows[key] = row
	}
	var output []LastSeenReaderDiff
	textBytes := 0
	for _, o := range observations {
		diff, err := candidate.Look(o.Reader, o.Thing, o.State, o.NowMS)
		if err != nil {
			return nil, err
		}
		if diff == nil {
			continue
		}
		// Every term is bounded by Look and at most 256 diffs are possible,
		// so this sum cannot overflow even a 32-bit int.
		textBytes += len(o.Reader) + len(diff.Thing) + len(diff.Was)
		if diff.Now != nil {
			textBytes += len(*diff.Now)
		}
		if len(output) >= limits.Diffs || textBytes > limits.TextBytes {
			return nil, fmt.Errorf("last seen: output limit exceeded")
		}
		output = append(output, LastSeenReaderDiff{Reader: o.Reader, Diff: *diff})
	}
	*t = candidate
	return output, nil
}

// LogicalTime returns the most recent successful observation time (initially zero).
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
