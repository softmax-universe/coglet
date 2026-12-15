package surface

import (
	"bytes"
	"encoding/json"
	"fmt"
	"io"
	"reflect"
	"sort"
	"strconv"
	"unicode/utf8"
)

// Fixed inclusive local bounds; these are not Surface wire limits.
const (
	BeliefMaxRecords       = 256
	BeliefMaxEdges         = 512
	BeliefMaxIDBytes       = 128
	BeliefMaxPayloadBytes  = 4096
	BeliefMaxResultBytes   = 1024
	BeliefMaxResults       = 4096
	BeliefMaxSnapshotBytes = 1 << 20
)

// BeliefVerification names a caller-implemented check. The SDK only compares bytes.
type BeliefVerification struct {
	Check    string `json:"check"`
	Expected string `json:"expected"`
}

// BeliefObservation is immutable once appended; attribution is not authentication.
type BeliefObservation struct {
	ID         string              `json:"id"`
	Entity     string              `json:"entity"`
	Predicate  string              `json:"predicate"`
	Value      string              `json:"value"`
	Source     string              `json:"source"`
	ObservedAt uint64              `json:"observed_at"`
	Verified   *BeliefVerification `json:"verified"`
}

type BeliefRelation string

const (
	BeliefSupersedes BeliefRelation = "Supersedes"
	BeliefRefutes    BeliefRelation = "Refutes"
	BeliefConflicts  BeliefRelation = "Conflicts"
)

type BeliefEdge struct {
	From        string         `json:"from"`
	To          string         `json:"to"`
	Relation    BeliefRelation `json:"relation"`
	EffectiveAt uint64         `json:"effective_at"`
}

type BeliefCashOut struct {
	Claim  string `json:"claim"`
	Check  string `json:"check"`
	Result string `json:"result"`
}

// BeliefBatch must mutate the graph. CashOut evaluates the entire proposed history.
type BeliefBatch struct {
	Observations []BeliefObservation `json:"observations"`
	Edges        []BeliefEdge        `json:"edges"`
	CashOut      []BeliefCashOut     `json:"cash_out"`
}

type BeliefErrorKind string

const (
	BeliefLimit           BeliefErrorKind = "Limit"
	BeliefInvalid         BeliefErrorKind = "Invalid"
	BeliefDuplicate       BeliefErrorKind = "Duplicate"
	BeliefMissingEndpoint BeliefErrorKind = "MissingEndpoint"
	BeliefCycle           BeliefErrorKind = "Cycle"
	BeliefCashOutRequired BeliefErrorKind = "CashOutRequired"
	BeliefCashOutFailed   BeliefErrorKind = "CashOutFailed"
	BeliefSnapshotError   BeliefErrorKind = "Snapshot"
)

// BeliefError carries a typed refusal and optional claim/detail.
type BeliefError struct {
	Kind   BeliefErrorKind
	Detail string
}

func (e *BeliefError) Error() string                     { return string(e.Kind) + ": " + e.Detail }
func beliefError(k BeliefErrorKind, detail string) error { return &BeliefError{k, detail} }

type BeliefAbstention string

const (
	BeliefIdentityRequired BeliefAbstention = "IdentityRequired"
	BeliefNoEvidence       BeliefAbstention = "NoEvidence"
	BeliefConflict         BeliefAbstention = "Conflict"
)

// BeliefResolution contains either owned agreeing observations or typed abstention.
// Conflict Candidates include all active IDs for the requested key, sorted by bytes.
type BeliefResolution struct {
	Observations []BeliefObservation
	Abstain      BeliefAbstention
	Candidates   []string
}

type BeliefDensity struct{ Conflicting, Active int }

func (d BeliefDensity) Per100() float64 {
	if d.Active == 0 {
		return 0
	}
	return 100 * float64(d.Conflicting) / float64(d.Active)
}

// BeliefLedger is an opt-in caller-owned local utility, unrelated to operation Ledger.
// Its zero value is ready to use. Append replaces state, never mutates shared slices;
// value copies are independent. Inputs must not be concurrently mutated, and callers
// must synchronize concurrent access to a ledger. No I/O, callbacks or truth inference.
type BeliefLedger struct {
	batches      []BeliefBatch
	observations []BeliefObservation
	edges        []BeliefEdge
	results      int
}

