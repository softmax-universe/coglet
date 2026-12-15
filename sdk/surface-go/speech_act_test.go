package surface

import (
	"bytes"
	"encoding/hex"
	"errors"
	"go/parser"
	"go/token"
	"math"
	"os"
	"reflect"
	"strconv"
	"strings"
	"testing"

	"github.com/softmax-universe/coglet/sdk/surface-go/codec"
)

func speechActFixture() SpeechActEnvelope {
	return SpeechActEnvelope{
		Performative: SpeechActRequest, CorrelationID: strings.Repeat("ab", 16),
		Sender: "coglet:" + strings.Repeat("01", 32), Recipient: "coglet:" + strings.Repeat("fe", 32),
		Payload: map[string]any{},
	}
}

func speechActMap(e SpeechActEnvelope) map[string]any {
	return map[string]any{"performative": string(e.Performative), "correlation_id": e.CorrelationID,
		"sender": e.Sender, "recipient": e.Recipient, "payload": e.Payload}
}

func speechActRaw(t *testing.T, v any) []byte {
	t.Helper()
	b, err := codec.EncodeProfile(v)
	if err != nil {
		t.Fatal(err)
	}
	return b
}

func TestSpeechActRustGoldenParity(t *testing.T) {
	// Exact fixture from crates/coglet-proto/tests/speech_act_envelope.rs,
	// canonical_golden_and_full_precision_payload. Do not derive with Go codec.
	e := speechActFixture()
	golden := "a56673656e6465727847636f676c65743a" + hex.EncodeToString([]byte(strings.Repeat("01", 32))) +
		"677061796c6f6164a069726563697069656e747847636f676c65743a" + hex.EncodeToString([]byte(strings.Repeat("fe", 32))) +
		"6c706572666f726d617469766567524551554553546e636f7272656c6174696f6e5f696478206162616261626162616261626162616261626162616261626162616261626162"
	want, err := hex.DecodeString(golden)
	if err != nil {
		t.Fatal(err)
	}
	got, err := EncodeSpeechAct(e)
	if err != nil || !bytes.Equal(got, want) {
		t.Fatalf("golden mismatch: %x, %v", got, err)
	}
	decoded, err := DecodeSpeechAct(want)
	if err != nil || !reflect.DeepEqual(decoded, e) {
		t.Fatalf("decode Rust golden: %#v, %v", decoded, err)
	}
	// Rust's second fixture covers the complete common-profile integer range
	// and nested maps. Its nested-map byte expectation is a2617a0062616101.
	e.Payload = map[string]any{"positive": uint64(math.MaxUint64), "negative": int64(math.MinInt64),
		"nested": []any{true, false, nil, map[string]any{"z": uint64(0), "aa": uint64(1)}}}
	got, err = EncodeSpeechAct(e)
	if err != nil {
		t.Fatal(err)
	}
	if !bytes.Contains(got, []byte{0xa2, 0x61, 'z', 0, 0x62, 'a', 'a', 1}) {
		t.Fatal("wrong core ordering")
	}
	decoded, err = DecodeSpeechAct(got)
	if err != nil || !reflect.DeepEqual(decoded, e) {
		t.Fatalf("integer precision: %#v, %v", decoded, err)
	}
}

func TestSpeechActAllPerformativesRoundTrip(t *testing.T) {
	for _, p := range []SpeechActPerformative{SpeechActRequest, SpeechActAgree, SpeechActRefuse, SpeechActInform,
		SpeechActPropose, SpeechActAccept, SpeechActReject, SpeechActCounterPropose, SpeechActQuery, SpeechActSubscribe, SpeechActPublish} {
		t.Run(string(p), func(t *testing.T) {
			e := speechActFixture()
			e.Performative = p
			e.Payload = map[string]any{"method": "example.call", "args": map[string]any{}}
			b, err := EncodeSpeechAct(e)
			if err != nil {
				t.Fatal(err)
			}
			d, err := DecodeSpeechAct(b)
			if err != nil || !reflect.DeepEqual(d, e) {
				t.Fatalf("round trip: %#v %v", d, err)
			}
			again, err := EncodeSpeechAct(d)
			if err != nil || !bytes.Equal(again, b) {
				t.Fatal("unstable encoding")
			}
		})
	}
}

