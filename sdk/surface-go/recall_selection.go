package surface

import (
	"encoding/binary"
	"fmt"
	"math/big"
	"sort"
	"strings"
	"unicode"
	"unicode/utf8"
)

// Recall bounds are local SDK limits, not wire limits or permissions. Text byte
// bounds also bound ASCII term counts (at most (bytes+1)/2 distinct terms).
const (
	RecallDayMS                    uint64 = 86_400_000
	RecallPPM                      uint64 = 1_000_000
	MaxRecallRecords                      = 2048
	MaxRecallIDBytes                      = 128
	MaxRecallTextBytes                    = 2048
	MaxRecallQueryBytes                   = 4096
	MaxRecallTags                         = 8
	MaxRecallTagBytes                     = 128
	MaxRecallHits                         = 8
	MaxRecallWeightPermille               = 100_000
	MaxRecallForgetfulnessPermille        = 1_000_000
)

// RecallRecord is an already-authorized caller-owned snapshot. StabilityMS and
// LastUsedMS are supplied state; selection neither touches nor persists them.
// Stability zero has the Rust chance function's one-millisecond floor. All
// uint64 stability values are supported, including values above Rust's store
// growth ceiling. WeightPermille must be 1..100000 (1000 = 1x).
type RecallRecord struct {
	ID             string
	Text           string
	Tags           []string
	WeightPermille uint32
	Pinned         bool
	LastUsedMS     uint64
	StabilityMS    uint64
}

// RecallQuery supplies every variable input. ForgetfulnessPermille is memory
// time per event time: 1000 = 1x, zero = never forget. Seed is hashed as eight
// little-endian bytes followed by record ID, using wrapping FNV-1a, as in Rust.
// Limit must be 0..MaxRecallHits; larger values are refused, not truncated.
type RecallQuery struct {
	Text                  string
	Tags                  []string
	Seed                  uint64
	Limit                 int
	ForgetfulnessPermille uint32
}

// RecallHit owns its values. Text is literal, not rendered or output-escaped.
// Score is weighted relevance before forgetting; ChancePPM is not authority.
type RecallHit struct {
	ID        string
	Text      string
	Score     uint64
	ChancePPM uint64
}

// RecallChancePPM is the exact integer FSRS chance from sdk/memory/src/recall.rs:
// floor(sqrt(floor(81*s*10^12/(81*s+19*t)))), s=max(stabilityMS,1).
// Inputs are memory milliseconds, not wall time. Integer intermediates are at
// most 113 bits even at uint64 extremes; no floating point is used.
func RecallChancePPM(elapsedMS, stabilityMS uint64) uint64 {
	if stabilityMS == 0 {
		stabilityMS = 1
	}
	var s, t, numerator, denominator big.Int
	s.SetUint64(stabilityMS)
	s.Mul(&s, big.NewInt(81))
	t.SetUint64(elapsedMS)
	t.Mul(&t, big.NewInt(19))
	denominator.Add(&s, &t)
	numerator.Mul(&s, big.NewInt(int64(RecallPPM*RecallPPM)))
	numerator.Quo(&numerator, &denominator)
	return numerator.Sqrt(&numerator).Uint64()
}

