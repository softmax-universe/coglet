// coglet-influence replays caller-exported identities through the Go ledger.
package main

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"strconv"
	"unicode/utf8"

	surface "github.com/softmax-universe/coglet/sdk/surface-go"
)

const (
	maxBytes   = 1 << 20
	maxRecords = 4096
	maxDepth   = 4 // records -> record -> candidates -> candidate
)

type candidate struct {
	ID       string  `json:"id"`
	Revision uint64  `json:"revision"`
	Text     *string `json:"text,omitempty"`
}
type record struct {
	Op         string      `json:"op"`
	Episode    *uint64     `json:"episode,omitempty"`
	ID         *string     `json:"id,omitempty"`
	Revision   *uint64     `json:"revision,omitempty"`
	Score      *int32      `json:"score_permille,omitempty"`
	Candidates []candidate `json:"candidates,omitempty"`
}
type ranked struct {
	ID        string  `json:"id"`
	Revision  uint64  `json:"revision"`
	WeightPPM int64   `json:"weight_ppm"`
	Text      *string `json:"text,omitempty"`
}
type result struct {
	Index   int      `json:"index"`
	Record  record   `json:"record"`
	Status  string   `json:"status"`
	Refusal string   `json:"refusal,omitempty"`
	Ranking []ranked `json:"ranking,omitempty"`
}
type report struct {
	Results        []result `json:"results"`
	LastEpisode    uint64   `json:"last_episode"`
	EvictedThrough uint64   `json:"evicted_through"`
	Digest         uint64   `json:"digest"`
}

// Preflight uses no input-proportional auxiliary storage. It bounds nesting,
// operations and candidate objects before JSON token/schema allocations. JSON
// syntax is checked separately; quoted braces and escaped quotes are not counted.
func preflight(b []byte) error {
	depth, records, objects := 0, 0, 0
	quoted, escaped := false, false
	for _, c := range b {
		if quoted {
			if escaped {
				escaped = false
			} else if c == '\\' {
				escaped = true
			} else if c == '"' {
				quoted = false
			}
			continue
		}
		if c == '"' {
			quoted = true
			continue
		}
		switch c {
		case '[', '{':
			if depth == 1 {
				records++
			}
			if c == '{' {
				objects++
			}
			depth++
			if depth > maxDepth || records > maxRecords || objects > maxRecords*(surface.InfluenceMaxCandidates+1) {
				return errors.New("input structural bound exceeded")
			}
		case ']', '}':
			depth--
			if depth < 0 {
				return errors.New("invalid JSON structure")
			}
		}
	}
	return nil
}

// Check duplicate decoded keys (including escaped aliases), nulls and candidate
// array sizes before allocating the typed replay. Maps live for at most 4 levels.
func checkValue(d *json.Decoder, depth int) error {
	t, err := d.Token()
	if err != nil {
		return err
	}
	if t == nil {
		return errors.New("null is not allowed")
	}
	delim, ok := t.(json.Delim)
	if !ok {
		return nil
	}
	switch delim {
	case '{':
		seen := map[string]bool{}
		for d.More() {
			key, err := d.Token()
			if err != nil {
				return err
			}
			s, ok := key.(string)
			if !ok || seen[s] {
				return errors.New("duplicate or invalid object key")
			}
			allowed := false
			if depth == 1 {
				switch s {
				case "op", "episode", "id", "revision", "score_permille", "candidates":
					allowed = true
				}
			} else if depth == 3 {
				switch s {
				case "id", "revision", "text":
					allowed = true
				}
			}
			if !allowed {
				return errors.New("unknown field or invalid object position")
			}
			seen[s] = true
			if err := checkValue(d, depth+1); err != nil {
				return err
			}
		}
		if depth == 3 && (!seen["id"] || !seen["revision"]) {
			return errors.New("missing candidate identity")
		}
	case '[':
		n := 0
		for d.More() {
			n++
			limit := maxRecords
			if depth != 0 {
				limit = surface.InfluenceMaxCandidates
			}
			if n > limit {
				return errors.New("array bound exceeded")
			}
			if err := checkValue(d, depth+1); err != nil {
				return err
			}
		}
	default:
		return errors.New("unexpected delimiter")
	}
	_, err = d.Token()
	return err
}

