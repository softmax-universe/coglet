package surface

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"reflect"
	"strings"
	"testing"
)

// These fixtures port the public behavioral vectors from
// coglets/fast-loop/tests/attention_context.rs, not an external implementation.
func attentionFixture(t testing.TB) *AttentionContext {
	t.Helper()
	a, err := NewAttentionContext(AttentionLimits{24_000_000, 512, 512, 24, 3, 64, 64}, attentionF("SYSTEM\n"), attentionF("PRESENCE\n"))
	if err != nil {
		t.Fatal(err)
	}
	return a
}
func attentionF(s string) AttentionFragment { return AttentionFragment{s, uint64(len(s))} }
func attentionEventOK(t testing.TB, a *AttentionContext, now uint64, text string) uint64 {
	t.Helper()
	seq, err := a.AddEvent(now, attentionF(text), true)
	if err != nil {
		t.Fatal(err)
	}
	return seq
}
func attentionBeginOK(t testing.TB, a *AttentionContext, now uint64) AttentionSummary {
	t.Helper()
	s, err := a.BeginNote(now)
	if err != nil {
		t.Fatal(err)
	}
	return s
}
func attentionNoteOK(t testing.TB, a *AttentionContext, now, g uint64) {
	t.Helper()
	if err := a.CompleteNote(now, g, attentionF(fmt.Sprintf("NOTE %d\n", g))); err != nil {
		t.Fatal(err)
	}
}
func attentionAtomic(t testing.TB, a *AttentionContext, operation func() error, want error) {
	t.Helper()
	before := a.StateBytes()
	if err := operation(); !errors.Is(err, want) {
		t.Fatalf("got %v, want %v", err, want)
	}
	if !bytes.Equal(before, a.StateBytes()) {
		t.Fatal("refusal changed state")
	}
}

func TestAttentionLateNotePreservesNewEvents(t *testing.T) {
	a := attentionFixture(t)
	attentionEventOK(t, a, 1, "old\n")
	s := attentionBeginOK(t, a, 2)
	if s.Generation != 1 || s.First != 1 || s.Through != 1 || s.Prompt != attentionF("old\n") {
		t.Fatal(s)
	}
	later := attentionEventOK(t, a, 3, "later\n")
	attentionAtomic(t, a, func() error { return a.CompleteNote(50, 2, attentionF("wrong\n")) }, ErrAttentionStale)
	attentionNoteOK(t, a, 4, s.Generation)
	if !reflect.DeepEqual(a.RecentSequences(), []uint64{later}) {
		t.Fatal(a.RecentSequences())
	}
	attentionAtomic(t, a, func() error { return a.CompleteNote(50, s.Generation, attentionF("duplicate\n")) }, ErrAttentionStale)
	p, err := a.Prompt(4)
	if err != nil || p != attentionF("SYSTEM\nPRESENCE\nNOTE 1\nlater\n") {
		t.Fatal(p, err)
	}
	// Exact Rust vector prompt bytes and supplied token charges above. Incomplete
	// events cut the prefix; completed events after the cut cannot be summarized.
	a = attentionFixture(t)
	attentionEventOK(t, a, 1, "first\n")
	a.AddEvent(1, attentionF("incomplete\n"), false)
	attentionEventOK(t, a, 1, "last\n")
	s = attentionBeginOK(t, a, 1)
	if s.First != 1 || s.Through != 1 || s.Prompt != attentionF("first\n") {
		t.Fatal(s)
	}
	attentionNoteOK(t, a, 1, s.Generation)
	attentionAtomic(t, a, func() error { _, e := a.BeginNote(1); return e }, ErrAttentionRefused)
	if !reflect.DeepEqual(a.RecentSequences(), []uint64{2, 3}) {
		t.Fatal(a.RecentSequences())
	}
	// Snapshot text is independent of later capacity/TTL expiration.
	a = attentionFixture(t)
	attentionEventOK(t, a, 0, "expired\n")
	s = attentionBeginOK(t, a, 0)
	later = attentionEventOK(t, a, 30_000_000, "new\n")
	attentionNoteOK(t, a, 30_000_000, s.Generation)
	if !reflect.DeepEqual(a.RecentSequences(), []uint64{later}) {
		t.Fatal(a.RecentSequences())
	}
}

