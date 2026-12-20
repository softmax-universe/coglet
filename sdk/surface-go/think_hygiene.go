package surface

import (
	"bytes"
	"encoding/json"
	"errors"
	"io"
	"strconv"
	"strings"
	"sync"
	"unicode/utf8"
)

// Think hygiene is opt-in, offline, and caller-owned. Keep one *ThinkHygiene
// across all tool and repair turns. Check admission BEFORE executing a tool;
// downstream failure does not undo admission. Only NewThinkHygiene starts a new
// think. This is not a provider token meter or an action authorization mechanism.
const (
	ThinkMaxCallBytes    = 4096 // complete canonical [tool,args] tuple, and raw args
	ThinkMaxCalls        = 64
	ThinkMaxHistoryBytes = 32 * 1024
	ThinkMaxReplyBytes   = 4096
	ThinkMaxDepth        = 16  // argument root is depth zero
	ThinkMaxNodes        = 512 // each value, including containers; keys are not nodes
	ThinkMaxRepeatBytes  = 32
	ThinkRepeatCount     = 3
)

var (
	ErrThinkDuplicate = errors.New("think: duplicate tool call")
	ErrThinkLimit     = errors.New("think: limit exceeded")
	ErrThinkInvalid   = errors.New("think: invalid input or uninitialized think")
	ErrThinkBudget    = errors.New("think: work budget exhausted")
	ErrThinkStopped   = errors.New("think: reply stop latched")
)

// ThinkReplyDecision is successful inspection, not a refusal. Stop is terminal.
type ThinkReplyDecision bool

const (
	ThinkReplyContinue ThinkReplyDecision = false
	ThinkReplyStop     ThinkReplyDecision = true
)

// ThinkRecall explicitly distinguishes an empty recall from missing feedback.
// Results themselves stay caller-owned; supply their count to Recall.
type ThinkRecall bool

const (
	ThinkRecallFound        ThinkRecall = false
	ThinkRecallFoundNothing ThinkRecall = true
)

func (r ThinkRecall) Message() string {
	if r == ThinkRecallFoundNothing {
		return "Recall found nothing."
	}
	return "Recall found results."
}

// ThinkHygiene must not be copied. All operations on the pointer are serialized.
// It offers no eviction, rollback, budget mutation, restore, or implicit reset.
// All errors preserve budget and history. Stop is a successful, charged result.
// A zero value refuses operations; use NewThinkHygiene explicitly.
type ThinkHygiene struct {
	mu           sync.Mutex
	initialized  bool
	budget, used uint64
	calls        []string
	historyBytes int
	stopped      bool
}

func NewThinkHygiene(workBudget uint64) *ThinkHygiene {
	return &ThinkHygiene{initialized: true, budget: workBudget}
}

// ThinkHygieneState is a read-only snapshot; no history bytes are exposed.
type ThinkHygieneState struct {
	Used                    uint64
	CallCount, HistoryBytes int
	Stopped                 bool
}

func (t *ThinkHygiene) State() ThinkHygieneState {
	t.mu.Lock()
	defer t.mu.Unlock()
	return ThinkHygieneState{t.used, len(t.calls), t.historyBytes, t.stopped}
}
func (t *ThinkHygiene) running() error {
	if !t.initialized {
		return ErrThinkInvalid
	}
	if t.stopped {
		return ErrThinkStopped
	}
	return nil
}
func (t *ThinkHygiene) charge(n uint64) error {
	if n > t.budget-t.used {
		return ErrThinkBudget
	}
	t.used += n
	return nil
}

// ChargeThinking charges caller-defined work against the SAME budget as tool,
// recall and reply work, including repair turns. Units are deterministic local
// work, not currency or inferred provider usage. Overflow refuses atomically.
func (t *ThinkHygiene) ChargeThinking(units uint64) error {
	t.mu.Lock()
	defer t.mu.Unlock()
	if err := t.running(); err != nil {
		return err
	}
	return t.charge(units)
}

