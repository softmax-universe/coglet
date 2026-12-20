package surface

import (
	"errors"
	"math"
	"testing"
)

func TestNoulScreenAnswerBoundaries(t *testing.T) {
	for _, tc := range []struct {
		name string
		p    Millionths
		want NoulScreenDecision
	}{
		{"minus_one", -1, NoulScreenMalformed},
		{"zero", 0, NoulScreenNegative},
		{"one_million", 1_000_000, NoulScreenProceed},
		{"over_one_million", 1_000_001, NoulScreenMalformed},
		{"min_int64", Millionths(math.MinInt64), NoulScreenMalformed},
		{"max_int64", Millionths(math.MaxInt64), NoulScreenMalformed},
	} {
		t.Run(tc.name, func(t *testing.T) {
			before := tc.p
			if got := ScreenNoul(&tc.p, nil, 800_000); got != tc.want {
				t.Fatalf("ScreenNoul(%d) = %q, want %q", tc.p, got, tc.want)
			}
			if tc.p != before {
				t.Fatal("screen mutated answer")
			}
		})
	}
}

func TestNoulScreenThresholdBoundsAndInclusiveEquality(t *testing.T) {
	for _, threshold := range []Millionths{-1, 0, 1, 499_999, 500_000, 800_000, 1_000_000, 1_000_001, Millionths(math.MinInt64), Millionths(math.MaxInt64)} {
		for _, p := range []Millionths{0, 1, 499_999, 500_000, 799_999, 800_000, 800_001, 999_999, 1_000_000} {
			want := NoulScreenProceed
			if threshold < 0 || threshold > 1_000_000 {
				want = NoulScreenInvalidThreshold
			} else if p < threshold {
				want = NoulScreenUncertain
				if p < 500_000 {
					want = NoulScreenNegative
				}
			}
			if got := ScreenNoul(&p, nil, threshold); got != want {
				t.Errorf("p=%d threshold=%d: got %q, want %q", p, threshold, got, want)
			}
		}
	}
	for _, p := range []Millionths{0, 499_999, 500_000, 800_000, 1_000_000} {
		if got := ScreenNoul(&p, nil, p); got != NoulScreenProceed {
			t.Errorf("equality at %d must proceed, got %q", p, got)
		}
	}
}

type noulScreenPoisonError struct{}

func (noulScreenPoisonError) Error() string { panic("screen must not inspect backend error") }

func TestNoulScreenNilBackendErrorAndValidationPrecedence(t *testing.T) {
	good, bad := Millionths(1_000_000), Millionths(-1)
	for _, tc := range []struct {
		name      string
		answer    *Millionths
		err       error
		threshold Millionths
		want      NoulScreenDecision
	}{
		{"nil", nil, nil, 0, NoulScreenMalformed},
		{"nil_and_error", nil, errors.New("backend unavailable"), 0, NoulScreenBackendError},
		{"valid_and_error", &good, noulScreenPoisonError{}, 0, NoulScreenBackendError},
		{"malformed_and_error", &bad, noulScreenPoisonError{}, 0, NoulScreenBackendError},
		{"invalid_threshold_first", nil, noulScreenPoisonError{}, -1, NoulScreenInvalidThreshold},
		{"invalid_threshold_valid_answer", &good, nil, 1_000_001, NoulScreenInvalidThreshold},
	} {
		t.Run(tc.name, func(t *testing.T) {
			if got := ScreenNoul(tc.answer, tc.err, tc.threshold); got != tc.want {
				t.Fatalf("got %q, want %q", got, tc.want)
			}
		})
	}
}

func TestNoulScreenRawProbabilityNotCertainty(t *testing.T) {
	for _, p := range []Millionths{0, 1, 100_000, 499_999} {
		if got := ScreenNoul(&p, nil, 800_000); got != NoulScreenNegative {
			t.Errorf("low P(true)=%d must not pass through confident-false routing: %q", p, got)
		}
	}
	for _, p := range []Millionths{500_000, 500_001, 799_999} {
		if got := ScreenNoul(&p, nil, 800_000); got != NoulScreenUncertain {
			t.Errorf("below-threshold nonnegative P(true)=%d: %q", p, got)
		}
	}
}

func TestNoulScreenDeterministicReplayAndNoEffect(t *testing.T) {
	// Caller-owned effects exist but cannot be supplied to this pure API. Even a
	// proceed result does not execute them; only a later explicit caller branch can.
	effects := 0
	expensive := func() { effects++ }
	fallback := func() { effects++ }
	_ = expensive
	_ = fallback
	var zero NoulScreenDecision
	if zero == NoulScreenProceed {
		t.Fatal("zero decision must not proceed")
	}
	inputs := []Millionths{-1, 0, 499_999, 500_000, 799_999, 800_000, 1_000_000, 1_000_001}
	want := []NoulScreenDecision{NoulScreenMalformed, NoulScreenNegative, NoulScreenNegative, NoulScreenUncertain, NoulScreenUncertain, NoulScreenProceed, NoulScreenProceed, NoulScreenMalformed}
	for replay := 0; replay < 100; replay++ {
		for i, p := range inputs {
			if got := ScreenNoul(&p, nil, 800_000); got != want[i] {
				t.Fatalf("replay %d index %d: %q != %q", replay, i, got, want[i])
			}
			if p != inputs[i] {
				t.Fatal("answer mutated")
			}
		}
		if got := ScreenNoul(nil, nil, 800_000); got != NoulScreenMalformed {
			t.Fatal(got)
		}
		if got := ScreenNoul(nil, noulScreenPoisonError{}, 800_000); got != NoulScreenBackendError {
			t.Fatal(got)
		}
	}
	if effects != 0 {
		t.Fatalf("screen caused %d effects", effects)
	}
	// Explicit independent authority remains necessary, even after proceeding.
	p := Millionths(1_000_000)
	applicationAuthorized := false
	if ScreenNoul(&p, nil, 800_000) == NoulScreenProceed && applicationAuthorized {
		expensive()
	}
	if effects != 0 {
		t.Fatal("screen bypassed application authority")
	}
}

func TestNoulScreenConcurrentIndependentReplay(t *testing.T) {
	for i := 0; i < 16; i++ {
		t.Run("independent", func(t *testing.T) {
			t.Parallel()
			p := Millionths(800_000)
			for replay := 0; replay < 100; replay++ {
				if ScreenNoul(&p, nil, 800_000) != NoulScreenProceed {
					t.Fatal("nondeterministic screen")
				}
			}
		})
	}
}
