package surface

// Caller-owned retrieval influence. This file has no record reader, provider,
// clock, persistence, or authority lookup. IDs/revisions must already be authorized.
import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"math/bits"
	"sort"
	"strconv"
	"unicode"
	"unicode/utf8"
)

const (
	InfluenceVersion                 = 1
	InfluencePPM              int64  = 1_000_000
	InfluencePrior            int64  = 4
	InfluenceMaxIDBytes              = 128
	InfluenceMaxCandidates           = 8
	InfluenceMaxRecords              = 2048
	InfluenceMaxEpisodes             = 256
	InfluenceMaxOutcomes      uint32 = 1_000_000
	InfluenceMaxSnapshotBytes        = 1024 * 1024
)

var (
	ErrInfluenceInvalid          = errors.New("influence: invalid input or snapshot")
	ErrInfluenceLimit            = errors.New("influence: bound exceeded")
	ErrInfluenceEpisodeOrder     = errors.New("influence: episode must increase")
	ErrInfluenceUnknownEpisode   = errors.New("influence: unknown episode")
	ErrInfluenceEvicted          = errors.New("influence: evicted episode")
	ErrInfluenceNotServed        = errors.New("influence: record not served")
	ErrInfluenceRevisionMismatch = errors.New("influence: served revision mismatch")
	ErrInfluenceStale            = errors.New("influence: stale revision")
	ErrInfluenceScoreRange       = errors.New("influence: score outside signed permille")
	ErrInfluenceConflict         = errors.New("influence: conflicting outcome")
)

// InfluenceCandidate is an exact identity, not record content or a grant.
type InfluenceCandidate struct {
	ID       string
	Revision uint64
}

// InfluenceRanked identifies the same supplied candidate with a fixed-point weight.
// Callers join it to their own immutable text/provenance; nothing is fetched.
type InfluenceRanked struct {
	ID        string
	Revision  uint64
	WeightPPM int64
}
type InfluenceFeedback uint8

const (
	InfluenceApplied InfluenceFeedback = iota
	InfluenceDuplicate
)

type influenceTally struct {
	Revision uint64 `json:"revision"`
	Count    uint32 `json:"count"`
	Sum      int64  `json:"sum_permille"`
}
type influenceEpisode struct {
	Served   map[string]uint64 `json:"served"`
	Outcomes map[string]int32  `json:"outcomes"`
}
type influenceSnapshot struct {
	Version  uint32                      `json:"version"`
	Last     uint64                      `json:"last_episode"`
	Evicted  uint64                      `json:"evicted_through"`
	Records  map[string]influenceTally   `json:"records"`
	Episodes map[uint64]influenceEpisode `json:"episodes"`
}

// InfluenceLedger is local, opt-in, and not safe for concurrent mutation. Its zero
// value is empty. Copying a ledger value is safe: mutations replace private state.
// Restore only with DecodeInfluenceLedger; generic JSON cannot populate its state.
type InfluenceLedger struct{ state *influenceSnapshot }

func NewInfluenceLedger() *InfluenceLedger { return &InfluenceLedger{} }
func (l *InfluenceLedger) snapshot() influenceSnapshot {
	if l.state == nil {
		return influenceSnapshot{Version: InfluenceVersion, Records: map[string]influenceTally{}, Episodes: map[uint64]influenceEpisode{}}
	}
	return *l.state
}
func (l *InfluenceLedger) LastEpisode() uint64    { return l.snapshot().Last }
func (l *InfluenceLedger) EvictedThrough() uint64 { return l.snapshot().Evicted }
func (l *InfluenceLedger) TrackedRecords() int    { return len(l.snapshot().Records) }
func (l *InfluenceLedger) RetainedEpisodes() int  { return len(l.snapshot().Episodes) }
func influenceID(id string) bool {
	if len(id) == 0 || len(id) > InfluenceMaxIDBytes || !utf8.ValidString(id) {
		return false
	}
	for _, r := range id {
		if unicode.IsControl(r) {
			return false
		}
	}
	return true
}
func influenceWeight(t influenceTally) int64 { return t.Sum * 1000 / (int64(t.Count) + InfluencePrior) }
func (l *InfluenceLedger) WeightPPM(id string, revision uint64) int64 {
	if !influenceID(id) {
		return 0
	}
	if t, ok := l.snapshot().Records[id]; ok && t.Revision == revision {
		return influenceWeight(t)
	}
	return 0
}

