package surface

import (
	"bytes"
	"encoding/binary"
	"encoding/json"
	"errors"
	"fmt"
	"strconv"
	"strings"
	"unicode"
	"unicode/utf8"
)

// Narrator diary limits count UTF-8 bytes, not characters. The diary is local,
// caller-owned data; it performs no IO, transcript acquisition or prompt injection.
const (
	NarratorDiaryMaxEntries    = 4096
	NarratorDiaryMaxFacts      = 16
	NarratorDiaryMaxFactBytes  = 256
	NarratorDiaryMaxIDBytes    = 128
	NarratorDiaryMaxEntryBytes = 2048
	NarratorDiaryRecentEntries = 50
	// Worst-case JSON escaping plus fixed fields and decimal uint64 values.
	NarratorDiaryMaxLineBytes = 6*(NarratorDiaryMaxEntryBytes+2*NarratorDiaryMaxIDBytes) + 256
)

var (
	ErrNarratorDiaryInvalid      = errors.New("narrator diary: invalid input")
	ErrNarratorDiaryLimit        = errors.New("narrator diary: limit exceeded")
	ErrNarratorDiaryDuplicateRun = errors.New("narrator diary: duplicate run")
	ErrNarratorDiaryNotCanonical = errors.New("narrator diary: noncanonical JSONL")
	ErrNarratorDiaryMismatch     = errors.New("narrator diary: drift mismatch")
)

// NarratorOutcome describes a caller-supplied completion, not verified execution.
type NarratorOutcome string

const (
	NarratorCompleted NarratorOutcome = "completed"
	NarratorFailed    NarratorOutcome = "failed"
	NarratorCancelled NarratorOutcome = "cancelled"
)

// NarratorRunCompletion carries explicit caller-owned facts in narration order.
// AtMS is a caller-injected logical time in [0, 2^64-1]; equal times are allowed.
type NarratorRunCompletion struct {
	RunID   string
	Coglet  string
	Outcome NarratorOutcome
	AtMS    uint64
	Facts   []string
}

func diaryIdent(s string) bool {
	return s != "" && len(s) <= NarratorDiaryMaxIDBytes && diaryText(s)
}
func diaryText(s string) bool {
	if !utf8.ValidString(s) {
		return false
	}
	for _, r := range s {
		if unicode.IsControl(r) {
			return false
		}
	}
	return true
}

// NarrateRun deterministically renders a first-person entry. It does not assert
// truth, authority or safety of the facts and never calls a model.
func NarrateRun(run NarratorRunCompletion) (string, error) {
	if !diaryIdent(run.RunID) || !diaryIdent(run.Coglet) {
		return "", ErrNarratorDiaryInvalid
	}
	if len(run.Facts) > NarratorDiaryMaxFacts {
		return "", ErrNarratorDiaryLimit
	}
	for _, fact := range run.Facts {
		if fact == "" || !diaryText(fact) {
			return "", ErrNarratorDiaryInvalid
		}
		if len(fact) > NarratorDiaryMaxFactBytes {
			return "", ErrNarratorDiaryLimit
		}
	}
	var verb string
	switch run.Outcome {
	case NarratorCompleted:
		verb = "finished"
	case NarratorFailed:
		verb = "failed in"
	case NarratorCancelled:
		verb = "was cancelled during"
	default:
		return "", ErrNarratorDiaryInvalid
	}
	body := "nothing notable"
	if len(run.Facts) != 0 {
		body = strings.Join(run.Facts, "; ")
	}
	text := "I " + verb + " run " + run.RunID + " in " + run.Coglet + ": " + body + "."
	if len(text) > NarratorDiaryMaxEntryBytes {
		return "", ErrNarratorDiaryLimit
	}
	return text, nil
}

// NarratorDiaryEntry is a value snapshot. Digest is length-framed FNV-1a-64
// accidental-drift detection only, not authentication or an authority claim.
type NarratorDiaryEntry struct {
	Index  uint64 `json:"index"`
	RunID  string `json:"run_id"`
	Coglet string `json:"coglet"`
	AtMS   uint64 `json:"at_ms"`
	Text   string `json:"text"`
	Digest string `json:"digest"`
}

// NarratorDiary is bounded and append-only. Its zero value is ready for use.
// It is not concurrency-safe; callers must serialize access, including reads.
// Returned entries and bytes are independent snapshots, never internal slices.
type NarratorDiary struct{ entries []NarratorDiaryEntry }

func (d *NarratorDiary) Len() int { return len(d.entries) }
func (d *NarratorDiary) Entries() []NarratorDiaryEntry {
	return append([]NarratorDiaryEntry{}, d.entries...)
}
func (d *NarratorDiary) head() string {
	if len(d.entries) == 0 {
		return ""
	}
	return d.entries[len(d.entries)-1].Digest
}