func beliefCloneObservations(in []BeliefObservation) []BeliefObservation {
	out := append([]BeliefObservation{}, in...)
	for i := range out {
		if out[i].Verified != nil {
			v := *out[i].Verified
			out[i].Verified = &v
		}
	}
	return out
}
func beliefCloneBatch(b BeliefBatch) BeliefBatch {
	return BeliefBatch{beliefCloneObservations(b.Observations), append([]BeliefEdge{}, b.Edges...), append([]BeliefCashOut{}, b.CashOut...)}
}
func (l BeliefLedger) Observations() []BeliefObservation {
	return beliefCloneObservations(l.observations)
}
func (l BeliefLedger) Edges() []BeliefEdge { return append([]BeliefEdge{}, l.edges...) }
func beliefBounded(s string, max int) bool { return len(s) > 0 && len(s) <= max && utf8.ValidString(s) }

// Append validates atomically. New verified claims always need a passing result;
// old unretired claims need one unless explicitly retired in the proposed history.
func (l *BeliefLedger) Append(batch BeliefBatch) error {
	if len(batch.Observations) == 0 && len(batch.Edges) == 0 {
		return beliefError(BeliefInvalid, "empty mutation")
	}
	if len(batch.Observations) > BeliefMaxRecords-len(l.observations) || len(batch.Edges) > BeliefMaxEdges-len(l.edges) || len(batch.CashOut) > BeliefMaxResults-l.results {
		return beliefError(BeliefLimit, "count")
	}
	batch = beliefCloneBatch(batch)
	next := BeliefLedger{
		batches:      append(append([]BeliefBatch{}, l.batches...), batch),
		observations: append(l.Observations(), batch.Observations...),
		edges:        append(l.Edges(), batch.Edges...),
		results:      l.results + len(batch.CashOut),
	}
	if err := next.validateGraph(); err != nil {
		return err
	}
	claims := make(map[string]BeliefObservation)
	for _, c := range next.observations {
		claims[c.ID] = c
	}
	results := make(map[string]BeliefCashOut)
	for _, r := range batch.CashOut {
		if !beliefBounded(r.Claim, BeliefMaxIDBytes) || !beliefBounded(r.Check, BeliefMaxIDBytes) || !beliefBounded(r.Result, BeliefMaxResultBytes) {
			return beliefError(BeliefInvalid, "cash-out")
		}
		if _, ok := results[r.Claim]; ok {
			return beliefError(BeliefDuplicate, "cash-out")
		}
		results[r.Claim] = r
		c, ok := claims[r.Claim]
		if !ok {
			return beliefError(BeliefInvalid, "cash-out claim")
		}
		if c.Verified == nil || c.Verified.Check != r.Check {
			return beliefError(BeliefInvalid, "cash-out check")
		}
	}
	for i, c := range next.observations {
		if c.Verified == nil {
			continue
		}
		if i >= len(l.observations) || (!l.retired(c.ID, ^uint64(0)) && !next.retired(c.ID, ^uint64(0))) {
			r, ok := results[c.ID]
			if !ok {
				return beliefError(BeliefCashOutRequired, c.ID)
			}
			if r.Result != c.Verified.Expected {
				return beliefError(BeliefCashOutFailed, c.ID)
			}
		}
	}
	if _, err := next.Snapshot(); err != nil {
		return err
	}
	*l = next
	return nil
}

