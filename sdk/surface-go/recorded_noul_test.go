package surface_test

import (
	"bytes"
	"fmt"
	"strings"
	"testing"

	surface "github.com/softmax-universe/coglet/sdk/surface-go"
)

// Exact compact sorted-key shape emitted by decide.rs result_json().to_string(),
// including the host's u64 usage (not floats or a provider response).
const recordedNoulHost = `{"answers":{"interrupt":{"kind":"noul","noul":800000}},"usage":{"cost_microunits":18446744073709551615,"input_tokens":9007199254740993}}`

func TestRecordedNoulHostReplayRawScreen(t *testing.T) {
	for _, p := range []surface.Millionths{0, 1, 499999, 500000, 799999, 800000, 800001, 1000000} {
		raw := []byte(strings.Replace(recordedNoulHost, "800000", fmt.Sprint(p), 1))
		original := bytes.Clone(raw)
		for _, threshold := range []surface.Millionths{0, 500000, 800000, 1000000} {
			for replay := 0; replay < 10; replay++ {
				want := surface.ScreenNoul(&p, nil, threshold)
				if got := surface.ScreenRecordedNoul(raw, "interrupt", nil, threshold); got != want {
					t.Fatalf("p=%d threshold=%d: %s != %s", p, threshold, got, want)
				}
			}
		}
		if !bytes.Equal(raw, original) {
			t.Fatal("mutated bytes")
		}
	}
}

func TestRecordedNoulMalformedRefuses(t *testing.T) {
	replace := func(old, new string) string { return strings.Replace(recordedNoulHost, old, new, 1) }
	cases := map[string]string{
		"empty": "", "null": "null", "array": "[]", "trailing": recordedNoulHost + `{}`,
		"missing selected":         replace(`"interrupt"`, `"other"`),
		"missing kind":             replace(`"kind":"noul",`, ``),
		"wrong kind":               replace(`"kind":"noul"`, `"kind":"choice"`),
		"missing noul":             replace(`,"noul":800000`, ``),
		"extra selected field":     replace(`"kind":"noul"`, `"kind":"noul","confidence":1000000`),
		"extra root":               replace(`"answers":`, `"id":"invented","answers":`),
		"missing usage":            `{"answers":{"interrupt":{"kind":"noul","noul":800000}}}`,
		"extra usage":              replace(`"cost_microunits":`, `"other":0,"cost_microunits":`),
		"missing tokens":           replace(`,"input_tokens":9007199254740993`, ``),
		"empty answers":            `{"answers":{},"usage":{"cost_microunits":0,"input_tokens":0}}`,
		"backend envelope":         `{"error":"backend"}`,
		"duplicate root":           replace(`"answers":`, `"answers":{},"answers":`),
		"duplicate selected":       replace(`"interrupt":`, `"interrupt":{},"interrupt":`),
		"escaped duplicate":        replace(`"interrupt":`, `"interr\u0075pt":{},"interrupt":`),
		"duplicate selected field": replace(`"noul":800000`, `"noul":0,"noul":800000`),
		"duplicate usage":          replace(`"cost_microunits":`, `"cost_microunits":0,"cost_microunits":`),
		"bool kind":                replace(`"kind":"noul"`, `"kind":true`),
		"bad utf8":                 replace(`interrupt`, string([]byte{255})),
		"high surrogate":           replace(`interrupt`, `\ud800`),
		"low surrogate":            replace(`interrupt`, `\udc00`),
		"wrong pair":               replace(`interrupt`, `\ud800\u0041`),
	}
	for _, n := range []string{"-1", "1000001", "18446744073709551616", "9007199254740993", "800000.0", "8e5", "true", "false", "null", `"800000"`, "NaN", "Infinity", "1e999"} {
		cases["probability "+n] = replace(`800000`, n)
	}
	for _, n := range []string{"-1", "18446744073709551616", "9007199254740993.0", "9e5", "true", "null", `"0"`} {
		cases["usage "+n] = replace(`9007199254740993`, n)
	}
	for name, raw := range cases {
		t.Run(name, func(t *testing.T) {
			if got := surface.ScreenRecordedNoul([]byte(raw), "interrupt", nil, 0); got != surface.NoulScreenMalformed {
				t.Fatalf("got %s", got)
			}
		})
	}
}

