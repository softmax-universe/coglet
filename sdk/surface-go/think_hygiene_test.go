package surface

import (
	"encoding/json"
	"fmt"
	"math"
	"strings"
	"sync"
	"testing"
)

func TestReorderedKeysRefuseDuplicateCall(t *testing.T) {
	h := NewThinkHygiene(100000)
	if err := h.AdmitTool("move", []byte(`{"z":[{"b":2,"a":1}],"a":true}`)); err != nil {
		t.Fatal(err)
	}
	before := h.State()
	if err := h.AdmitTool("move", []byte(` {"a":true,"z":[{"a":1,"b":2}]} `)); err != ErrThinkDuplicate {
		t.Fatal(err)
	}
	if h.State() != before {
		t.Fatal("duplicate mutated state")
	}
	for _, arg := range []string{`[1,2]`, `[2,1]`, `"1"`, `1`, `true`, `null`, `[]`, `{}`} {
		if err := h.AdmitTool("move", []byte(arg)); err != nil {
			t.Fatalf("%s: %v", arg, err)
		}
	}
	if err := h.AdmitTool("other", []byte(`1`)); err != nil {
		t.Fatal(err)
	}
}

func TestRefusalPreservesBudgetAndHistory(t *testing.T) {
	h := NewThinkHygiene(100)
	if err := h.AdmitTool("x", []byte(`0`)); err != nil {
		t.Fatal(err)
	}
	checks := []func() error{
		func() error { return h.AdmitTool("x", []byte(`0`)) },
		func() error { return h.AdmitTool("", []byte(`0`)) },
		func() error { return h.AdmitTool("x", []byte(`{"a":0,"a":1}`)) },
		func() error { return h.AdmitTool("x", []byte(`1.0`)) },
		func() error { return h.AdmitTool("x", []byte(strings.Repeat(" ", ThinkMaxCallBytes+1))) },
		func() error { return h.ChargeThinking(101) },
		func() error { _, e := h.CheckReply("long enough to exceed budget"); return e },
		func() error { _, e := h.Recall(101); return e },
		func() error { _, e := h.Recall(-1); return e },
	}
	for _, check := range checks {
		before := h.State()
		if err := check(); err == nil {
			t.Fatal("expected refusal")
		}
		if before != h.State() {
			t.Fatal("refusal mutated state")
		}
	}
	// Caller dispatch failure cannot remove the admitted call.
	dispatch := func() error { return fmt.Errorf("transport failed after entry") }
	_ = dispatch()
	if err := h.AdmitTool("x", []byte(`0`)); err != ErrThinkDuplicate {
		t.Fatal(err)
	}
	if err := h.ChargeThinking(90); err != nil {
		t.Fatal(err)
	} // 8 tool units + 90
	if err := h.ChargeThinking(3); err != ErrThinkBudget {
		t.Fatal(err)
	}
}

func TestEmptyRecallIsExplicit(t *testing.T) {
	h := NewThinkHygiene(1000)
	r, e := h.Recall(0)
	if e != nil || r != ThinkRecallFoundNothing || r.Message() != "Recall found nothing." {
		t.Fatal(r, e)
	}
	r, e = h.Recall(1)
	if e != nil || r != ThinkRecallFound || r.Message() == "" {
		t.Fatal(r, e)
	}
	if h.State().Used != 3 {
		t.Fatal(h.State())
	}
	before := h.State()
	if _, e = h.Recall(ThinkMaxNodes + 1); e != ErrThinkLimit || before != h.State() {
		t.Fatal(e)
	}
}