// AdmitTool reserves an exact tool-name/canonical-JSON pair once per think.
// Pass original JSON bytes (not a float64-decoded map). Objects sort recursively;
// array order, strings, booleans, null and integers remain distinct. Duplicate
// object keys, invalid UTF-8 and unpaired UTF-16 escapes are rejected, not repaired.
//
// Integer-only numeric profile: accept lexical integers in [-2^63, 2^64-1],
// except -0. Reject fractions, exponents, nonfinite values and overflow without
// ever converting through float64. Thus 9007199254740993 is exact; 1.0/1e0 are
// refusals rather than ambiguous aliases for 1. No arbitrary Go objects accepted.
//
// Work is canonical tuple bytes + 1. All validation/duplicate/limit checks occur
// before charging or retaining anything. Retained admission survives subsequent
// caller dispatch failure; no method can remove it within this think.
func (t *ThinkHygiene) AdmitTool(tool string, args []byte) error {
	t.mu.Lock()
	defer t.mu.Unlock()
	if err := t.running(); err != nil {
		return err
	}
	if len(tool) == 0 || !utf8.ValidString(tool) {
		return ErrThinkInvalid
	}
	if len(tool) > ThinkMaxCallBytes || len(args) > ThinkMaxCallBytes {
		return ErrThinkLimit
	}
	if !thinkValidJSONText(args) {
		return ErrThinkInvalid
	}
	d := json.NewDecoder(bytes.NewReader(args))
	d.UseNumber()
	nodes := 0
	v, err := thinkJSONValue(d, 0, &nodes)
	if err != nil {
		return err
	}
	if _, err = d.Token(); err != io.EOF {
		return ErrThinkInvalid
	}
	// All input is bounded, so this temporary canonical allocation is bounded too.
	key, err := json.Marshal([2]any{tool, v})
	if err != nil {
		return ErrThinkInvalid
	}
	if len(key) > ThinkMaxCallBytes {
		return ErrThinkLimit
	}
	s := string(key)
	for _, prior := range t.calls {
		if prior == s {
			return ErrThinkDuplicate
		}
	}
	if len(t.calls) >= ThinkMaxCalls || len(key) > ThinkMaxHistoryBytes-t.historyBytes {
		return ErrThinkLimit
	}
	if err := t.charge(uint64(len(key)) + 1); err != nil {
		return err
	}
	t.calls = append(t.calls, s)
	t.historyBytes += len(key)
	return nil
}

// Recall charges resultCount+1 units, bounded by ThinkMaxNodes. Always provide
// Message() as feedback, especially for empty results; do not silently omit them.
func (t *ThinkHygiene) Recall(resultCount int) (ThinkRecall, error) {
	t.mu.Lock()
	defer t.mu.Unlock()
	if err := t.running(); err != nil {
		return ThinkRecallFound, err
	}
	if resultCount < 0 {
		return ThinkRecallFound, ErrThinkInvalid
	}
	if resultCount > ThinkMaxNodes {
		return ThinkRecallFound, ErrThinkLimit
	}
	if err := t.charge(uint64(resultCount) + 1); err != nil {
		return ThinkRecallFound, err
	}
	return ThinkRecall(resultCount == 0), nil
}

// CheckReply inspects the entire accumulated streaming reply, not just the new
// chunk. The caller must buffer and WITHHOLD output until inspection succeeds,
// and withhold the entire reply on Stop/error. Any exact UTF-8 run of 1..32 bytes
// repeated contiguously three times latches Stop, even across chunk boundaries.
// No normalization or truncation occurs. A long repeated paragraph alone is not
// a short run. Work charge is len(reply)*32*3+1, a fixed worst-case scan bound.
func (t *ThinkHygiene) CheckReply(reply string) (ThinkReplyDecision, error) {
	t.mu.Lock()
	defer t.mu.Unlock()
	if err := t.running(); err != nil {
		return ThinkReplyContinue, err
	}
	if len(reply) > ThinkMaxReplyBytes {
		return ThinkReplyContinue, ErrThinkLimit
	}
	if !utf8.ValidString(reply) {
		return ThinkReplyContinue, ErrThinkInvalid
	}
	if err := t.charge(uint64(len(reply)*ThinkMaxRepeatBytes*ThinkRepeatCount) + 1); err != nil {
		return ThinkReplyContinue, err
	}
	for start := range reply {
		for width := 1; width <= ThinkMaxRepeatBytes && start+ThinkRepeatCount*width <= len(reply); width++ {
			if !utf8.RuneStart(reply[start+width]) {
				continue
			}
			run := reply[start : start+width]
			if reply[start+width:start+2*width] == run && reply[start+2*width:start+3*width] == run {
				t.stopped = true
				return ThinkReplyStop, nil
			}
		}
	}
	return ThinkReplyContinue, nil
}