// InfluenceBoostedScore scales relevance into [0.5, 1.5] of base, saturating
// uint64, with reference integer truncation (including odd negative weights).
func InfluenceBoostedScore(base uint64, weightPPM int64) uint64 {
	if weightPPM < -InfluencePPM {
		weightPPM = -InfluencePPM
	}
	if weightPPM > InfluencePPM {
		weightPPM = InfluencePPM
	}
	factor := uint64(InfluencePPM + weightPPM/2)
	hi, lo := bits.Mul64(base, factor)
	if hi >= uint64(InfluencePPM) {
		return ^uint64(0)
	}
	q, _ := bits.Div64(hi, lo, uint64(InfluencePPM))
	return q
}

// Rank reorders only supplied candidates, weight descending then UTF-8 ID
// ascending. Empty input is valid; duplicate IDs (even distinct revisions) refuse.
func (l *InfluenceLedger) Rank(candidates []InfluenceCandidate) ([]InfluenceRanked, error) {
	if len(candidates) > InfluenceMaxCandidates {
		return nil, ErrInfluenceLimit
	}
	seen := map[string]bool{}
	for _, c := range candidates {
		if !influenceID(c.ID) || c.Revision == 0 || seen[c.ID] {
			return nil, ErrInfluenceInvalid
		}
		seen[c.ID] = true
	}
	out := make([]InfluenceRanked, 0, len(candidates))
	for _, c := range candidates {
		out = append(out, InfluenceRanked{c.ID, c.Revision, l.WeightPPM(c.ID, c.Revision)})
	}
	sort.Slice(out, func(i, j int) bool {
		if out[i].WeightPPM != out[j].WeightPPM {
			return out[i].WeightPPM > out[j].WeightPPM
		}
		return out[i].ID < out[j].ID
	})
	return out, nil
}
func influenceClone(s influenceSnapshot) influenceSnapshot {
	n := s
	n.Records = make(map[string]influenceTally, len(s.Records))
	for k, v := range s.Records {
		n.Records[k] = v
	}
	n.Episodes = make(map[uint64]influenceEpisode, len(s.Episodes))
	for k, v := range s.Episodes {
		e := influenceEpisode{Served: make(map[string]uint64, len(v.Served)), Outcomes: make(map[string]int32, len(v.Outcomes))}
		for id, r := range v.Served {
			e.Served[id] = r
		}
		for id, score := range v.Outcomes {
			e.Outcomes[id] = score
		}
		n.Episodes[k] = e
	}
	return n
}
func (l *InfluenceLedger) accept(n influenceSnapshot) error {
	if _, err := influenceEncode(n); err != nil {
		return err
	}
	l.state = &n
	return nil
}

// Serve ranks and binds the exact candidate set. All refusals are atomic,
// including revision reset, pruning, eviction, and snapshot-byte admission.
func (l *InfluenceLedger) Serve(episode uint64, candidates []InfluenceCandidate) ([]InfluenceRanked, error) {
	if len(candidates) == 0 {
		return nil, ErrInfluenceInvalid
	}
	s := l.snapshot()
	if episode == 0 || episode <= s.Last {
		return nil, ErrInfluenceEpisodeOrder
	}
	ranked, err := l.Rank(candidates)
	if err != nil {
		return nil, err
	}
	for _, c := range candidates {
		if t, ok := s.Records[c.ID]; ok && c.Revision < t.Revision {
			return nil, ErrInfluenceStale
		}
	}
	n := influenceClone(s)
	e := influenceEpisode{Served: map[string]uint64{}, Outcomes: map[string]int32{}}
	for _, c := range candidates {
		if t, ok := n.Records[c.ID]; !ok || c.Revision > t.Revision {
			n.Records[c.ID] = influenceTally{Revision: c.Revision}
		}
		e.Served[c.ID] = c.Revision
	}
	n.Episodes[episode] = e
	n.Last = episode
	if len(n.Episodes) > InfluenceMaxEpisodes {
		oldest := episode
		for number := range n.Episodes {
			if number < oldest {
				oldest = number
			}
		}
		delete(n.Episodes, oldest)
		n.Evicted = oldest
	}
	if len(n.Records) > InfluenceMaxRecords {
		referenced := map[string]bool{}
		for _, e := range n.Episodes {
			for id := range e.Served {
				referenced[id] = true
			}
		}
		for id, t := range n.Records {
			if t.Count == 0 && !referenced[id] {
				delete(n.Records, id)
			}
		}
	}
	if len(n.Records) > InfluenceMaxRecords {
		return nil, ErrInfluenceLimit
	}
	if err := l.accept(n); err != nil {
		return nil, err
	}
	return ranked, nil
}