// SelectRecall is an opt-in, bounded, deterministic selector over explicitly
// supplied already-authorized records. It is NOT a private-memory authorization
// boundary: callers must filter records before calling. There is no reader/group
// lookup, provider, storage, embedding, clock, state update, or automatic prompt
// injection. Callers explicitly choose whether/how hits enter planning context.
//
// Matching uses sets of lowercase ASCII alphanumeric terms; tags are tokenized
// the same way, with at most eight distinct tag terms. Relevance is
// (shared words*1000 + shared tags*2000)*weight/1000. Positive-score records pass
// iff FNV(seed LE || ID)%1000000 < chance. Pinned means chance=1000000, not an
// exemption from relevance, validation, or output limits. Results sort by score
// descending then UTF-8 ID bytes ascending, independent of input order.
//
// Every input is validated even for Limit=0, including unmatched records and
// pinned timestamps. nowMS must be >= every LastUsedMS. This stateless helper
// cannot detect regression between separate calls; the caller owns event order.
// Failure returns nil and an error, never partial hits. Inputs are never mutated;
// callers must not concurrently mutate their slices during selection.
func SelectRecall(records []RecallRecord, q RecallQuery, nowMS uint64) ([]RecallHit, error) {
	if len(records) > MaxRecallRecords || len(q.Text) > MaxRecallQueryBytes || len(q.Tags) > MaxRecallTags || q.Limit < 0 || q.Limit > MaxRecallHits {
		return nil, fmt.Errorf("recall: record, query or output limit exceeded")
	}
	if q.ForgetfulnessPermille > MaxRecallForgetfulnessPermille || !utf8.ValidString(q.Text) {
		return nil, fmt.Errorf("recall: invalid query")
	}
	if err := recallTagSizes(q.Tags); err != nil {
		return nil, err
	}
	// Check all sizes/IDs/times before any tokenization, scoring, or draw.
	ids := make(map[string]struct{}, len(records))
	for _, r := range records {
		if !validRecallID(r.ID) || len(r.Text) == 0 || len(r.Text) > MaxRecallTextBytes || !utf8.ValidString(r.Text) || r.WeightPermille == 0 || r.WeightPermille > MaxRecallWeightPermille {
			return nil, fmt.Errorf("recall: invalid record")
		}
		if _, exists := ids[r.ID]; exists {
			return nil, fmt.Errorf("recall: duplicate ID")
		}
		ids[r.ID] = struct{}{}
		if nowMS < r.LastUsedMS {
			return nil, fmt.Errorf("recall: event time regressed")
		}
		if err := recallTagSizes(r.Tags); err != nil {
			return nil, err
		}
	}
	words := recallTerms(q.Text)
	tags, err := recallTagTerms(q.Tags)
	if err != nil {
		return nil, err
	}
	recordTags := make([]map[string]struct{}, len(records))
	for i, r := range records {
		recordTags[i], err = recallTagTerms(r.Tags)
		if err != nil {
			return nil, err
		}
	}
	out := make([]RecallHit, 0, q.Limit)
	if q.Limit == 0 {
		return out, nil
	}
	for i, r := range records {
		score := (recallOverlap(recallTerms(r.Text), words)*1000 + recallOverlap(recordTags[i], tags)*2000) * uint64(r.WeightPermille) / 1000
		if score == 0 {
			continue
		}
		chance := RecallPPM
		if !r.Pinned {
			chance = RecallChancePPM(recallElapsed(nowMS-r.LastUsedMS, q.ForgetfulnessPermille), r.StabilityMS)
		}
		if recallDraw(q.Seed, r.ID) >= chance {
			continue
		}
		out = append(out, RecallHit{ID: r.ID, Text: r.Text, Score: score, ChancePPM: chance})
		// Retain only K; finite input bounds all other temporary work.
		sort.Slice(out, func(i, j int) bool {
			if out[i].Score != out[j].Score {
				return out[i].Score > out[j].Score
			}
			return out[i].ID < out[j].ID
		})
		if len(out) > q.Limit {
			out = out[:q.Limit]
		}
	}
	return out, nil
}

func validRecallID(id string) bool {
	if id == "" || len(id) > MaxRecallIDBytes || !utf8.ValidString(id) {
		return false
	}
	for _, r := range id {
		if unicode.IsControl(r) {
			return false
		}
	}
	return true
}

func recallTagSizes(tags []string) error {
	if len(tags) > MaxRecallTags {
		return fmt.Errorf("recall: tag count exceeded")
	}
	for _, t := range tags {
		if len(t) > MaxRecallTagBytes || !utf8.ValidString(t) {
			return fmt.Errorf("recall: invalid tag size or UTF-8")
		}
	}
	return nil
}

func recallTerms(text string) map[string]struct{} {
	out := make(map[string]struct{})
	for _, t := range strings.FieldsFunc(text, func(r rune) bool {
		return !(r >= 'a' && r <= 'z' || r >= 'A' && r <= 'Z' || r >= '0' && r <= '9')
	}) {
		out[strings.ToLower(t)] = struct{}{}
	}
	return out
}

func recallTagTerms(tags []string) (map[string]struct{}, error) {
	out := make(map[string]struct{})
	for _, tag := range tags {
		for t := range recallTerms(tag) {
			out[t] = struct{}{}
			if len(out) > MaxRecallTags {
				return nil, fmt.Errorf("recall: tag term limit exceeded")
			}
		}
	}
	return out, nil
}

func recallOverlap(a, b map[string]struct{}) uint64 {
	var n uint64
	for t := range a {
		if _, ok := b[t]; ok {
			n++
		}
	}
	return n
}

func recallDraw(seed uint64, id string) uint64 {
	var bytes [8]byte
	binary.LittleEndian.PutUint64(bytes[:], seed)
	h := uint64(0xcbf29ce484222325)
	for _, b := range bytes {
		h = (h ^ uint64(b)) * 0x100000001b3
	}
	for i := 0; i < len(id); i++ {
		h = (h ^ uint64(id[i])) * 0x100000001b3
	}
	return h % RecallPPM
}

func recallElapsed(delta uint64, permille uint32) uint64 {
	var n big.Int
	n.SetUint64(delta)
	n.Mul(&n, new(big.Int).SetUint64(uint64(permille)))
	n.Quo(&n, big.NewInt(1000))
	if !n.IsUint64() {
		return ^uint64(0)
	}
	return n.Uint64()
}