func TestRecordedNoulMixedHostAnswersAndNoPartial(t *testing.T) {
	// Score probabilities are keyed by original level labels, not ordinals.
	raw := `{"answers":{"app":{"choice":"mail","confidence":900000,"kind":"choice","probabilities":{"mail":600000,"music":400000}},"interrupt":{"kind":"noul","noul":800000},"risk":{"confidence":1000000,"kind":"score","probabilities":{"high":0,"low":1000000},"score":0}},"usage":{"cost_microunits":0,"input_tokens":0}}`
	if got := surface.ScreenRecordedNoul([]byte(raw), "interrupt", nil, 800000); got != surface.NoulScreenProceed {
		t.Fatal(got)
	}
	for _, bad := range []string{
		strings.Replace(raw, `"score":0`, `"score":2`, 1),
		strings.Replace(raw, `"choice":"mail"`, `"choice":"unknown"`, 1),
		strings.Replace(raw, `"mail":600000`, `"mail":599999`, 1),
		strings.Replace(raw, `"mail":600000`, `"mail":0,"mail":600000`, 1),
		strings.Replace(raw, `"kind":"score"`, `"kind":"box"`, 1),
	} {
		if got := surface.ScreenRecordedNoul([]byte(bad), "interrupt", nil, 0); got != surface.NoulScreenMalformed {
			t.Fatal("partial selection:", got)
		}
	}
	if got := surface.ScreenRecordedNoul([]byte(raw), "app", nil, 0); got != surface.NoulScreenMalformed {
		t.Fatal(got)
	}
}

type recordedNoulPoisonError struct{}

func (recordedNoulPoisonError) Error() string { panic("must not inspect backend error") }

func TestRecordedNoulPrecedenceAndBounds(t *testing.T) {
	if got := surface.ScreenRecordedNoul(nil, "", recordedNoulPoisonError{}, -1); got != surface.NoulScreenInvalidThreshold {
		t.Fatal(got)
	}
	if got := surface.ScreenRecordedNoul(nil, "", recordedNoulPoisonError{}, 0); got != surface.NoulScreenBackendError {
		t.Fatal(got)
	}
	for _, q := range []string{"", "absent", strings.Repeat("é", 129), string([]byte{255})} {
		if got := surface.ScreenRecordedNoul([]byte(recordedNoulHost), q, nil, 0); got != surface.NoulScreenMalformed {
			t.Fatal(got)
		}
	}
	// Exactly 1 MiB with harmless whitespace is accepted; one byte more refuses.
	padded := append([]byte(recordedNoulHost), bytes.Repeat([]byte(" "), 1048576-len(recordedNoulHost))...)
	if got := surface.ScreenRecordedNoul(padded, "interrupt", nil, 0); got != surface.NoulScreenProceed {
		t.Fatal(got)
	}
	if got := surface.ScreenRecordedNoul(append(padded, ' '), "interrupt", nil, 0); got != surface.NoulScreenMalformed {
		t.Fatal(got)
	}
	for _, n := range []int{32, 33} {
		var parts []string
		for i := 0; i < n; i++ {
			parts = append(parts, fmt.Sprintf(`"q%d":{"kind":"noul","noul":1}`, i))
		}
		raw := `{"answers":{` + strings.Join(parts, ",") + `},"usage":{"cost_microunits":0,"input_tokens":0}}`
		want := surface.NoulScreenProceed
		if n == 33 {
			want = surface.NoulScreenMalformed
		}
		if got := surface.ScreenRecordedNoul([]byte(raw), "q0", nil, 0); got != want {
			t.Fatal(n, got)
		}
	}
	for _, raw := range []string{
		strings.Replace(recordedNoulHost, `800000`, `{"a":{"a":{"a":{"a":0}}}}`, 1),
		strings.Replace(recordedNoulHost, `interrupt`, strings.Repeat("x", 257), 1),
		strings.Replace(recordedNoulHost, `interrupt`, strings.Repeat("x", 104857), 1),
	} {
		if got := surface.ScreenRecordedNoul([]byte(raw), "interrupt", nil, 0); got != surface.NoulScreenMalformed {
			t.Fatal(got)
		}
	}
}

func TestRecordedNoulUnicodeExactLabels(t *testing.T) {
	for _, q := range []string{"�", "🚀", "é", "e\u0301", strings.Repeat("é", 128), `\ud800`} {
		// Quoted Go strings encode the backslash case as literal text, not a surrogate.
		label := fmt.Sprintf("%q", q)
		if q == "🚀" {
			label = `"\ud83d\ude80"`
		}
		raw := strings.Replace(recordedNoulHost, `"interrupt"`, label, 1)
		if got := surface.ScreenRecordedNoul([]byte(raw), q, nil, 800000); got != surface.NoulScreenProceed {
			t.Fatal(q, got)
		}
	}
}

func ExampleScreenRecordedNoul() {
	// Offline host result bytes; caller separately correlates the original request.
	recorded := []byte(`{"answers":{"interrupt":{"kind":"noul","noul":800000}},"usage":{"cost_microunits":0,"input_tokens":0}}`)
	switch surface.ScreenRecordedNoul(recorded, "interrupt", nil, 800000) {
	case surface.NoulScreenProceed:
		fmt.Println("proceed recommendation; recheck grants and legality")
	case surface.NoulScreenNegative:
		fmt.Println("skip downstream call")
	default:
		fmt.Println("explicit caller-owned fallback")
	}
	// Output: proceed recommendation; recheck grants and legality
}