// RecordOutcome accepts signed permille [-1000,1000] for an exact served pair.
// Same score is idempotent, a different score conflicts. Already applied feedback
// remains duplicate even after a revision transition; unscored old feedback is stale.
func (l *InfluenceLedger) RecordOutcome(episode uint64, id string, revision uint64, score int32) (InfluenceFeedback, error) {
	if score < -1000 || score > 1000 {
		return InfluenceApplied, ErrInfluenceScoreRange
	}
	if !influenceID(id) {
		return InfluenceApplied, ErrInfluenceInvalid
	}
	s := l.snapshot()
	e, ok := s.Episodes[episode]
	if !ok {
		if episode != 0 && episode <= s.Evicted {
			return InfluenceApplied, ErrInfluenceEvicted
		}
		return InfluenceApplied, ErrInfluenceUnknownEpisode
	}
	r, ok := e.Served[id]
	if !ok {
		return InfluenceApplied, ErrInfluenceNotServed
	}
	if r != revision {
		return InfluenceApplied, ErrInfluenceRevisionMismatch
	}
	if previous, ok := e.Outcomes[id]; ok {
		if previous == score {
			return InfluenceDuplicate, nil
		}
		return InfluenceApplied, ErrInfluenceConflict
	}
	t := s.Records[id]
	if t.Revision != revision {
		return InfluenceApplied, ErrInfluenceStale
	}
	if t.Count >= InfluenceMaxOutcomes {
		return InfluenceApplied, ErrInfluenceLimit
	}
	n := influenceClone(s)
	t.Count++
	t.Sum += int64(score)
	n.Records[id] = t
	n.Episodes[episode].Outcomes[id] = score
	return InfluenceApplied, l.accept(n)
}

// A bounded streaming encoder prevents allocating an oversized output. Field
// order and numeric episode-key order match sdk/memory/src/influence.rs exactly.
type influenceWriter struct {
	bytes.Buffer
	err error
}

func (w *influenceWriter) put(s string) {
	if w.err != nil {
		return
	}
	if len(s) > InfluenceMaxSnapshotBytes-w.Len() {
		w.err = ErrInfluenceLimit
		return
	}
	w.WriteString(s)
}
func (w *influenceWriter) text(s string) { w.put(string(appendJSONString(nil, s))) }
func influenceKeys[V any](m map[string]V) []string {
	keys := make([]string, 0, len(m))
	for k := range m {
		keys = append(keys, k)
	}
	sort.Strings(keys)
	return keys
}
func influenceEncode(s influenceSnapshot) ([]byte, error) {
	w := &influenceWriter{}
	w.put(`{"version":` + strconv.FormatUint(uint64(s.Version), 10) + `,"last_episode":` + strconv.FormatUint(s.Last, 10) + `,"evicted_through":` + strconv.FormatUint(s.Evicted, 10) + `,"records":{`)
	for i, id := range influenceKeys(s.Records) {
		if i > 0 {
			w.put(",")
		}
		w.text(id)
		t := s.Records[id]
		w.put(`:{"revision":` + strconv.FormatUint(t.Revision, 10) + `,"count":` + strconv.FormatUint(uint64(t.Count), 10) + `,"sum_permille":` + strconv.FormatInt(t.Sum, 10) + `}`)
	}
	w.put(`},"episodes":{`)
	numbers := make([]uint64, 0, len(s.Episodes))
	for k := range s.Episodes {
		numbers = append(numbers, k)
	}
	sort.Slice(numbers, func(i, j int) bool { return numbers[i] < numbers[j] })
	for i, number := range numbers {
		if i > 0 {
			w.put(",")
		}
		w.text(strconv.FormatUint(number, 10))
		w.put(`:{"served":{`)
		e := s.Episodes[number]
		for j, id := range influenceKeys(e.Served) {
			if j > 0 {
				w.put(",")
			}
			w.text(id)
			w.put(":" + strconv.FormatUint(e.Served[id], 10))
		}
		w.put(`},"outcomes":{`)
		for j, id := range influenceKeys(e.Outcomes) {
			if j > 0 {
				w.put(",")
			}
			w.text(id)
			w.put(":" + strconv.FormatInt(int64(e.Outcomes[id]), 10))
		}
		w.put(`}}`)
	}
	w.put(`}}`)
	if w.err != nil {
		return nil, w.err
	}
	return w.Bytes(), nil
}
func (l *InfluenceLedger) Encode() ([]byte, error) { return influenceEncode(l.snapshot()) }

