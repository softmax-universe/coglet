package main

import (
	"bytes"
	"context"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"math"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"

	surface "github.com/softmax-universe/coglet/sdk/surface-go"
	"github.com/softmax-universe/coglet/sdk/surface-go/codec"
)

var command string

// Build the same package used by `go run ./cmd/coglet-speech-act`; every
// assertion below executes its main, not inspect or another in-process helper.
func TestMain(m *testing.M) {
	dir, err := os.MkdirTemp("", "speech-act-cli-")
	if err != nil {
		panic(err)
	}
	command = filepath.Join(dir, "coglet-speech-act")
	build := exec.Command("go", "build", "-o", command, ".")
	if out, err := build.CombinedOutput(); err != nil {
		fmt.Fprintf(os.Stderr, "build command: %v\n%s", err, out)
		os.RemoveAll(dir)
		os.Exit(1)
	}
	code := m.Run()
	os.RemoveAll(dir)
	os.Exit(code)
}

func invoke(t *testing.T, args ...string) (string, string, error) {
	t.Helper()
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	cmd := exec.CommandContext(ctx, command, args...)
	var out, diagnostic bytes.Buffer
	cmd.Stdout, cmd.Stderr = &out, &diagnostic
	err := cmd.Run()
	if ctx.Err() != nil {
		t.Fatal("command timed out")
	}
	return out.String(), diagnostic.String(), err
}

func input(t *testing.T, raw []byte) string {
	t.Helper()
	path := filepath.Join(t.TempDir(), "private-input.cbor")
	if err := os.WriteFile(path, raw, 0600); err != nil {
		t.Fatal(err)
	}
	return path
}

func fixture() surface.SpeechActEnvelope {
	return surface.SpeechActEnvelope{
		Performative: surface.SpeechActRequest, CorrelationID: strings.Repeat("ab", 16),
		Sender: "coglet:" + strings.Repeat("01", 32), Recipient: "coglet:" + strings.Repeat("fe", 32),
		Payload: map[string]any{},
	}
}

func encode(t *testing.T, e surface.SpeechActEnvelope) []byte {
	t.Helper()
	raw, err := surface.EncodeSpeechAct(e)
	if err != nil {
		t.Fatal(err)
	}
	return raw
}

func rawMap(t *testing.T, payload map[string]any, edit func(map[string]any)) []byte {
	t.Helper()
	e := fixture()
	m := map[string]any{"performative": string(e.Performative), "correlation_id": e.CorrelationID,
		"sender": e.Sender, "recipient": e.Recipient, "payload": payload}
	if edit != nil {
		edit(m)
	}
	raw, err := codec.EncodeProfile(m)
	if err != nil {
		t.Fatal(err)
	}
	return raw
}

func reject(t *testing.T, raw []byte) {
	t.Helper()
	path := input(t, raw)
	out, diagnostic, err := invoke(t, path)
	if err == nil || out != "" || diagnostic != "invalid envelope\n" {
		t.Fatalf("refusal: err=%v stdout=%q stderr=%q", err, out, diagnostic)
	}
	if strings.Contains(diagnostic, path) || strings.Contains(diagnostic, "PRIVATE_PAYLOAD") {
		t.Fatal("diagnostic leak")
	}
}

func TestAllPerformativesAndDeterministicJSON(t *testing.T) {
	for _, p := range []surface.SpeechActPerformative{surface.SpeechActRequest, surface.SpeechActAgree,
		surface.SpeechActRefuse, surface.SpeechActInform, surface.SpeechActPropose, surface.SpeechActAccept,
		surface.SpeechActReject, surface.SpeechActCounterPropose, surface.SpeechActQuery, surface.SpeechActSubscribe, surface.SpeechActPublish} {
		t.Run(string(p), func(t *testing.T) {
			e := fixture()
			e.Performative = p
			e.Payload = map[string]any{"z": uint64(math.MaxUint64), "a": int64(math.MinInt64), "nested": []any{true, false, nil, map[string]any{"é": "<hello>"}}}
			path := input(t, encode(t, e))
			want, err := json.Marshal(inspection{e.Performative, e.CorrelationID, e.Sender, e.Recipient, e.Payload})
			if err != nil {
				t.Fatal(err)
			}
			want = append(want, '\n')
			for i := 0; i < 3; i++ {
				out, diagnostic, err := invoke(t, path)
				if err != nil || diagnostic != "" || out != string(want) {
					t.Fatalf("inspection mismatch: %v %q %q", err, out, diagnostic)
				}
				if !strings.Contains(out, "18446744073709551615") || !strings.Contains(out, "-9223372036854775808") {
					t.Fatal("integer precision lost")
				}
			}
		})
	}
}