// encoding/json replaces lone UTF-16 surrogates with U+FFFD. Refuse them
// before decoding so distinct caller identities can never collapse together.
func checkSurrogates(b []byte) error {
	for i := 0; i < len(b); i++ {
		if b[i] != '\\' {
			continue
		}
		i++
		if i >= len(b) || b[i] != 'u' {
			continue
		}
		if i+4 >= len(b) {
			return errors.New("invalid Unicode escape")
		}
		u, err := strconv.ParseUint(string(b[i+1:i+5]), 16, 16)
		if err != nil {
			return errors.New("invalid Unicode escape")
		}
		i += 4
		if u >= 0xdc00 && u <= 0xdfff {
			return errors.New("unpaired Unicode surrogate")
		}
		if u < 0xd800 || u > 0xdbff {
			continue
		}
		if i+6 >= len(b) || b[i+1] != '\\' || b[i+2] != 'u' {
			return errors.New("unpaired Unicode surrogate")
		}
		low, err := strconv.ParseUint(string(b[i+3:i+7]), 16, 16)
		if err != nil || low < 0xdc00 || low > 0xdfff {
			return errors.New("unpaired Unicode surrogate")
		}
		i += 6
	}
	return nil
}

func parse(in io.Reader) ([]record, error) {
	b, err := io.ReadAll(io.LimitReader(in, maxBytes+1))
	if err != nil {
		return nil, err
	}
	if len(b) > maxBytes {
		return nil, errors.New("input byte bound exceeded")
	}
	if !utf8.Valid(b) {
		return nil, errors.New("input is not UTF-8")
	}
	if err := preflight(b); err != nil {
		return nil, err
	}
	if err := checkSurrogates(b); err != nil {
		return nil, err
	}
	d := json.NewDecoder(bytes.NewReader(b))
	d.UseNumber()
	if err := checkValue(d, 0); err != nil {
		return nil, err
	}
	if _, err := d.Token(); err != io.EOF {
		return nil, errors.New("trailing data")
	}
	d = json.NewDecoder(bytes.NewReader(b))
	d.DisallowUnknownFields()
	var records []record
	if err := d.Decode(&records); err != nil {
		return nil, err
	}
	if records == nil {
		return nil, errors.New("expected record array")
	}
	for i, r := range records {
		valid := false
		switch r.Op {
		case "serve":
			valid = r.Episode != nil && r.Candidates != nil && r.ID == nil && r.Revision == nil && r.Score == nil
		case "outcome":
			valid = r.Episode != nil && r.ID != nil && r.Revision != nil && r.Score != nil && r.Candidates == nil
		case "rank":
			valid = r.Candidates != nil && r.Episode == nil && r.ID == nil && r.Revision == nil && r.Score == nil
		}
		if !valid {
			return nil, fmt.Errorf("record %d: invalid operation fields", i)
		}
		if len(r.Candidates) > surface.InfluenceMaxCandidates {
			return nil, fmt.Errorf("record %d: candidate bound exceeded", i)
		}
	}
	return records, nil
}

func replay(records []record) (report, error) {
	ledger := surface.NewInfluenceLedger()
	out := report{Results: make([]result, 0, len(records))}
	for i, r := range records {
		res := result{Index: i, Record: r, Status: "ok"}
		candidates := make([]surface.InfluenceCandidate, 0, len(r.Candidates))
		texts := map[string]*string{}
		for _, c := range r.Candidates {
			candidates = append(candidates, surface.InfluenceCandidate{ID: c.ID, Revision: c.Revision})
			texts[c.ID] = c.Text
		}
		var ranks []surface.InfluenceRanked
		var err error
		switch r.Op {
		case "serve":
			ranks, err = ledger.Serve(*r.Episode, candidates)
		case "rank":
			ranks, err = ledger.Rank(candidates)
		case "outcome":
			var feedback surface.InfluenceFeedback
			feedback, err = ledger.RecordOutcome(*r.Episode, *r.ID, *r.Revision, *r.Score)
			if err == nil {
				res.Status = "applied"
				if feedback == surface.InfluenceDuplicate {
					res.Status = "duplicate"
				}
			}
		}
		if err != nil {
			res.Status = "refused"
			res.Refusal = err.Error()
		}
		for _, c := range ranks {
			res.Ranking = append(res.Ranking, ranked{c.ID, c.Revision, c.WeightPPM, texts[c.ID]})
		}
		out.Results = append(out.Results, res)
	}
	out.LastEpisode = ledger.LastEpisode()
	out.EvictedThrough = ledger.EvictedThrough()
	var err error
	out.Digest, err = ledger.Digest()
	return out, err
}

func run(in io.Reader, out io.Writer) error {
	records, err := parse(in)
	if err != nil {
		return err
	}
	report, err := replay(records)
	if err != nil {
		return err
	}
	// Marshal only after complete validation/replay: malformed input never emits
	// even a prefix of a successful report. Output is bounded by the input caps.
	b, err := json.Marshal(report)
	if err != nil {
		return err
	}
	b = append(b, '\n')
	_, err = out.Write(b)
	return err
}
func main() {
	if len(os.Args) != 1 {
		fmt.Fprintln(os.Stderr, "usage: coglet-influence < records.json")
		os.Exit(2)
	}
	if err := run(os.Stdin, os.Stdout); err != nil {
		fmt.Fprintln(os.Stderr, "coglet-influence:", err)
		os.Exit(1)
	}
}
