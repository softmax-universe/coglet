package surface

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"strings"
	"testing"
)

func watchRun(t *testing.T, expr, obs, prev string, limit uint64) ([]byte, error) {
	t.Helper()
	var old []byte
	if prev != "" {
		old = []byte(prev)
	}
	return EvaluateWatchExpr([]byte(expr), []byte(obs), old, nil, limit)
}
func TestWatchExprJSONStringScalars(t *testing.T) {
	for _, tc := range []struct {
		raw   string
		valid bool
	}{
		{`"\ud800"`, false}, {`"\udfff"`, false},
		{`"\ud800x"`, false}, {`"\ud800\u0041"`, false},
		{`"\uD83D\uDE00"`, true}, {`"\\ud800"`, true},
		{`"�"`, true}, {string([]byte{'"', 0xff, '"'}), false},
	} {
		t.Run(fmt.Sprintf("%q", tc.raw), func(t *testing.T) {
			got, err := watchRun(t, `{"op":"Read","pointer":""}`, tc.raw, "", 100)
			if tc.valid {
				if err != nil || !json.Valid(got) {
					t.Fatalf("%s %v", got, err)
				}
			} else if got != nil || !errors.Is(err, ErrWatchExprInvalid) {
				t.Fatalf("want invalid without output, got %s %v", got, err)
			}
		})
	}
}