func diaryFNV(parts ...[]byte) string {
	h := uint64(0xcbf29ce484222325)
	for _, part := range parts {
		var size [8]byte
		binary.LittleEndian.PutUint64(size[:], uint64(len(part)))
		for _, p := range [][]byte{size[:], part} {
			for _, b := range p {
				h ^= uint64(b)
				h *= 0x100000001b3
			}
		}
	}
	return fmt.Sprintf("%016x", h)
}
func diaryEntryDigest(prev string, e NarratorDiaryEntry) string {
	var index, at [8]byte
	binary.LittleEndian.PutUint64(index[:], e.Index)
	binary.LittleEndian.PutUint64(at[:], e.AtMS)
	return diaryFNV([]byte(prev), index[:], []byte(e.RunID), []byte(e.Coglet), at[:], []byte(e.Text))
}
func (d *NarratorDiary) validateAppend(e NarratorDiaryEntry) error {
	if len(d.entries) >= NarratorDiaryMaxEntries {
		return ErrNarratorDiaryLimit
	}
	if !diaryIdent(e.RunID) || !diaryIdent(e.Coglet) || !utf8.ValidString(e.Text) {
		return ErrNarratorDiaryInvalid
	}
	if len(e.Text) == 0 || len(e.Text) > NarratorDiaryMaxEntryBytes {
		return ErrNarratorDiaryLimit
	}
	for _, prior := range d.entries {
		if prior.RunID == e.RunID {
			return ErrNarratorDiaryDuplicateRun
		}
	}
	if len(d.entries) > 0 && e.AtMS < d.entries[len(d.entries)-1].AtMS {
		return ErrNarratorDiaryInvalid
	}
	return nil
}

// RecordRun validates completely before appending. Every refusal leaves d unchanged.
func (d *NarratorDiary) RecordRun(run NarratorRunCompletion) (NarratorDiaryEntry, error) {
	text, err := NarrateRun(run)
	if err != nil {
		return NarratorDiaryEntry{}, err
	}
	e := NarratorDiaryEntry{Index: uint64(len(d.entries)), RunID: run.RunID, Coglet: run.Coglet, AtMS: run.AtMS, Text: text}
	if err := d.validateAppend(e); err != nil {
		return NarratorDiaryEntry{}, err
	}
	e.Digest = diaryEntryDigest(d.head(), e)
	d.entries = append(d.entries, e)
	return e, nil
}

// Recent selects newest n entries, oldest first, clamped to 50. Negative n
// selects none. No selection automatically enters any model context.
func (d *NarratorDiary) Recent(n int) []NarratorDiaryEntry {
	if n < 0 {
		n = 0
	}
	if n > NarratorDiaryRecentEntries {
		n = NarratorDiaryRecentEntries
	}
	if n > len(d.entries) {
		n = len(d.entries)
	}
	return append([]NarratorDiaryEntry{}, d.entries[len(d.entries)-n:]...)
}

// diaryQuote matches serde_json string encoding (no HTML or U+2028 escaping).
// All callers validate UTF-8 before storing strings.
func diaryQuote(s string) string {
	var b strings.Builder
	b.WriteByte('"')
	for _, r := range s {
		switch r {
		case '"', '\\':
			b.WriteByte('\\')
			b.WriteRune(r)
		case '\b':
			b.WriteString(`\b`)
		case '\t':
			b.WriteString(`\t`)
		case '\n':
			b.WriteString(`\n`)
		case '\f':
			b.WriteString(`\f`)
		case '\r':
			b.WriteString(`\r`)
		default:
			if r < 0x20 {
				fmt.Fprintf(&b, `\u%04x`, r)
			} else {
				b.WriteRune(r)
			}
		}
	}
	b.WriteByte('"')
	return b.String()
}
func (e NarratorDiaryEntry) canonical() string {
	return `{"index":` + strconv.FormatUint(e.Index, 10) + `,"run_id":` + diaryQuote(e.RunID) + `,"coglet":` + diaryQuote(e.Coglet) + `,"at_ms":` + strconv.FormatUint(e.AtMS, 10) + `,"text":` + diaryQuote(e.Text) + `,"digest":` + diaryQuote(e.Digest) + `}`
}

// Encode returns canonical LF-terminated JSONL compatible with Rust diary::Diary.
// It does not persist anything. An empty diary encodes to zero bytes.
func (d *NarratorDiary) Encode() []byte {
	out := []byte{}
	for _, e := range d.entries {
		out = append(out, e.canonical()...)
		out = append(out, '\n')
	}
	return out
}