func TestRepeatedStreamingReplyLatchesStop(t *testing.T) {
	for _, run := range []string{"ha ", "é", "🙂", "abcdefghijklmnopqrstuvwxyzABCDEF"} {
		h := NewThinkHygiene(10000000)
		for n := 1; n <= 3; n++ {
			d, e := h.CheckReply(strings.Repeat(run, n))
			if e != nil {
				t.Fatal(e)
			}
			if (d == ThinkReplyStop) != (n == 3) {
				t.Fatalf("%q %d: %v", run, n, d)
			}
		}
		before := h.State()
		if _, e := h.CheckReply("different reply"); e != ErrThinkStopped {
			t.Fatal(e)
		}
		if e := h.AdmitTool("x", []byte(`1`)); e != ErrThinkStopped {
			t.Fatal(e)
		}
		if e := h.ChargeThinking(0); e != ErrThinkStopped {
			t.Fatal(e)
		}
		if _, e := h.Recall(0); e != ErrThinkStopped || h.State() != before {
			t.Fatal(e)
		}
	}
	// No false match on non-UTF8-aligned byte substrings or long runs alone.
	h := NewThinkHygiene(10000000)
	for _, s := range []string{"éé", "🙂🙂", strings.Repeat("abcdefghijklmnopqrstuvwxyzABCDEFG", 3)} {
		if d, e := h.CheckReply(s); e != nil || d != ThinkReplyContinue {
			t.Fatal(d, e)
		}
	}
}

func TestNewThinkIsOnlyReset(t *testing.T) {
	h := NewThinkHygiene(100000)
	_ = h.AdmitTool("x", []byte(`1`))
	_ = h.ChargeThinking(1)
	_, _ = h.Recall(0)
	_, _ = h.CheckReply("ok")
	if e := h.AdmitTool("x", []byte(`1`)); e != ErrThinkDuplicate {
		t.Fatal(e)
	}
	_, _ = h.CheckReply("xxx")
	if !h.State().Stopped || h.State().CallCount != 1 {
		t.Fatal(h.State())
	}
	n := NewThinkHygiene(100000)
	if n.State() != (ThinkHygieneState{}) {
		t.Fatal(n.State())
	}
	if e := n.AdmitTool("x", []byte(`1`)); e != nil {
		t.Fatal(e)
	}
	if _, e := h.CheckReply("ok"); e != ErrThinkStopped {
		t.Fatal(e)
	}
	var zero ThinkHygiene
	if e := zero.ChargeThinking(0); e != ErrThinkInvalid {
		t.Fatal(e)
	}
}

func TestThinkNumericPrecisionAndStrictJSON(t *testing.T) {
	h := NewThinkHygiene(math.MaxUint64)
	for _, s := range []string{`-9223372036854775808`, `18446744073709551615`, `9007199254740992`, `9007199254740993`, `0`, `9223372036854775808`} {
		if e := h.AdmitTool("n", []byte(s)); e != nil {
			t.Fatalf("%s: %v", s, e)
		}
	}
	for _, s := range []string{`-9223372036854775809`, `18446744073709551616`, `-0`, `1.0`, `1e0`, `1E1000`, `NaN`, `Infinity`, `01`, `+1`, `1 2`, ``, `{"a":1,"\u0061":2}`, `"\ud800"`, `"\udc00"`, `"\ud800a"`, `"\ud800\ud800"`, string([]byte{'"', 255, '"'})} {
		before := h.State()
		if e := h.AdmitTool("n", []byte(s)); e != ErrThinkInvalid {
			t.Fatalf("%q: %v", s, e)
		}
		if h.State() != before {
			t.Fatal("mutation")
		}
	}
	if e := h.AdmitTool("s", []byte(`"\ud83d\ude00"`)); e != nil {
		t.Fatal(e)
	}
	if e := h.AdmitTool("s", []byte(`"😀"`)); e != ErrThinkDuplicate {
		t.Fatal(e)
	}
	if e := h.AdmitTool("s", []byte(`"\\ud800"`)); e != nil {
		t.Fatal(e)
	}
	// Addition never wraps even with the largest caller-supplied budget.
	b := NewThinkHygiene(math.MaxUint64)
	if e := b.ChargeThinking(math.MaxUint64); e != nil {
		t.Fatal(e)
	}
	if e := b.ChargeThinking(1); e != ErrThinkBudget || b.State().Used != math.MaxUint64 {
		t.Fatal(e)
	}
}

