// coglet-belief-audit reads explicit local recordings; it never executes checks.
package main

import (
	"bytes"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"io"
	"os"
	"strconv"
	"unicode/utf8"

	surface "github.com/softmax-universe/coglet/sdk/surface-go"
)

const (
	maxQueries     = 16
	maxQueryBytes  = 64 << 10
	maxOutputBytes = 4 << 20
)

type query struct {
	Entity    string `json:"entity"`
	Predicate string `json:"predicate"`
	At        uint64 `json:"at"`
}
type density struct {
	Conflicting int `json:"conflicting"`
	Active      int `json:"active"`
}
type result struct {
	Query         query                     `json:"query"`
	Abstain       *surface.BeliefAbstention `json:"abstain"`
	SupportingIDs []string                  `json:"supporting_ids"`
	Candidates    []string                  `json:"candidates"`
	LedgerDensity density                   `json:"ledger_density"`
}

func main() { os.Exit(run(os.Args[1:], os.Stdout, os.Stderr)) }

func run(args []string, stdout, stderr io.Writer) int {
	fail := func() int {
		// SDK errors can contain private claim IDs; flag/OS/decoder errors can
		// contain private arguments, paths or tokens. None belong on stderr.
		fmt.Fprintln(stderr, "coglet-belief-audit: invalid input or output")
		return 1
	}
	fs := flag.NewFlagSet("coglet-belief-audit", flag.ContinueOnError)
	fs.SetOutput(io.Discard)
	snapshot := fs.String("snapshot", "", "existing v1 snapshot file")
	queries := fs.String("queries", "", "query array file")
	if fs.Parse(args) != nil || fs.NArg() != 0 || *snapshot == "" || *queries == "" {
		fmt.Fprintln(stderr, "usage: coglet-belief-audit --snapshot FILE --queries FILE")
		return 2
	}
	data, err := readBounded(*snapshot, surface.BeliefMaxSnapshotBytes)
	if err != nil {
		return fail()
	}
	ledger, err := surface.ReloadBeliefLedger(data)
	if err != nil {
		return fail()
	}
	data, err = readBounded(*queries, maxQueryBytes)
	if err != nil {
		return fail()
	}
	qs, err := decodeQueries(data)
	if err != nil {
		return fail()
	}
	results := make([]result, 0, len(qs))
	for _, q := range qs {
		r := ledger.Resolve(q.Entity, q.Predicate, q.At)
		d := ledger.ContradictionDensity(q.At)
		out := result{Query: q, SupportingIDs: []string{}, Candidates: []string{}, LedgerDensity: density{d.Conflicting, d.Active}}
		if r.Abstain != "" {
			a := r.Abstain
			out.Abstain = &a
		}
		for _, c := range r.Observations {
			out.SupportingIDs = append(out.SupportingIDs, c.ID)
		}
		out.Candidates = append(out.Candidates, r.Candidates...)
		results = append(results, out)
	}
	// Validate everything before the sole stdout write. Values, sources and
	// verification payloads are deliberately not copied into this diagnostic.
	output, err := json.Marshal(struct {
		Results []result `json:"results"`
	}{results})
	if err != nil || len(output)+1 > maxOutputBytes {
		return fail()
	}
	output = append(output, '\n')
	if n, err := stdout.Write(output); err != nil || n != len(output) {
		return fail()
	}
	return 0
}

func readBounded(path string, limit int) ([]byte, error) {
	info, err := os.Stat(path)
	if err != nil {
		return nil, err
	}
	if !info.Mode().IsRegular() || info.Size() > int64(limit) {
		return nil, errors.New("file limit")
	}
	f, err := os.Open(path)
	if err != nil {
		return nil, err
	}
	defer f.Close()
	info, err = f.Stat()
	if err != nil {
		return nil, err
	}
	if !info.Mode().IsRegular() || info.Size() > int64(limit) {
		return nil, errors.New("file limit")
	}
	data, err := io.ReadAll(io.LimitReader(f, int64(limit)+1))
	if err != nil {
		return nil, err
	}
	if len(data) > limit {
		return nil, errors.New("file limit")
	}
	return data, nil
}

// Only a flat array of exact, complete query objects is accepted. Token-level
// decoding rejects duplicate and case-folded fields, nulls and extra JSON.
func decodeQueries(data []byte) ([]query, error) {
	bad := errors.New("query shape")
	if !utf8.Valid(data) || !validEscapes(data) {
		return nil, bad
	}
	d := json.NewDecoder(bytes.NewReader(data))
	d.UseNumber()
	t, err := d.Token()
	if err != nil || t != json.Delim('[') {
		return nil, bad
	}
	qs := []query{}
	for d.More() {
		if len(qs) == maxQueries {
			return nil, bad
		}
		t, err = d.Token()
		if err != nil || t != json.Delim('{') {
			return nil, bad
		}
		seen := map[string]bool{}
		var q query
		for d.More() {
			k, err := d.Token()
			if err != nil {
				return nil, bad
			}
			key, ok := k.(string)
			if !ok || seen[key] {
				return nil, bad
			}
			seen[key] = true
			v, err := d.Token()
			if err != nil {
				return nil, bad
			}
			switch key {
			case "entity", "predicate":
				s, ok := v.(string)
				if !ok || len(s) > surface.BeliefMaxIDBytes || (key == "predicate" && s == "") {
					return nil, bad
				}
				if key == "entity" {
					q.Entity = s
				} else {
					q.Predicate = s
				}
			case "at":
				n, ok := v.(json.Number)
				if !ok {
					return nil, bad
				}
				q.At, err = strconv.ParseUint(string(n), 10, 64)
				if err != nil {
					return nil, bad
				}
			default:
				return nil, bad
			}
		}
		if len(seen) != 3 {
			return nil, bad
		}
		t, err = d.Token()
		if err != nil || t != json.Delim('}') {
			return nil, bad
		}
		qs = append(qs, q)
	}
	t, err = d.Token()
	if err != nil || t != json.Delim(']') || len(qs) == 0 {
		return nil, bad
	}
	if _, err = d.Token(); err != io.EOF {
		return nil, bad
	}
	return qs, nil
}

// encoding/json replaces unpaired escaped UTF-16 surrogates. Refuse those
// before token decoding, while preserving valid pairs and literal backslashes.
func validEscapes(data []byte) bool {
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
		if u >= 0xd800 && u <= 0xdbff {
			if i+6 >= len(data) || data[i+1] != '\\' || data[i+2] != 'u' {
				return false
			}
			low, err := strconv.ParseUint(string(data[i+3:i+7]), 16, 16)
			if err != nil || low < 0xdc00 || low > 0xdfff {
				return false
			}
			i += 6
		} else if u >= 0xdc00 && u <= 0xdfff {
			return false
		}
	}
	return true
}