// Decode with token-level duplicate detection before maps can discard keys.
func thinkJSONValue(d *json.Decoder, depth int, nodes *int) (any, error) {
	*nodes++
	if depth > ThinkMaxDepth || *nodes > ThinkMaxNodes {
		return nil, ErrThinkLimit
	}
	tok, err := d.Token()
	if err != nil {
		return nil, ErrThinkInvalid
	}
	switch v := tok.(type) {
	case json.Delim:
		switch v {
		case '[':
			a := make([]any, 0)
			for d.More() {
				e, err := thinkJSONValue(d, depth+1, nodes)
				if err != nil {
					return nil, err
				}
				a = append(a, e)
			}
			end, err := d.Token()
			if err != nil || end != json.Delim(']') {
				return nil, ErrThinkInvalid
			}
			return a, nil
		case '{':
			m := make(map[string]any)
			for d.More() {
				k, err := d.Token()
				if err != nil {
					return nil, ErrThinkInvalid
				}
				key, ok := k.(string)
				if !ok {
					return nil, ErrThinkInvalid
				}
				if _, exists := m[key]; exists {
					return nil, ErrThinkInvalid
				}
				e, err := thinkJSONValue(d, depth+1, nodes)
				if err != nil {
					return nil, err
				}
				m[key] = e
			}
			end, err := d.Token()
			if err != nil || end != json.Delim('}') {
				return nil, ErrThinkInvalid
			}
			return m, nil
		}
		return nil, ErrThinkInvalid
	case json.Number:
		s := string(v)
		if s == "-0" || strings.ContainsAny(s, ".eE") {
			return nil, ErrThinkInvalid
		}
		if strings.HasPrefix(s, "-") {
			_, err = strconv.ParseInt(s, 10, 64)
		} else {
			_, err = strconv.ParseUint(s, 10, 64)
		}
		if err != nil {
			return nil, ErrThinkInvalid
		}
		return v, nil
	case nil, bool, string:
		return v, nil
	default:
		return nil, ErrThinkInvalid
	}
}

// encoding/json replaces malformed surrogate escapes. Reject them first so
// different invalid inputs cannot collapse to the same replacement character.
func thinkValidJSONText(b []byte) bool {
	if !utf8.Valid(b) {
		return false
	}
	inString := false
	for i := 0; i < len(b); i++ {
		if b[i] == '"' {
			inString = !inString
			continue
		}
		if !inString || b[i] != '\\' {
			continue
		}
		i++
		if i >= len(b) {
			return false
		}
		if b[i] != 'u' {
			continue
		}
		if i+4 >= len(b) {
			return false
		}
		u, err := strconv.ParseUint(string(b[i+1:i+5]), 16, 16)
		if err != nil {
			return false
		}
		i += 4
		if u >= 0xdc00 && u <= 0xdfff {
			return false
		}
		if u >= 0xd800 && u <= 0xdbff {
			if i+6 >= len(b) || b[i+1] != '\\' || b[i+2] != 'u' {
				return false
			}
			low, err := strconv.ParseUint(string(b[i+3:i+7]), 16, 16)
			if err != nil || low < 0xdc00 || low > 0xdfff {
				return false
			}
			i += 6
		}
	}
	return true
}