func TestSpeechActRejectsInvalidAndOverLimitFrames(t *testing.T) {
	e := speechActFixture()
	for _, p := range []string{"request", "UNKNOWN", "", "COUNTER-PROPOSE", "INFORM "} {
		e.Performative = SpeechActPerformative(p)
		if _, err := EncodeSpeechAct(e); !errors.Is(err, ErrSpeechActUnknownPerformative) {
			t.Fatalf("encode %q: %v", p, err)
		}
		if _, err := DecodeSpeechAct(speechActRaw(t, speechActMap(e))); !errors.Is(err, ErrSpeechActUnknownPerformative) {
			t.Fatalf("decode %q: %v", p, err)
		}
	}
	e = speechActFixture()
	for _, key := range []string{"performative", "correlation_id", "sender", "recipient", "payload"} {
		m := speechActMap(e)
		delete(m, key)
		if _, err := DecodeSpeechAct(speechActRaw(t, m)); err == nil {
			t.Fatalf("missing %s", key)
		}
		for _, v := range []any{nil, true, uint64(42), []any{}} {
			m = speechActMap(e)
			m[key] = v
			if _, err := DecodeSpeechAct(speechActRaw(t, m)); err == nil {
				t.Fatalf("wrong type %s: %#v", key, v)
			}
		}
	}
	m := speechActMap(e)
	m["extra"] = nil
	if _, err := DecodeSpeechAct(speechActRaw(t, m)); !errors.Is(err, ErrSpeechActInvalidEnvelope) {
		t.Fatal(err)
	}
	for _, key := range []string{"sender", "recipient", "correlation_id"} {
		for _, bad := range []string{"", "coglet:x", strings.Repeat("A", 32), strings.Repeat("0", 33), "hub:" + strings.Repeat("0", 64), "coglet:" + strings.Repeat("A", 64)} {
			x := speechActFixture()
			switch key {
			case "sender":
				x.Sender = bad
			case "recipient":
				x.Recipient = bad
			default:
				x.CorrelationID = bad
			}
			if _, err := EncodeSpeechAct(x); !errors.Is(err, ErrSpeechActInvalidEnvelope) {
				t.Fatalf("encode %s %q: %v", key, bad, err)
			}
			if _, err := DecodeSpeechAct(speechActRaw(t, speechActMap(x))); !errors.Is(err, ErrSpeechActInvalidEnvelope) {
				t.Fatalf("decode %s %q: %v", key, bad, err)
			}
		}
	}
	t.Run("payload boundaries both paths", func(t *testing.T) {
		check := func(payload map[string]any, valid bool) {
			t.Helper()
			x := speechActFixture()
			x.Payload = payload
			_, err := EncodeSpeechAct(x)
			if (err == nil) != valid {
				t.Fatalf("encode boundary valid=%v: %v", valid, err)
			}
			_, err = DecodeSpeechAct(speechActRaw(t, speechActMap(x)))
			if (err == nil) != valid {
				t.Fatalf("decode boundary valid=%v: %v", valid, err)
			}
		}
		check(map[string]any{strings.Repeat("k", 128): strings.Repeat("t", 8192)}, true)
		check(map[string]any{strings.Repeat("k", 129): nil}, false)
		check(map[string]any{"a": strings.Repeat("t", 8193)}, false)
		check(map[string]any{strings.Repeat("é", 64): strings.Repeat("é", 4096)}, true)
		check(map[string]any{strings.Repeat("é", 65): nil}, false)
		check(map[string]any{"a": strings.Repeat("é", 4097)}, false)
		check(map[string]any{"a": make([]any, 1022)}, true)
		check(map[string]any{"a": make([]any, 1023)}, false)
		var nested any
		for i := 1; i < 16; i++ {
			nested = []any{nested}
		}
		check(map[string]any{"a": nested}, true)
		check(map[string]any{"a": []any{nested}}, false)
		// A wide map must count values, but not keys.
		wide := map[string]any{}
		for i := 0; i < 1023; i++ {
			wide[strconv.Itoa(i)] = nil
		}
		check(wide, true)
		wide["over"] = nil
		check(wide, false)
		// Empty keys and identity equality are permitted by Rust.
		x := speechActFixture()
		x.Recipient = x.Sender
		x.Payload = map[string]any{"": nil}
		if _, err := EncodeSpeechAct(x); err != nil {
			t.Fatal(err)
		}
		check(nil, true)
	})
	t.Run("complete byte cap", func(t *testing.T) {
		x := speechActFixture()
		for i := 0; i < 7; i++ {
			x.Payload[strconv.Itoa(i)] = strings.Repeat("x", 8192)
		}
		x.Payload["last"] = strings.Repeat("x", 1000)
		b, err := EncodeSpeechAct(x)
		if err != nil {
			t.Fatal(err)
		}
		x.Payload["last"] = strings.Repeat("x", 1000+65536-len(b))
		b, err = EncodeSpeechAct(x)
		if err != nil || len(b) != 65536 {
			t.Fatalf("exact cap %d: %v", len(b), err)
		}
		if _, err = DecodeSpeechAct(b); err != nil {
			t.Fatal(err)
		}
		x.Payload["last"] = x.Payload["last"].(string) + "x"
		if _, err = EncodeSpeechAct(x); !errors.Is(err, ErrSpeechActBounds) {
			t.Fatal(err)
		}
		if _, err = DecodeSpeechAct(speechActRaw(t, speechActMap(x))); !errors.Is(err, ErrSpeechActBounds) {
			t.Fatal(err)
		}
		if _, err = DecodeSpeechAct(make([]byte, 65537)); !errors.Is(err, ErrSpeechActBounds) {
			t.Fatal(err)
		}
	})
	t.Run("caller invalid values and cycles", func(t *testing.T) {
		cycle := map[string]any{}
		cycle["cycle"] = cycle
		for _, bad := range []any{1.5, []byte{1}, "\xff", map[string]any{"\xff": nil}, cycle} {
			x := speechActFixture()
			x.Payload["bad"] = bad
			if _, err := EncodeSpeechAct(x); err == nil {
				t.Fatalf("accepted %T", bad)
			}
		}
	})
	t.Run("malformed CBOR", func(t *testing.T) {
		b, err := EncodeSpeechAct(e)
		if err != nil {
			t.Fatal(err)
		}
		for i := 0; i < len(b); i++ {
			if _, err := DecodeSpeechAct(b[:i]); err == nil {
				t.Fatalf("truncation %d", i)
			}
		}
		invalid := [][]byte{append(append([]byte{}, b...), 0), append([]byte{0xb8, 5}, b[1:]...),
			{0xbf, 0xff}, {0x7f, 0xff}, {0x61, 0xff}, {0xa1, 0, 0}, {0x9b, 255, 255, 255, 255, 255, 255, 255, 255}}
		// The first member is sender (81 encoded bytes). Duplicate or reverse it.
		firstEnd := 1 + 7 + 2 + 71
		duplicate := append([]byte{0xa6}, b[1:firstEnd]...)
		duplicate = append(duplicate, b[1:]...)
		invalid = append(invalid, duplicate)
		reversed := append([]byte{0xa5}, b[firstEnd:]...)
		reversed = append(reversed, b[1:firstEnd]...)
		invalid = append(invalid, reversed)
		// Inject unsupported major/simple types as an otherwise valid payload value.
		for _, bad := range [][]byte{{0x41, 1}, {0xf9, 0x3c, 0}, {0xc0, 0xf6}, {0xf7}, {0x38, 0}, {0x3b, 128, 0, 0, 0, 0, 0, 0, 0}, {0xa2, 0x61, 'x', 0, 0x61, 'x', 1}} {
			at := bytes.Index(b, []byte{0x67, 'p', 'a', 'y', 'l', 'o', 'a', 'd', 0xa0}) + 8
			mut := append([]byte{}, b[:at]...)
			mut = append(mut, 0xa1, 0x63, 'b', 'a', 'd')
			mut = append(mut, bad...)
			mut = append(mut, b[at+1:]...)
			invalid = append(invalid, mut)
		}
		for i, raw := range invalid {
			if _, err := DecodeSpeechAct(raw); !errors.Is(err, ErrSpeechActInvalidCBOR) {
				t.Fatalf("malformed %d: %v", i, err)
			}
		}
	})
}

func TestSpeechActZeroNetworkEffects(t *testing.T) {
	// Pin the leaf's dependencies: no transport, router, LLM or side-effect
	// packages. Repeated real encode/decode calls require no client or session.
	source, err := os.ReadFile("speech_act.go")
	if err != nil {
		t.Fatal(err)
	}
	f, err := parser.ParseFile(token.NewFileSet(), "speech_act.go", source, parser.ImportsOnly)
	if err != nil {
		t.Fatal(err)
	}
	allowed := map[string]bool{"errors": true, "strings": true, "github.com/softmax-universe/coglet/sdk/surface-go/codec": true}
	for _, imp := range f.Imports {
		name, err := strconv.Unquote(imp.Path.Value)
		if err != nil || !allowed[name] {
			t.Fatalf("side-effect dependency %s", imp.Path.Value)
		}
	}
	for i := 0; i < 100; i++ {
		b, err := EncodeSpeechAct(speechActFixture())
		if err != nil {
			t.Fatal(err)
		}
		if _, err := DecodeSpeechAct(b); err != nil {
			t.Fatal(err)
		}
	}
}