// Digest is FNV-1a for replay equality, not a security hash or authority proof.
func (l *InfluenceLedger) Digest() (uint64, error) {
	b, err := l.Encode()
	if err != nil {
		return 0, err
	}
	h := uint64(0xcbf29ce484222325)
	for _, v := range b {
		h = (h ^ uint64(v)) * 0x100000001b3
	}
	return h, nil
}

// DecodeInfluenceLedger validates bounded state before acceptance and requires
// byte-for-byte canonical JSON. Unknown/missing/duplicate fields, null maps,
// alternative escapes/key order/numbers, trailing bytes and whitespace refuse.
func DecodeInfluenceLedger(data []byte) (*InfluenceLedger, error) {
	if len(data) > InfluenceMaxSnapshotBytes {
		return nil, ErrInfluenceLimit
	}
	if !utf8.Valid(data) {
		return nil, ErrInfluenceInvalid
	}
	var s influenceSnapshot
	d := json.NewDecoder(bytes.NewReader(data))
	d.DisallowUnknownFields()
	if err := d.Decode(&s); err != nil {
		return nil, fmt.Errorf("%w: snapshot", ErrInfluenceInvalid)
	}
	if err := influenceValidate(s); err != nil {
		return nil, err
	}
	canonical, err := influenceEncode(s)
	if err != nil {
		return nil, err
	}
	if !bytes.Equal(data, canonical) {
		return nil, ErrInfluenceInvalid
	}
	return &InfluenceLedger{state: &s}, nil
}
func influenceValidate(s influenceSnapshot) error {
	if s.Version != InfluenceVersion || s.Evicted > s.Last {
		return ErrInfluenceInvalid
	}
	if len(s.Records) > InfluenceMaxRecords || len(s.Episodes) > InfluenceMaxEpisodes {
		return ErrInfluenceLimit
	}
	for id, t := range s.Records {
		if !influenceID(id) || t.Revision == 0 || t.Count > InfluenceMaxOutcomes {
			return ErrInfluenceInvalid
		}
		bound := int64(t.Count) * 1000
		if t.Sum < -bound || t.Sum > bound {
			return ErrInfluenceInvalid
		}
	}
	retained := map[string]influenceTally{}
	for number, e := range s.Episodes {
		if number == 0 || number <= s.Evicted || number > s.Last || len(e.Served) == 0 || len(e.Served) > InfluenceMaxCandidates || len(e.Outcomes) > len(e.Served) {
			return ErrInfluenceInvalid
		}
		for id, r := range e.Served {
			t, ok := s.Records[id]
			if !ok || r == 0 || r > t.Revision {
				return ErrInfluenceInvalid
			}
		}
		for id, score := range e.Outcomes {
			r, ok := e.Served[id]
			if !ok || score < -1000 || score > 1000 {
				return ErrInfluenceInvalid
			}
			if s.Records[id].Revision == r {
				t := retained[id]
				t.Count++
				t.Sum += int64(score)
				retained[id] = t
			}
		}
	}
	for id, t := range s.Records {
		r := retained[id]
		if t.Count < r.Count {
			return ErrInfluenceInvalid
		}
		residual := t.Count - r.Count
		sum := t.Sum - r.Sum
		bound := int64(residual) * 1000
		if uint64(residual) > s.Evicted || sum < -bound || sum > bound {
			return ErrInfluenceInvalid
		}
	}
	return nil
}
