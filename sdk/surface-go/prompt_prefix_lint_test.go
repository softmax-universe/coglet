package surface

import (
	"crypto/sha256"
	"testing"
)

func TestPromptPrefixLintFirstSeedSilent(t *testing.T) {
	for _, system := range []string{"", "system", "\x00\xff"} {
		t.Run(system, func(t *testing.T) {
			var zero PromptPrefixState
			next, warning := ObservePromptPrefix(zero, &system, true)
			if warning != nil || next == zero || !next.present || next.digest != sha256.Sum256([]byte(system)) {
				t.Fatalf("first acceptance = (%+v, %+v)", next, warning)
			}
			repeated, warning := ObservePromptPrefix(next, &system, true)
			if repeated != next || warning != nil {
				t.Fatal("unchanged acceptance altered baseline or warned")
			}
		})
	}
}

func TestPromptPrefixLintVolatileTailsDoNotWarn(t *testing.T) {
	p := PlanningPrompt{
		Identity: "planner", Instructions: "Use the kit.", Kit: []string{"walk", "look"},
		ReplySchema:  PlanningObject(map[string]PlanningJSON{"type": PlanningString("object")}),
		Observations: PlanningString("old observation"), Events: PlanningString("old event"),
		Goals: PlanningString("old goal"), Program: PlanningString("old program"),
	}
	system, user := p.Build()
	state, _ := ObservePromptPrefix(PromptPrefixState{}, &system, true)
	p.Observations = PlanningString("new observation")
	p.Events = PlanningString("new event")
	p.Goals = PlanningString("new goal")
	p.Program = PlanningString("new program")
	newSystem, newUser := p.Build()
	if system != newSystem || user == newUser {
		t.Fatal("fixture must change user tails but preserve system bytes")
	}
	next, warning := ObservePromptPrefix(state, &newSystem, true)
	if next != state || warning != nil {
		t.Fatal("volatile user tails changed the baseline or warned")
	}
}

func TestPromptPrefixLintKitSchemaBytesWarnWithExactSHA256(t *testing.T) {
	// Equal kit sets with different order and semantically equal JSON spellings
	// remain different byte strings. The lint must not parse or canonicalize them.
	a := `{"kit":["walk","look"],"reply_schema":{"type":"object"}}`
	cases := map[string]string{
		"kit order":       `{"kit":["look","walk"],"reply_schema":{"type":"object"}}`,
		"schema":          `{"kit":["walk","look"],"reply_schema":{"type":"array"}}`,
		"schema spelling": `{"kit":["walk","look"],"reply_schema":{ "type":"object"}}`,
	}
	state, _ := ObservePromptPrefix(PromptPrefixState{}, &a, true)
	for name, b := range cases {
		t.Run(name, func(t *testing.T) {
			next, warning := ObservePromptPrefix(state, &b, true)
			want := PromptPrefixWarning{PreviousSHA256: sha256.Sum256([]byte(a)), CurrentSHA256: sha256.Sum256([]byte(b))}
			if warning == nil || *warning != want || next.digest != want.CurrentSHA256 || !next.present {
				t.Fatalf("change = (%+v, %+v), want %+v", next, warning, want)
			}
			if b != cases[name] {
				t.Fatal("system mutated")
			}
		})
	}
}

func TestPromptPrefixLintTransitions(t *testing.T) {
	for _, sequence := range []string{"ABB", "ABA"} {
		t.Run(sequence, func(t *testing.T) {
			var state PromptPrefixState
			for i := range sequence {
				system := sequence[i : i+1]
				next, warning := ObservePromptPrefix(state, &system, true)
				changed := i > 0 && sequence[i] != sequence[i-1]
				if (warning != nil) != changed {
					t.Fatalf("step %d: warning = %+v, changed = %v", i, warning, changed)
				}
				if changed && (warning.PreviousSHA256 != state.digest || warning.CurrentSHA256 != sha256.Sum256([]byte(system))) {
					t.Fatalf("step %d: wrong transition digests", i)
				}
				if next.digest != sha256.Sum256([]byte(system)) {
					t.Fatalf("step %d: baseline did not advance", i)
				}
				state = next
			}
		})
	}
}

func TestPromptPrefixLintRejectedMissingSystemPreserveState(t *testing.T) {
	a, b := "A", "B"
	seeded, _ := ObservePromptPrefix(PromptPrefixState{}, &a, true)
	for _, state := range []PromptPrefixState{{}, seeded} {
		for _, input := range []struct {
			system   *string
			accepted bool
		}{{&b, false}, {nil, true}, {nil, false}} {
			next, warning := ObservePromptPrefix(state, input.system, input.accepted)
			if next != state || warning != nil {
				t.Fatal("rejected or missing system altered state or warned")
			}
		}
	}
	unchanged, warning := ObservePromptPrefix(seeded, &a, true)
	if unchanged != seeded || warning != nil {
		t.Fatal("rejected B must leave A as baseline")
	}
}

func TestPromptPrefixLintWhitespaceUnicodeByteChanges(t *testing.T) {
	for _, pair := range [][2]string{
		{"prefix", "prefix "}, {"\r\n", "\n"}, {"é", "e\u0301"}, {"é", "É"},
		{`{"x":"é"}`, `{"x":"\u00e9"}`}, {"", "\x00"}, {"\xff", "\xfe"},
	} {
		state, _ := ObservePromptPrefix(PromptPrefixState{}, &pair[0], true)
		next, warning := ObservePromptPrefix(state, &pair[1], true)
		want := PromptPrefixWarning{PreviousSHA256: sha256.Sum256([]byte(pair[0])), CurrentSHA256: sha256.Sum256([]byte(pair[1]))}
		if warning == nil || *warning != want || next.digest != want.CurrentSHA256 {
			t.Fatalf("byte change %q -> %q: (%+v, %+v), want %+v", pair[0], pair[1], next, warning, want)
		}
	}
}

func TestPromptPrefixLintCopiedStateIndependentStreams(t *testing.T) {
	a, b, c := "A", "B", "C"
	original, _ := ObservePromptPrefix(PromptPrefixState{}, &a, true)
	left, right := original, original
	left, warning := ObservePromptPrefix(left, &b, true)
	if warning == nil || original != right || left == right {
		t.Fatal("left stream affected copied baseline")
	}
	right, warning = ObservePromptPrefix(right, &c, true)
	if warning == nil || warning.PreviousSHA256 != sha256.Sum256([]byte(a)) || right == left {
		t.Fatal("right stream did not independently transition from A")
	}
	if same, warning := ObservePromptPrefix(original, &a, true); same != original || warning != nil {
		t.Fatal("original baseline was mutated")
	}
	// Comparable values can be used directly as map keys; no pointer custody.
	if len(map[PromptPrefixState]bool{original: true, left: true, right: true}) != 3 {
		t.Fatal("independent states collapsed")
	}
}