func TestThinkDepthNodesBytesAndUTF8(t *testing.T) {
	h := NewThinkHygiene(math.MaxUint64)
	nested := func(n int) []byte { return []byte(strings.Repeat("[", n) + "0" + strings.Repeat("]", n)) }
	if e := h.AdmitTool("d", nested(ThinkMaxDepth)); e != nil {
		t.Fatal(e)
	}
	before := h.State()
	if e := h.AdmitTool("d", nested(ThinkMaxDepth+1)); e != ErrThinkLimit || h.State() != before {
		t.Fatal(e)
	}
	array := func(n int) []byte { return []byte("[" + strings.TrimSuffix(strings.Repeat("0,", n), ",") + "]") }
	if e := h.AdmitTool("n", array(ThinkMaxNodes-1)); e != nil {
		t.Fatal(e)
	}
	before = h.State()
	if e := h.AdmitTool("n", array(ThinkMaxNodes)); e != ErrThinkLimit || h.State() != before {
		t.Fatal(e)
	}
	// ["b","..."] has 8 framing bytes; exact canonical byte cap is admitted.
	raw, _ := json.Marshal(strings.Repeat("é", 2044))
	if e := h.AdmitTool("b", raw); e != nil {
		t.Fatal(e)
	}
	raw, _ = json.Marshal(strings.Repeat("é", 2044) + "a")
	before = h.State()
	if e := h.AdmitTool("b", raw); e != ErrThinkLimit || h.State() != before {
		t.Fatal(e)
	}
	if e := h.AdmitTool(string([]byte{255}), []byte(`0`)); e != ErrThinkInvalid {
		t.Fatal(e)
	}
	// Escaped output growth also counts (not only input bytes).
	raw, _ = json.Marshal(strings.Repeat("<", 700))
	if e := h.AdmitTool("b", raw); e != ErrThinkLimit {
		t.Fatal(e)
	}
	r := NewThinkHygiene(math.MaxUint64)
	if _, e := r.CheckReply(strings.Repeat("é", ThinkMaxReplyBytes/2)); e != nil {
		t.Fatal(e)
	}
	r = NewThinkHygiene(math.MaxUint64)
	before = r.State()
	if _, e := r.CheckReply(strings.Repeat("é", ThinkMaxReplyBytes/2) + "a"); e != ErrThinkLimit || r.State() != before {
		t.Fatal(e)
	}
	if _, e := r.CheckReply(string([]byte{255})); e != ErrThinkInvalid || r.State() != before {
		t.Fatal(e)
	}
}

func TestThinkCallAndHistoryLimits(t *testing.T) {
	h := NewThinkHygiene(math.MaxUint64)
	for i := 0; i < ThinkMaxCalls; i++ {
		if e := h.AdmitTool("x", []byte(fmt.Sprint(i))); e != nil {
			t.Fatal(e)
		}
	}
	before := h.State()
	if e := h.AdmitTool("x", []byte(`999`)); e != ErrThinkLimit || h.State() != before {
		t.Fatal(e)
	}
	h = NewThinkHygiene(math.MaxUint64)
	for i := 0; i < 8; i++ {
		raw, _ := json.Marshal(strings.Repeat("a", 4087) + fmt.Sprint(i))
		if e := h.AdmitTool("b", raw); e != nil {
			t.Fatal(e)
		}
	}
	if h.State().HistoryBytes != ThinkMaxHistoryBytes {
		t.Fatal(h.State())
	}
	before = h.State()
	if e := h.AdmitTool("x", []byte(`0`)); e != ErrThinkLimit || h.State() != before {
		t.Fatal(e)
	}
}

func TestThinkConcurrentAdmission(t *testing.T) {
	h := NewThinkHygiene(10000)
	var wg sync.WaitGroup
	for i := 0; i < 10; i++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			e := h.AdmitTool("x", []byte(`0`))
			if e != nil && e != ErrThinkDuplicate {
				t.Error(e)
			}
			_ = h.State()
		}()
	}
	wg.Wait()
	if h.State().CallCount != 1 {
		t.Fatal(h.State())
	}
}