// ParseNarratorDiary builds a new diary, checking canonical bytes, the chain and
// append invariants. No existing diary is mutated or partial result returned.
// Arbitrary valid imported entry text is accepted as in Rust; digests cannot
// prove that narration was generated here or that a caller's facts are true.
func ParseNarratorDiary(data []byte) (*NarratorDiary, error) {
	if len(data) > NarratorDiaryMaxEntries*(NarratorDiaryMaxLineBytes+1) || !utf8.Valid(data) {
		return nil, ErrNarratorDiaryLimit
	}
	d := &NarratorDiary{}
	for len(data) > 0 {
		if len(d.entries) >= NarratorDiaryMaxEntries {
			return nil, ErrNarratorDiaryLimit
		}
		end := bytes.IndexByte(data, '\n')
		if end < 0 {
			return nil, ErrNarratorDiaryNotCanonical
		}
		if end > NarratorDiaryMaxLineBytes {
			return nil, ErrNarratorDiaryLimit
		}
		line := data[:end]
		data = data[end+1:]
		var e NarratorDiaryEntry
		if json.Unmarshal(line, &e) != nil || e.canonical() != string(line) {
			return nil, ErrNarratorDiaryNotCanonical
		}
		if e.Index != uint64(len(d.entries)) || e.Digest != diaryEntryDigest(d.head(), e) {
			return nil, ErrNarratorDiaryMismatch
		}
		if err := d.validateAppend(e); err != nil {
			return nil, err
		}
		d.entries = append(d.entries, e)
	}
	return d, nil
}

// NarratorDiaryInjection names a frozen range, never a live "recent" query.
// It matches Rust diary::DiaryInjection; it is not a grant or authenticated input.
type NarratorDiaryInjection struct {
	First      uint64 `json:"first"`
	Count      uint64 `json:"count"`
	HeadDigest string `json:"head_digest"`
	TextDigest string `json:"text_digest"`
}

func diaryBoundary(entries []NarratorDiaryEntry) (NarratorDiaryInjection, string) {
	var b strings.Builder
	v := NarratorDiaryInjection{Count: uint64(len(entries))}
	if len(entries) > 0 {
		v.First = entries[0].Index
		v.HeadDigest = entries[len(entries)-1].Digest
	}
	for _, e := range entries {
		fmt.Fprintf(&b, "- [#%d t=%d] %s\n", e.Index, e.AtMS, e.Text)
	}
	text := b.String()
	v.TextDigest = diaryFNV([]byte(text))
	return v, text
}

// InjectRecent returns an explicit boundary and its text for caller-owned use.
// Recording, storage, provenance and any downstream context use remain explicit
// caller responsibilities. Later appends cannot change Replay's selected range.
func (d *NarratorDiary) InjectRecent(n int) (NarratorDiaryInjection, string) {
	return diaryBoundary(d.Recent(n))
}
func (v NarratorDiaryInjection) canonical() string {
	return `{"first":` + strconv.FormatUint(v.First, 10) + `,"count":` + strconv.FormatUint(v.Count, 10) + `,"head_digest":` + diaryQuote(v.HeadDigest) + `,"text_digest":` + diaryQuote(v.TextDigest) + `}`
}
func diaryDigestValid(s string) bool {
	if len(s) != 16 {
		return false
	}
	for _, c := range s {
		if !(c >= '0' && c <= '9' || c >= 'a' && c <= 'f') {
			return false
		}
	}
	return true
}
func (v NarratorDiaryInjection) valid() bool {
	return v.First <= NarratorDiaryMaxEntries && v.Count <= NarratorDiaryRecentEntries && v.Count <= NarratorDiaryMaxEntries-v.First &&
		diaryDigestValid(v.TextDigest) && ((v.Count == 0 && v.First == 0 && v.HeadDigest == "" && v.TextDigest == "a8c7f832281a39c5") || (v.Count > 0 && diaryDigestValid(v.HeadDigest)))
}

// Encode returns one canonical LF-terminated boundary, or refuses malformed
// caller-constructed values. No trace/event/runtime integration is implied.
func (v NarratorDiaryInjection) Encode() ([]byte, error) {
	if !v.valid() {
		return nil, ErrNarratorDiaryInvalid
	}
	return []byte(v.canonical() + "\n"), nil
}

// ParseNarratorDiaryInjection parses exactly one canonical frozen boundary.
func ParseNarratorDiaryInjection(data []byte) (NarratorDiaryInjection, error) {
	var v NarratorDiaryInjection
	if len(data) > 256 || !utf8.Valid(data) || json.Unmarshal(data, &v) != nil || string(data) != v.canonical()+"\n" {
		return NarratorDiaryInjection{}, ErrNarratorDiaryNotCanonical
	}
	if !v.valid() {
		return NarratorDiaryInjection{}, ErrNarratorDiaryInvalid
	}
	return v, nil
}

// Replay re-derives text only from the recorded range. Missing or modified ranges
// refuse without exposing partial text. Digests detect drift, not malicious edits.
func (v NarratorDiaryInjection) Replay(d *NarratorDiary) (string, error) {
	if !v.valid() {
		return "", ErrNarratorDiaryInvalid
	}
	if d == nil || v.First > uint64(len(d.entries)) || v.Count > uint64(len(d.entries))-v.First {
		return "", ErrNarratorDiaryMismatch
	}
	slice := d.entries[int(v.First):int(v.First+v.Count)]
	actual, text := diaryBoundary(slice)
	if actual.HeadDigest != v.HeadDigest || actual.TextDigest != v.TextDigest {
		return "", ErrNarratorDiaryMismatch
	}
	return text, nil
}