func TestKnownRustGolden(t *testing.T) {
	// Independent bytes from the Rust speech_act_envelope fixture, not the encoder.
	golden := "a56673656e6465727847636f676c65743a" + hex.EncodeToString([]byte(strings.Repeat("01", 32))) +
		"677061796c6f6164a069726563697069656e747847636f676c65743a" + hex.EncodeToString([]byte(strings.Repeat("fe", 32))) +
		"6c706572666f726d617469766567524551554553546e636f7272656c6174696f6e5f696478206162616261626162616261626162616261626162616261626162616261626162"
	raw, err := hex.DecodeString(golden)
	if err != nil {
		t.Fatal(err)
	}
	out, diagnostic, err := invoke(t, input(t, raw))
	want := `{"performative":"REQUEST","correlation_id":"` + strings.Repeat("ab", 16) + `","sender":"coglet:` + strings.Repeat("01", 32) + `","recipient":"coglet:` + strings.Repeat("fe", 32) + `","payload":{}}` + "\n"
	if err != nil || diagnostic != "" || out != want {
		t.Fatalf("golden: %v %q %q", err, out, diagnostic)
	}
}

func TestMalformedAndClosedSchema(t *testing.T) {
	raw := encode(t, fixture())
	for i := 0; i < len(raw); i++ {
		reject(t, raw[:i])
	}
	for name, b := range map[string][]byte{
		"trailing":             append(append([]byte{}, raw...), 0),
		"nonminimal map":       append([]byte{0xb8, 5}, raw[1:]...),
		"indefinite map":       append(append([]byte{0xbf}, raw[1:]...), 0xff),
		"malformed":            {0xff},
		"not map":              {0x80},
		"duplicate field":      append(append([]byte{0xa6}, raw[1:]...), []byte{0x66, 's', 'e', 'n', 'd', 'e', 'r', 0x60}...),
		"unknown field":        rawMap(t, map[string]any{"secret": "PRIVATE_PAYLOAD"}, func(m map[string]any) { m["extra"] = true }),
		"missing field":        rawMap(t, nil, func(m map[string]any) { delete(m, "sender") }),
		"wrong type":           rawMap(t, nil, func(m map[string]any) { m["sender"] = true }),
		"bad identity":         rawMap(t, nil, func(m map[string]any) { m["sender"] = "PRIVATE_PAYLOAD" }),
		"unknown performative": rawMap(t, nil, func(m map[string]any) { m["performative"] = "PRIVATE_PAYLOAD" }),
		"payload not map":      rawMap(t, nil, func(m map[string]any) { m["payload"] = []any{} }),
	} {
		t.Run(name, func(t *testing.T) { reject(t, b) })
	}
}

func TestPerformanceBounds(t *testing.T) {
	var nested any
	for i := 0; i < 16; i++ {
		nested = []any{nested}
	}
	for name, p := range map[string]map[string]any{
		"depth": {"a": nested}, "values": {"a": make([]any, 1023)},
		"text": {"a": strings.Repeat("x", 8193)}, "key": {strings.Repeat("k", 129): nil},
	} {
		t.Run(name, func(t *testing.T) { reject(t, rawMap(t, p, nil)) })
	}
	e := fixture()
	for i := 0; i < 7; i++ {
		e.Payload[fmt.Sprint(i)] = strings.Repeat("x", 8192)
	}
	e.Payload["last"] = strings.Repeat("x", 1000)
	b := encode(t, e)
	e.Payload["last"] = strings.Repeat("x", 1000+surface.MaxSpeechActEnvelopeBytes-len(b))
	b = encode(t, e)
	if len(b) != surface.MaxSpeechActEnvelopeBytes {
		t.Fatal("bad exact-cap fixture")
	}
	if out, diag, err := invoke(t, input(t, b)); err != nil || out == "" || diag != "" {
		t.Fatalf("exact cap: %v %q", err, diag)
	}
	reject(t, append(b, 0))
	// Sparse local file proves the command need not allocate/read the whole input.
	path := input(t, nil)
	if err := os.Truncate(path, 1<<30); err != nil {
		t.Fatal(err)
	}
	if out, diag, err := invoke(t, path); err == nil || out != "" || diag != "invalid envelope\n" {
		t.Fatalf("oversize: %v %q %q", err, out, diag)
	}
}

func TestUsageAndFileErrors(t *testing.T) {
	missing := filepath.Join(t.TempDir(), "PRIVATE_PAYLOAD.cbor")
	for _, tc := range []struct {
		args       []string
		diagnostic string
	}{
		{nil, "usage: coglet-speech-act FILE.cbor\n"},
		{[]string{"one", "two"}, "usage: coglet-speech-act FILE.cbor\n"},
		{[]string{missing}, "cannot read input file\n"},
		{[]string{t.TempDir()}, "cannot read input file\n"},
	} {
		out, diag, err := invoke(t, tc.args...)
		if err == nil || out != "" || diag != tc.diagnostic {
			t.Fatalf("file/usage: %v %q %q", err, out, diag)
		}
	}
}

func TestOutputWriteError(t *testing.T) {
	// /dev/full returns ENOSPC on writes. Keep the subprocess path (not a mock writer).
	f, err := os.OpenFile("/dev/full", os.O_WRONLY, 0)
	if err != nil {
		t.Skip("/dev/full unavailable on this platform")
	}
	defer f.Close()
	cmd := exec.Command(command, input(t, encode(t, fixture())))
	cmd.Stdout = f
	var diagnostic bytes.Buffer
	cmd.Stderr = &diagnostic
	if err := cmd.Run(); err == nil || diagnostic.String() != "cannot write inspection\n" {
		t.Fatalf("write error: %v %q", err, diagnostic.String())
	}
}