func (l BeliefLedger) validateGraph() error {
	claims := make(map[string]BeliefObservation)
	for _, c := range l.observations {
		for _, s := range []string{c.ID, c.Entity, c.Predicate, c.Source} {
			if !beliefBounded(s, BeliefMaxIDBytes) {
				return beliefError(BeliefInvalid, "observation")
			}
		}
		if !beliefBounded(c.Value, BeliefMaxPayloadBytes) {
			return beliefError(BeliefInvalid, "observation")
		}
		if c.Verified != nil && (!beliefBounded(c.Verified.Check, BeliefMaxIDBytes) || !beliefBounded(c.Verified.Expected, BeliefMaxResultBytes)) {
			return beliefError(BeliefInvalid, "verification")
		}
		if _, ok := claims[c.ID]; ok {
			return beliefError(BeliefDuplicate, "observation")
		}
		claims[c.ID] = c
	}
	type pair struct {
		from, to string
		relation BeliefRelation
	}
	seen := make(map[pair]bool)
	degrees := make(map[string]int)
	children := make(map[string][]string)
	for id := range claims {
		degrees[id] = 0
	}
	for _, e := range l.edges {
		a, aok := claims[e.From]
		b, bok := claims[e.To]
		if !aok || !bok {
			return beliefError(BeliefMissingEndpoint, "edge")
		}
		if e.Relation != BeliefSupersedes && e.Relation != BeliefRefutes && e.Relation != BeliefConflicts {
			return beliefError(BeliefInvalid, "relation")
		}
		if a.ID == b.ID || a.Entity != b.Entity || a.Predicate != b.Predicate || e.EffectiveAt < a.ObservedAt || e.EffectiveAt < b.ObservedAt {
			return beliefError(BeliefInvalid, "edge scope/time")
		}
		p := pair{e.From, e.To, e.Relation}
		if e.Relation == BeliefConflicts && p.from > p.to {
			p.from, p.to = p.to, p.from
		}
		if seen[p] {
			return beliefError(BeliefDuplicate, "edge")
		}
		seen[p] = true
		if e.Relation != BeliefConflicts {
			degrees[e.To]++
			children[e.From] = append(children[e.From], e.To)
		}
	}
	ready := []string{}
	for id, n := range degrees {
		if n == 0 {
			ready = append(ready, id)
		}
	}
	visited := 0
	for len(ready) > 0 {
		id := ready[len(ready)-1]
		ready = ready[:len(ready)-1]
		visited++
		for _, child := range children[id] {
			degrees[child]--
			if degrees[child] == 0 {
				ready = append(ready, child)
			}
		}
	}
	if visited != len(claims) {
		return beliefError(BeliefCycle, "retirement")
	}
	return nil
}
func (l BeliefLedger) retired(id string, at uint64) bool {
	for _, e := range l.edges {
		if e.To == id && e.EffectiveAt <= at && e.Relation != BeliefConflicts {
			return true
		}
	}
	return false
}
func (l BeliefLedger) active(at uint64) []BeliefObservation {
	active := []BeliefObservation{}
	for _, c := range l.observations {
		if c.ObservedAt <= at && !l.retired(c.ID, at) {
			active = append(active, c)
		}
	}
	sort.Slice(active, func(i, j int) bool { return active[i].ID < active[j].ID })
	return active
}
func (l BeliefLedger) conflicting(a, b BeliefObservation, at uint64) bool {
	if a.Entity != b.Entity || a.Predicate != b.Predicate {
		return false
	}
	if a.Value != b.Value {
		return true
	}
	for _, e := range l.edges {
		if e.Relation == BeliefConflicts && e.EffectiveAt <= at && ((e.From == a.ID && e.To == b.ID) || (e.From == b.ID && e.To == a.ID)) {
			return true
		}
	}
	return false
}

// Resolve uses exact UTF-8 identity, never aliases or timestamp winner selection.
// An empty identity explicitly requests IdentityRequired abstention.
func (l BeliefLedger) Resolve(entity, predicate string, at uint64) BeliefResolution {
	if entity == "" {
		return BeliefResolution{Abstain: BeliefIdentityRequired}
	}
	active := []BeliefObservation{}
	for _, c := range l.active(at) {
		if c.Entity == entity && c.Predicate == predicate {
			active = append(active, c)
		}
	}
	if len(active) == 0 {
		return BeliefResolution{Abstain: BeliefNoEvidence}
	}
	for i, a := range active {
		for _, b := range active[i+1:] {
			if l.conflicting(a, b, at) {
				ids := make([]string, len(active))
				for j, c := range active {
					ids[j] = c.ID
				}
				return BeliefResolution{Abstain: BeliefConflict, Candidates: ids}
			}
		}
	}
	return BeliefResolution{Observations: beliefCloneObservations(active)}
}
func (l BeliefLedger) ContradictionDensity(at uint64) BeliefDensity {
	active := l.active(at)
	conflicts := make(map[string]bool)
	for i, a := range active {
		for _, b := range active[i+1:] {
			if l.conflicting(a, b, at) {
				conflicts[a.ID] = true
				conflicts[b.ID] = true
			}
		}
	}
	return BeliefDensity{len(conflicts), len(active)}
}

type beliefSnapshot struct {
	Version uint32        `json:"version"`
	Batches []BeliefBatch `json:"batches"`
}

// Snapshot emits deterministic version-1 plaintext JSON. Persistence/privacy are
// caller responsibilities. No authentication, export, schema migration or I/O.
func (l BeliefLedger) Snapshot() ([]byte, error) {
	batches := l.batches
	if batches == nil {
		batches = []BeliefBatch{}
	}
	var buf bytes.Buffer
	enc := json.NewEncoder(&buf)
	enc.SetEscapeHTML(false)
	if err := enc.Encode(beliefSnapshot{1, batches}); err != nil {
		return nil, beliefError(BeliefSnapshotError, "encode")
	}
	out := bytes.TrimSuffix(buf.Bytes(), []byte{'\n'})
	if len(out) > BeliefMaxSnapshotBytes {
		return nil, beliefError(BeliefLimit, "snapshot bytes")
	}
	return out, nil
}