func TestAttentionRolloverRequiresAcknowledgment(t *testing.T) {
	a := attentionFixture(t)
	for n := uint64(1); n <= 4; n++ {
		attentionEventOK(t, a, n, "event\n")
		g := attentionBeginOK(t, a, n).Generation
		attentionNoteOK(t, a, n, g)
	}
	if len(a.Notes()) != 3 || a.Notes()[0].Generation != 1 {
		t.Fatal(a.Notes())
	}
	transfer, ok := a.Persistence()
	if !ok || transfer.Oldest.Generation != 1 || transfer.Oldest.Fragment != attentionF("NOTE 1\n") || transfer.Pending.Generation != 4 {
		t.Fatal(transfer, ok)
	}
	for n := uint64(5); n <= 500; n++ {
		attentionEventOK(t, a, n, "raw\n")
		attentionAtomic(t, a, func() error { _, e := a.BeginNote(n + 1); return e }, ErrAttentionRefused)
		if len(a.StateBytes()) > 10_000 {
			t.Fatal("unbounded state")
		}
	}
	p, _ := a.Prompt(500)
	if !strings.Contains(p.Text, "NOTE 1\nNOTE 2\nNOTE 3\n") || strings.Contains(p.Text, "NOTE 4\n") {
		t.Fatal(p)
	}
	attentionAtomic(t, a, func() error { return a.AcknowledgePersistence(501, 1, 4, false) }, ErrAttentionRefused)
	attentionAtomic(t, a, func() error { return a.AcknowledgePersistence(501, 2, 4, true) }, ErrAttentionStale)
	attentionAtomic(t, a, func() error { return a.AcknowledgePersistence(501, 1, 5, true) }, ErrAttentionStale)
	attentionAtomic(t, a, func() error { return a.CompleteNote(501, 4, attentionF("again")) }, ErrAttentionStale)
	later := attentionEventOK(t, a, 501, "newer\n")
	if err := a.AcknowledgePersistence(502, 1, 4, true); err != nil {
		t.Fatal(err)
	}
	notes := a.Notes()
	var gs []uint64
	for _, n := range notes {
		gs = append(gs, n.Generation)
	}
	if !reflect.DeepEqual(gs, []uint64{2, 3, 4}) {
		t.Fatal(gs)
	}
	seqs := a.RecentSequences()
	if seqs[len(seqs)-1] != later {
		t.Fatal(seqs)
	}
	if _, ok := a.Persistence(); ok {
		t.Fatal("rollover not cleared")
	}
	attentionAtomic(t, a, func() error { return a.AcknowledgePersistence(503, 1, 4, true) }, ErrAttentionStale)
	// A previous acknowledgment cannot release a subsequent rollover.
	g := attentionBeginOK(t, a, 502).Generation
	attentionNoteOK(t, a, 502, g)
	attentionAtomic(t, a, func() error { return a.AcknowledgePersistence(503, 1, 4, true) }, ErrAttentionStale)
	if err := a.AcknowledgePersistence(503, 2, 5, true); err != nil {
		t.Fatal(err)
	}
	// Value-copy inspection cannot modify installed or pending state.
	notes[0].Fragment.Text = "mutated"
	transfer.Pending.Fragment.Text = "mutated"
	if strings.Contains(string(a.StateBytes()), "mutated") {
		t.Fatal("inspection aliases state")
	}
}

