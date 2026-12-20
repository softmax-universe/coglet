// coglet-speech-act inspects one local standalone L8 envelope. It performs no effects.
package main

import (
	"encoding/json"
	"fmt"
	"io"
	"os"

	surface "github.com/softmax-universe/coglet/sdk/surface-go"
)

// Explicit field names make the diagnostic format independent of Go field names.
type inspection struct {
	Performative  surface.SpeechActPerformative `json:"performative"`
	CorrelationID string                        `json:"correlation_id"`
	Sender        string                        `json:"sender"`
	Recipient     string                        `json:"recipient"`
	Payload       map[string]any                `json:"payload"`
}

func inspect(args []string, out io.Writer) string {
	if len(args) != 1 {
		return "usage: coglet-speech-act FILE.cbor"
	}
	// Reject non-regular inputs before opening (in particular, a named pipe).
	info, err := os.Stat(args[0])
	if err != nil || !info.Mode().IsRegular() {
		return "cannot read input file"
	}
	f, err := os.Open(args[0])
	if err != nil {
		return "cannot read input file"
	}
	defer f.Close()
	// Set the limit before reading, including one sentinel byte to distinguish
	// an exact-cap envelope from an oversized file. Never ReadFile the input.
	raw, err := io.ReadAll(io.LimitReader(f, surface.MaxSpeechActEnvelopeBytes+1))
	if err != nil {
		return "cannot read input file"
	}
	if len(raw) > surface.MaxSpeechActEnvelopeBytes {
		return "invalid envelope"
	}
	e, err := surface.DecodeSpeechAct(raw)
	if err != nil {
		// Never echo codec errors, paths, or unvalidated payload into diagnostics.
		return "invalid envelope"
	}
	// Build the complete result before writing: invalid input emits no JSON.
	result, err := json.Marshal(inspection{e.Performative, e.CorrelationID, e.Sender, e.Recipient, e.Payload})
	if err != nil {
		return "cannot encode inspection"
	}
	result = append(result, '\n')
	n, err := out.Write(result)
	if err != nil || n != len(result) {
		return "cannot write inspection"
	}
	return ""
}

func main() {
	if diagnostic := inspect(os.Args[1:], os.Stdout); diagnostic != "" {
		fmt.Fprintln(os.Stderr, diagnostic)
		os.Exit(1)
	}
}