// ReloadBeliefLedger bounds before decoding and replays every batch. No partial
// state is returned. Unknown, duplicate, missing or mistyped JSON fields refuse.
func ReloadBeliefLedger(data []byte) (BeliefLedger, error) {
	fail := func() (BeliefLedger, error) { return BeliefLedger{}, beliefError(BeliefSnapshotError, "decode") }
	if len(data) > BeliefMaxSnapshotBytes {
		return BeliefLedger{}, beliefError(BeliefLimit, "snapshot bytes")
	}
	// Go's JSON decoder replaces invalid Unicode; reject instead of aliasing IDs.
	if !utf8.Valid(data) || !beliefUnicode(data) {
		return fail()
	}
	d := json.NewDecoder(bytes.NewReader(data))
	d.UseNumber()
	if err := beliefJSONShape(d, reflect.TypeOf(beliefSnapshot{}), 0); err != nil {
		return fail()
	}
	if _, err := d.Token(); err != io.EOF {
		return fail()
	}
	var s beliefSnapshot
	if err := json.Unmarshal(data, &s); err != nil || s.Version != 1 || len(s.Batches) > BeliefMaxRecords+BeliefMaxEdges {
		return fail()
	}
	var l BeliefLedger
	for _, b := range s.Batches {
		if err := l.Append(b); err != nil {
			return BeliefLedger{}, err
		}
	}
	return l, nil
}

// Reject unpaired escaped surrogates; the standard decoder silently replaces them.
// Overall input is already bounded. JSON syntax is checked separately below.
func beliefUnicode(data []byte) bool {
	for i := 0; i < len(data); i++ {
		if data[i] != '\\' {
			continue
		}
		i++
		if i >= len(data) {
			return false
		}
		if data[i] != 'u' {
			continue
		}
		if i+4 >= len(data) {
			return false
		}
		u, err := strconv.ParseUint(string(data[i+1:i+5]), 16, 16)
		if err != nil {
			return false
		}
		i += 4
		if u >= 0xD800 && u <= 0xDBFF {
			if i+6 >= len(data) || data[i+1] != '\\' || data[i+2] != 'u' {
				return false
			}
			low, err := strconv.ParseUint(string(data[i+3:i+7]), 16, 16)
			if err != nil || low < 0xDC00 || low > 0xDFFF {
				return false
			}
			i += 6
		} else if u >= 0xDC00 && u <= 0xDFFF {
			return false
		}
	}
	return true
}

// Strict structural decoder: encoding/json alone accepts case-folded keys,
// duplicates, omitted fields and null integers, all unsuitable for exact replay.
func beliefJSONShape(d *json.Decoder, t reflect.Type, depth int) error {
	bad := fmt.Errorf("snapshot shape")
	if depth > 8 {
		return bad
	}
	token, err := d.Token()
	if err != nil {
		return err
	}
	if t.Kind() == reflect.Pointer {
		if token == nil {
			return nil
		}
		t = t.Elem()
	}
	switch t.Kind() {
	case reflect.Struct:
		if token != json.Delim('{') {
			return bad
		}
		fields := make(map[string]reflect.Type)
		for i := 0; i < t.NumField(); i++ {
			f := t.Field(i)
			fields[f.Tag.Get("json")] = f.Type
		}
		for d.More() {
			k, err := d.Token()
			if err != nil {
				return err
			}
			key, ok := k.(string)
			if !ok {
				return bad
			}
			ft, ok := fields[key]
			if !ok {
				return bad
			}
			delete(fields, key)
			if err := beliefJSONShape(d, ft, depth+1); err != nil {
				return err
			}
		}
		if len(fields) != 0 {
			return bad
		}
		end, err := d.Token()
		if err != nil || end != json.Delim('}') {
			return bad
		}
	case reflect.Slice:
		if token != json.Delim('[') {
			return bad
		}
		for d.More() {
			if err := beliefJSONShape(d, t.Elem(), depth+1); err != nil {
				return err
			}
		}
		end, err := d.Token()
		if err != nil || end != json.Delim(']') {
			return bad
		}
	case reflect.String:
		if _, ok := token.(string); !ok {
			return bad
		}
	case reflect.Uint32, reflect.Uint64:
		if _, ok := token.(json.Number); !ok {
			return bad
		}
	default:
		return bad
	}
	return nil
}