func TestAttentionLimitsRefuseAtomically(t *testing.T) {
	a := attentionFixture(t)
	seq, err := a.AddEvent(1, AttentionFragment{strings.Repeat("é", 256), 512}, true)
	if err != nil || seq != 1 {
		t.Fatal(seq, err)
	}
	attentionAtomic(t, a, func() error { _, e := a.AddEvent(24_000_100, AttentionFragment{"x", 513}, true); return e }, ErrAttentionRefused)
	attentionAtomic(t, a, func() error { _, e := a.AddEvent(2, attentionF(strings.Repeat("x", 513)), true); return e }, ErrAttentionRefused)
	for _, f := range []AttentionFragment{{"", 1}, {"x", 0}, {"\xff", 1}, {strings.Repeat("x", 8193), 1}, {"x", 8193}} {
		attentionAtomic(t, a, func() error { _, e := a.AddEvent(2, f, true); return e }, ErrAttentionInvalid)
	}
	if _, err = a.Prompt(24_000_001); err != nil {
		t.Fatal(err)
	}
	if !reflect.DeepEqual(a.RecentSequences(), []uint64{1}) {
		t.Fatal("TTL exact boundary expired")
	}
	a.Prompt(24_000_002)
	if len(a.RecentSequences()) != 0 {
		t.Fatal("over TTL retained")
	}
	attentionAtomic(t, a, func() error { _, e := a.Prompt(1); return e }, ErrAttentionInvalid)
	attentionAtomic(t, a, func() error { _, e := a.BeginNote(25_000_000); return e }, ErrAttentionRefused)
	// Count, byte and token eviction are independently exercised.
	for _, l := range []AttentionLimits{{100, 10, 10, 2, 1, 2, 2}, {100, 2, 10, 10, 1, 2, 2}, {100, 10, 2, 10, 1, 2, 2}} {
		b, e := NewAttentionContext(l, attentionF("S"), attentionF("P"))
		if e != nil {
			t.Fatal(e)
		}
		for i := uint64(1); i <= 3; i++ {
			attentionEventOK(t, b, i, "x")
		}
		if !reflect.DeepEqual(b.RecentSequences(), []uint64{2, 3}) {
			t.Fatal(b.RecentSequences())
		}
		s := attentionBeginOK(t, b, 3)
		attentionAtomic(t, b, func() error { return b.CompleteNote(200, s.Generation, AttentionFragment{"é", 3}) }, ErrAttentionRefused)
		attentionAtomic(t, b, func() error { return b.CompleteNote(200, s.Generation, AttentionFragment{"xxx", 2}) }, ErrAttentionRefused)
		attentionAtomic(t, b, func() error { return b.CompleteNote(200, s.Generation, AttentionFragment{"\xff", 1}) }, ErrAttentionInvalid)
		if e = b.CompleteNote(3, s.Generation, AttentionFragment{"é", 2}); e != nil {
			t.Fatal(e)
		}
	}
	// Constructor limits include finite caps on otherwise fixed tiers.
	valid := AttentionLimits{1, 1, 1, 1, 1, 1, 1}
	max := AttentionLimits{3_600_000_000, 32768, 32768, 256, 32, 2048, 2048}
	if _, e := NewAttentionContext(max, AttentionFragment{strings.Repeat("é", 4096), 8192}, attentionF("P")); e != nil {
		t.Fatal(e)
	}
	bads := []AttentionLimits{{}, {3_600_000_001, 1, 1, 1, 1, 1, 1}, {1, 32769, 1, 1, 1, 1, 1}, {1, 1, 32769, 1, 1, 1, 1}, {1, 1, 1, 257, 1, 1, 1}, {1, 1, 1, 1, 33, 1, 1}, {1, 1, 1, 1, 1, 2049, 1}, {1, 1, 1, 1, 1, 1, 2049}, {1, -1, 1, 1, 1, 1, 1}}
	for _, l := range bads {
		if _, e := NewAttentionContext(l, attentionF("S"), attentionF("P")); !errors.Is(e, ErrAttentionInvalid) {
			t.Fatal(l, e)
		}
	}
	for _, f := range []AttentionFragment{{"", 1}, {"S", 0}, {"\xff", 1}, {strings.Repeat("S", 8193), 1}, {"S", 8193}} {
		if _, e := NewAttentionContext(valid, f, attentionF("P")); e == nil {
			t.Fatal(f)
		}
		if _, e := NewAttentionContext(valid, attentionF("S"), f); e == nil {
			t.Fatal(f)
		}
	}
	var zero AttentionContext
	if _, e := zero.Prompt(0); !errors.Is(e, ErrAttentionInvalid) {
		t.Fatal(e)
	}
	var nilContext *AttentionContext
	if _, e := nilContext.AddEvent(0, attentionF("x"), true); !errors.Is(e, ErrAttentionInvalid) {
		t.Fatal(e)
	}
	// Token charges are supplied independently of UTF-8 bytes, without heuristic.
	a = attentionFixture(t)
	a.AddEvent(0, AttentionFragment{"é", 1}, true)
	p, _ := a.Prompt(0)
	if p.Text != "SYSTEM\nPRESENCE\né" || p.Tokens != 17 {
		t.Fatal(p)
	}
}

type attentionReplayInput struct {
	Now        uint64
	Op         string
	Fragment   AttentionFragment
	Completed  bool
	Generation uint64
	Oldest     uint64
	Success    bool
}
type attentionReplayOutput struct {
	Seq     uint64
	Summary AttentionSummary
	Prompt  AttentionFragment
	Error   string
	State   string
}