func TestWatchExprSharedCorpus(t *testing.T) {
	raw, err := os.ReadFile("../fast-loop/tests/fixtures/exprs.json")
	if err != nil {
		t.Fatal(err)
	}
	var cases []struct {
		Name                        string
		Observation, Expr, Expected json.RawMessage
		Invalid                     bool
	}
	if err := json.Unmarshal(raw, &cases); err != nil {
		t.Fatal(err)
	}
	if len(cases) < 13 {
		t.Fatal("corpus truncated")
	}
	for _, c := range cases {
		t.Run(c.Name, func(t *testing.T) {
			expr, obs := bytes.Clone(c.Expr), bytes.Clone(c.Observation)
			got, err := EvaluateWatchExpr(expr, obs, nil, nil, 100000)
			if c.Invalid {
				if !errors.Is(err, ErrWatchExprInvalid) {
					t.Fatalf("expected invalid, got %s %v", got, err)
				}
			} else {
				if err != nil {
					t.Fatal(err)
				}
				var a, b any
				json.Unmarshal(got, &a)
				json.Unmarshal(c.Expected, &b)
				aa, _ := json.Marshal(a)
				bb, _ := json.Marshal(b)
				if !bytes.Equal(aa, bb) {
					t.Fatalf("got %s want %s", got, c.Expected)
				}
			}
			if !bytes.Equal(expr, c.Expr) || !bytes.Equal(obs, c.Observation) {
				t.Fatal("mutated inputs")
			}
			again, e := EvaluateWatchExpr(expr, obs, nil, nil, 100000)
			if !bytes.Equal(got, again) || fmt.Sprint(err) != fmt.Sprint(e) {
				t.Fatal("nondeterministic")
			}
		})
	}
}
func TestWatchExprMissingKernel(t *testing.T) {
	got, err := watchRun(t, `{"op":"Call","name":"distance","args":[]}`, `{}`, "", 100)
	var missing WatchExprMissingKernel
	if got != nil || !errors.As(err, &missing) || missing != "distance" {
		t.Fatalf("%s %v", got, err)
	}
	expr := []byte(`{"op":"Call","name":"identity","args":[{"op":"Read","pointer":""}]}`)
	obs := []byte(`{"n":2}`)
	before := bytes.Clone(obs)
	registry := map[string]WatchExprKernel{"identity": func(args []json.RawMessage, b *WatchExprBudget) (json.RawMessage, error) {
		if err := b.Charge(1); err != nil {
			return nil, err
		}
		return args[0], nil
	}}
	got, err = EvaluateWatchExpr(expr, obs, nil, registry, 100)
	if err != nil || string(got) != `{"n":2}` {
		t.Fatalf("%s %v", got, err)
	}
	registry["identity"] = func(args []json.RawMessage, b *WatchExprBudget) (json.RawMessage, error) {
		args[0][0] = '!'
		return nil, ErrWatchExprInvalid
	}
	got, err = EvaluateWatchExpr(expr, obs, nil, registry, 100)
	if got != nil || err == nil || !bytes.Equal(obs, before) {
		t.Fatal("failure mutated input or returned output")
	}
}
func TestWatchExprChangedWithoutPrevious(t *testing.T) {
	expr := `{"op":"Changed","expr":{"op":"Read","pointer":"/missing"}}`
	got, err := watchRun(t, expr, `{}`, "", 1)
	if err != nil || string(got) != "false" {
		t.Fatalf("%s %v", got, err)
	}
	expr = `{"op":"Changed","expr":{"op":"Read","pointer":""}}`
	for _, tc := range []struct{ old, want string }{{"null", "true"}, {"{}", "false"}} {
		got, err := watchRun(t, expr, `{}`, tc.old, 100)
		if err != nil || string(got) != tc.want {
			t.Fatalf("%s %v", got, err)
		}
	}
}
func TestWatchExprBudgetAndDepth(t *testing.T) {
	expr := `{"op":"Read","pointer":"/x"}`
	// eval node + pointer bytes + value node + string bytes = 7.
	for limit := uint64(0); limit < 7; limit++ {
		got, err := watchRun(t, expr, `{"x":"abc"}`, "", limit)
		if got != nil || !errors.Is(err, ErrWatchExprExhausted) {
			t.Fatalf("budget %d: %s %v", limit, got, err)
		}
	}
	if got, err := watchRun(t, expr, `{"x":"abc"}`, "", 7); err != nil || string(got) != `"abc"` {
		t.Fatalf("%s %v", got, err)
	}
	base := `{"op":"Literal","value":true}`
	for i := 0; i < WatchExprMaxDepth; i++ {
		base = `{"op":"Not","expr":` + base + `}`
	}
	if _, err := watchRun(t, base, `{}`, "", 1000); err != nil {
		t.Fatal(err)
	}
	if _, err := watchRun(t, `{"op":"Not","expr":`+base+`}`, `{}`, "", 1000); !errors.Is(err, ErrWatchExprInvalid) {
		t.Fatalf("depth: %v", err)
	}
	// Value nesting is independently bounded, including kernel output.
	for _, n := range []int{64, 65} {
		v := strings.Repeat("[", n) + "0" + strings.Repeat("]", n)
		_, err := watchRun(t, `{"op":"Literal","value":`+v+`}`, `{}`, "", 1000)
		if (err == nil) != (n == 64) {
			t.Fatalf("value depth %d: %v", n, err)
		}
	}
	for _, over := range []int{0, 1} {
		e := `{"op":"Literal","value":true}`
		obs := `{}` + strings.Repeat(" ", WatchExprMaxInputBytes-len(e)-2+over)
		_, err := watchRun(t, e, obs, "", 10)
		if (err == nil) != (over == 0) {
			t.Fatalf("input %d: %v", over, err)
		}
		value := strings.Repeat("a", WatchExprMaxOutputBytes-2+over)
		_, err = watchRun(t, `{"op":"Literal","value":"`+value+`"}`, `{}`, "", 100000)
		if (err == nil) != (over == 0) {
			t.Fatalf("output %d: %v", over, err)
		}
	}
	// Expr: 3 nodes; observation: array root plus elements.
	for _, over := range []int{0, 1} {
		n := WatchExprMaxNodes - 4 + over
		obs := "[" + strings.Repeat("0,", n-1) + "0]"
		_, err := watchRun(t, `{"op":"Literal","value":true}`, obs, "", 10)
		if (err == nil) != (over == 0) {
			t.Fatalf("nodes %d: %v", over, err)
		}
	}
	if _, err := watchRun(t, `{"op":"Literal","value":0}`, `{}`, "", WatchExprMaxOperations); err != nil {
		t.Fatal(err)
	}
	if _, err := watchRun(t, `{"op":"Literal","value":0}`, `{}`, "", WatchExprMaxOperations+1); !errors.Is(err, ErrWatchExprExhausted) {
		t.Fatal(err)
	}
}
func TestWatchExprTruthAndIntegers(t *testing.T) {
	cases := []struct{ e, want string }{
		{`{"op":"All","exprs":[]}`, `true`}, {`{"op":"Any","exprs":[]}`, `false`},
		{`{"op":"Not","expr":{"op":"Literal","value":0}}`, ""},
		{`{"op":"Not","expr":{"op":"Literal","value":""}}`, ""},
		{`{"op":"Not","expr":{"op":"Literal","value":[]}}`, ""},
		{`{"op":"Eq","left":{"op":"Literal","value":true},"right":{"op":"Literal","value":1}}`, `false`},
		{`{"op":"Eq","left":{"op":"Literal","value":-0},"right":{"op":"Literal","value":0}}`, ""},
		{`{"op":"Literal","value":18446744073709551615}`, `18446744073709551615`},
		{`{"op":"Literal","value":18446744073709551616}`, ""},
		{`{"op":"Literal","value":-9223372036854775809}`, ""},
		{`{"op":"Literal","value":1.0}`, ""},
		{`{"op":"Lt","left":{"op":"Literal","value":9223372036854775808},"right":{"op":"Literal","value":0}}`, ""},
		{`{"op":"Any","exprs":[{"op":"Literal","value":true},{"op":"Call","name":"absent","args":[]}]}`, `true`},
		{`{"op":"Read","pointer":"/a~1b/~0/0"}`, `7`},
		{`{"op":"Read","pointer":"/a~1b/~0/00"}`, ""},
	}
	for _, c := range cases {
		got, err := watchRun(t, c.e, `{"a/b":{"~":[7]}}`, "", 10000)
		if c.want == "" {
			if !errors.Is(err, ErrWatchExprInvalid) || got != nil {
				t.Fatalf("%s: %s %v", c.e, got, err)
			}
		} else if err != nil || string(got) != c.want {
			t.Fatalf("%s: %s %v", c.e, got, err)
		}
	}
}
func TestWatchExprStrictAST(t *testing.T) {
	for _, expr := range []string{`{"op":"Literal"}`, `{"op":"Literal","value":1,"extra":2}`, `{"op":"Literal","op":"Literal","value":1}`, `{"op":"Act"}`, `{"op":"All","exprs":[{"op":"Act"}]}`, `{"op":"Read","pointer":3}`, `{"op":"Literal","value":null} {}`} {
		if _, err := watchRun(t, expr, `{}`, "", 1000); !errors.Is(err, ErrWatchExprInvalid) {
			t.Fatalf("%s: %v", expr, err)
		}
	}
}