func attentionReplayApply(a *AttentionContext, in attentionReplayInput) (out attentionReplayOutput) {
	var err error
	switch in.Op {
	case "event":
		out.Seq, err = a.AddEvent(in.Now, in.Fragment, in.Completed)
	case "begin":
		out.Summary, err = a.BeginNote(in.Now)
	case "note":
		err = a.CompleteNote(in.Now, in.Generation, in.Fragment)
	case "ack":
		err = a.AcknowledgePersistence(in.Now, in.Oldest, in.Generation, in.Success)
	case "prompt":
		out.Prompt, err = a.Prompt(in.Now)
	default:
		panic("bad fixture op")
	}
	if err != nil {
		out.Error = err.Error()
	}
	out.State = string(a.StateBytes())
	return
}

func TestAttentionTwoHourReplay(t *testing.T) {
	a := attentionFixture(t)
	var trace []attentionReplayInput
	var expected []attentionReplayOutput
	run := func(in attentionReplayInput) attentionReplayOutput {
		trace = append(trace, in)
		out := attentionReplayApply(a, in)
		expected = append(expected, out)
		return out
	}
	// Same two-hour logical-time vector as Rust: one Hz, notes every 12s,
	// delayed across three more events. Exact acknowledgment inputs are recorded.
	for second := uint64(0); second < 7200; second++ {
		now := second * 1_000_000
		run(attentionReplayInput{Now: now, Op: "event", Fragment: attentionF("voice event\n"), Completed: true})
		if second%12 == 0 {
			out := run(attentionReplayInput{Now: now, Op: "begin"})
			if out.Error != "" {
				t.Fatal(out.Error)
			}
			for d := uint64(1); d <= 3; d++ {
				run(attentionReplayInput{Now: now + d, Op: "event", Fragment: attentionF("during note\n"), Completed: true})
			}
			run(attentionReplayInput{Now: now + 4, Op: "note", Generation: out.Summary.Generation, Fragment: attentionF("I kept the goal.\n")})
			if transfer, ok := a.Persistence(); ok {
				run(attentionReplayInput{Now: now + 5, Op: "ack", Oldest: transfer.Oldest.Generation, Generation: transfer.Pending.Generation, Success: true})
			}
		}
		out := run(attentionReplayInput{Now: now + 6, Op: "prompt"})
		if out.Error != "" || !strings.HasPrefix(out.Prompt.Text, "SYSTEM\nPRESENCE\n") || len(out.Prompt.Text) > 16+3*64+512 || out.Prompt.Tokens > 16+3*64+512 || len(out.State) > 10_000 {
			t.Fatalf("unbounded or invalid output at second %d", second)
		}
	}
	frozen, err := json.Marshal(trace)
	if err != nil {
		t.Fatal(err)
	}
	var recorded []attentionReplayInput
	if err = json.Unmarshal(frozen, &recorded); err != nil {
		t.Fatal(err)
	}
	replay := attentionFixture(t)
	for i, in := range recorded {
		got := attentionReplayApply(replay, in)
		if !reflect.DeepEqual(got, expected[i]) {
			t.Fatalf("transition/prompt-byte replay mismatch at %d", i)
		}
	}
	if !bytes.Equal(a.StateBytes(), replay.StateBytes()) {
		t.Fatal("final state differs")
	}
}

func ExampleAttentionContext() {
	a, _ := NewAttentionContext(AttentionLimits{24_000_000, 512, 512, 24, 1, 64, 64}, attentionF("System\n"), attentionF("Here\n"))
	a.AddEvent(0, attentionF("Goal: explore\n"), true)
	summary, _ := a.BeginNote(1) // Caller may generate the note asynchronously.
	a.AddEvent(2, attentionF("New observation\n"), true)
	a.CompleteNote(3, summary.Generation, attentionF("Exploring\n"))
	next, _ := a.BeginNote(4)
	a.CompleteNote(5, next.Generation, attentionF("Still exploring\n"))
	transfer, ok := a.Persistence()
	fmt.Println(ok, transfer.Oldest.Fragment.Text == "Exploring\n")
	// Persist transfer.Oldest externally, then and ONLY after durable success:
	a.AcknowledgePersistence(6, transfer.Oldest.Generation, transfer.Pending.Generation, true)
	prompt, _ := a.Prompt(7)
	fmt.Print(prompt.Text)
	// Output:
	// true true
	// System
	// Here
	// Still exploring
}