func TestWatchExprReferenceRefusals(t *testing.T) {
	filter := `{"op":"Filter","list":{"op":"Literal","value":0},"predicate":{"op":"Literal","value":true}}`
	for _, limit := range []uint64{2, 3, 4} {
		got, err := watchRun(t, filter, `{}`, "", limit)
		want := ErrWatchExprExhausted
		if limit == 4 {
			want = ErrWatchExprInvalid
		}
		if got != nil || !errors.Is(err, want) {
			t.Fatalf("Filter budget %d: %s %v", limit, got, err)
		}
	}
	for _, value := range []string{`"\ud800"`, `"\udfff"`, `"\ud800x"`, `"\ud800\ud800"`} {
		got, err := watchRun(t, `{"op":"Literal","value":`+value+`}`, `{}`, "", 1000)
		if got != nil || !errors.Is(err, ErrWatchExprInvalid) {
			t.Fatalf("surrogate: %s %v", got, err)
		}
	}
	for _, value := range []string{`"\ud83d\ude00"`, `"�"`, `"\\ud800"`} {
		if _, err := watchRun(t, `{"op":"Literal","value":`+value+`}`, `{}`, "", 1000); err != nil {
			t.Fatal(err)
		}
	}
	expr := []byte(`{"op":"Lt","left":{"op":"Literal","value":true},"right":{"op":"Call","name":"right","args":[]}}`)
	called := false
	registry := map[string]WatchExprKernel{"right": func(_ []json.RawMessage, _ *WatchExprBudget) (json.RawMessage, error) {
		called = true
		return json.RawMessage(`0`), nil
	}}
	got, err := EvaluateWatchExpr(expr, []byte(`{}`), nil, registry, 1000)
	if got != nil || !errors.Is(err, ErrWatchExprInvalid) || called {
		t.Fatalf("Lt refusal order: %s %v called=%v", got, err, called)
	}
}

func ExampleEvaluateWatchExpr() {
	result, err := EvaluateWatchExpr([]byte(`{"op":"Lt","left":{"op":"Read","pointer":"/me/hunger"},"right":{"op":"Literal","value":3}}`), []byte(`{"me":{"hunger":2}}`), nil, nil, 1000)
	fmt.Println(string(result), err)
	// Output: true <nil>
}
