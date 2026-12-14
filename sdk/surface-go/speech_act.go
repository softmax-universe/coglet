package surface

import (
	"errors"
	"strings"

	"github.com/softmax-universe/coglet/sdk/surface-go/codec"
)

// Speech-act envelopes are standalone L8 records, not router messages or grants.
// Callers must bind identities to authenticated transport and authorize effects.
const (
	MaxSpeechActEnvelopeBytes = 65536
	MaxSpeechActPayloadDepth  = 16   // The payload root map has depth zero.
	MaxSpeechActPayloadValues = 1024 // Includes the root map, but not map keys.
	MaxSpeechActTextBytes     = 8192
	MaxSpeechActKeyBytes      = 128
)

// SpeechActPerformative is the exact, case-sensitive L8 vocabulary.
type SpeechActPerformative string

const (
	SpeechActRequest        SpeechActPerformative = "REQUEST"
	SpeechActAgree          SpeechActPerformative = "AGREE"
	SpeechActRefuse         SpeechActPerformative = "REFUSE"
	SpeechActInform         SpeechActPerformative = "INFORM"
	SpeechActPropose        SpeechActPerformative = "PROPOSE"
	SpeechActAccept         SpeechActPerformative = "ACCEPT"
	SpeechActReject         SpeechActPerformative = "REJECT"
	SpeechActCounterPropose SpeechActPerformative = "COUNTER_PROPOSE"
	SpeechActQuery          SpeechActPerformative = "QUERY"
	SpeechActSubscribe      SpeechActPerformative = "SUBSCRIBE"
	SpeechActPublish        SpeechActPerformative = "PUBLISH"
)

var (
	ErrSpeechActBounds              = errors.New("speech-act envelope exceeds a size or nesting bound")
	ErrSpeechActInvalidCBOR         = errors.New("invalid core deterministic CBOR")
	ErrSpeechActInvalidEnvelope     = errors.New("invalid speech-act envelope schema or identity")
	ErrSpeechActUnknownPerformative = errors.New("unknown speech-act performative")
)

// SpeechActEnvelope is a closed pairwise coordination record. Payload uses the
// codec's generic value model: nil, bool, string, integers, []any, map[string]any.
// Floats and byte strings are forbidden. A nil Payload encodes as an empty map.
// Neither encoding nor decoding routes, retries, authorizes or invokes L9.
type SpeechActEnvelope struct {
	Performative  SpeechActPerformative
	CorrelationID string
	Sender        string
	Recipient     string
	Payload       map[string]any
}

func speechActKnown(p SpeechActPerformative) bool {
	switch p {
	case SpeechActRequest, SpeechActAgree, SpeechActRefuse, SpeechActInform,
		SpeechActPropose, SpeechActAccept, SpeechActReject, SpeechActCounterPropose,
		SpeechActQuery, SpeechActSubscribe, SpeechActPublish:
		return true
	}
	return false
}

func speechActHex(s string, n int) bool {
	if len(s) != n {
		return false
	}
	for i := range s {
		if !(s[i] >= '0' && s[i] <= '9' || s[i] >= 'a' && s[i] <= 'f') {
			return false
		}
	}
	return true
}

// Preflight by reference before codec allocation. The byte charge is a lower
// bound on the final encoding; its exact size is also checked after encoding.
// Depth/count checks bound cyclic caller-built maps and slices too.
func speechActValue(v any, depth int, values, budget *int) error {
	if depth > MaxSpeechActPayloadDepth || *values == 0 {
		return ErrSpeechActBounds
	}
	*values--
	*budget--
	if *budget < 0 {
		return ErrSpeechActBounds
	}
	switch x := v.(type) {
	case nil, bool, uint64, uint, uint32, uint16, uint8, int64, int, int32, int16, int8:
	case string:
		if len(x) > MaxSpeechActTextBytes {
			return ErrSpeechActBounds
		}
		*budget -= len(x)
	case []any:
		if len(x) > *values {
			return ErrSpeechActBounds
		}
		for _, child := range x {
			if err := speechActValue(child, depth+1, values, budget); err != nil {
				return err
			}
		}
	case map[string]any:
		if len(x) > *values {
			return ErrSpeechActBounds
		}
		for key, child := range x {
			if len(key) > MaxSpeechActKeyBytes {
				return ErrSpeechActBounds
			}
			*budget -= len(key) + 1
			if err := speechActValue(child, depth+1, values, budget); err != nil {
				return err
			}
		}
	default:
		return ErrSpeechActInvalidEnvelope
	}
	if *budget < 0 {
		return ErrSpeechActBounds
	}
	return nil
}

func validateSpeechAct(e SpeechActEnvelope) error {
	if !speechActKnown(e.Performative) {
		return ErrSpeechActUnknownPerformative
	}
	if !speechActHex(e.CorrelationID, 32) || !strings.HasPrefix(e.Sender, "coglet:") ||
		!speechActHex(strings.TrimPrefix(e.Sender, "coglet:"), 64) ||
		!strings.HasPrefix(e.Recipient, "coglet:") ||
		!speechActHex(strings.TrimPrefix(e.Recipient, "coglet:"), 64) {
		return ErrSpeechActInvalidEnvelope
	}
	values, budget := MaxSpeechActPayloadValues, MaxSpeechActEnvelopeBytes
	return speechActValue(e.Payload, 0, &values, &budget)
}

// EncodeSpeechAct validates and encodes exactly one bounded core deterministic
// CBOR envelope. The input must not be mutated concurrently.
func EncodeSpeechAct(e SpeechActEnvelope) ([]byte, error) {
	if err := validateSpeechAct(e); err != nil {
		return nil, err
	}
	raw, err := codec.EncodeProfile(map[string]any{
		"performative": string(e.Performative), "correlation_id": e.CorrelationID,
		"sender": e.Sender, "recipient": e.Recipient, "payload": e.Payload,
	})
	if err != nil {
		return nil, ErrSpeechActInvalidEnvelope
	}
	if len(raw) > MaxSpeechActEnvelopeBytes {
		return nil, ErrSpeechActBounds
	}
	return raw, nil
}

// DecodeSpeechAct refuses unknown/missing fields, wrong types, invalid identities,
// duplicate keys, noncanonical encodings, non-profile values and trailing data.
// The complete byte cap is checked before any decoder allocations.
func DecodeSpeechAct(raw []byte) (SpeechActEnvelope, error) {
	var e SpeechActEnvelope
	if len(raw) > MaxSpeechActEnvelopeBytes {
		return e, ErrSpeechActBounds
	}
	v, err := codec.DecodeProfile(raw)
	if err != nil {
		return e, ErrSpeechActInvalidCBOR
	}
	m, ok := v.(map[string]any)
	if !ok {
		return e, ErrSpeechActInvalidEnvelope
	}
	p, ok := m["performative"].(string)
	if !ok {
		return e, ErrSpeechActInvalidEnvelope
	}
	e.Performative = SpeechActPerformative(p)
	if !speechActKnown(e.Performative) {
		return SpeechActEnvelope{}, ErrSpeechActUnknownPerformative
	}
	if len(m) != 5 {
		return SpeechActEnvelope{}, ErrSpeechActInvalidEnvelope
	}
	for _, key := range []string{"correlation_id", "sender", "recipient", "payload"} {
		if _, ok := m[key]; !ok {
			return SpeechActEnvelope{}, ErrSpeechActInvalidEnvelope
		}
	}
	var correlationOK, senderOK, recipientOK, payloadOK bool
	e.CorrelationID, correlationOK = m["correlation_id"].(string)
	e.Sender, senderOK = m["sender"].(string)
	e.Recipient, recipientOK = m["recipient"].(string)
	e.Payload, payloadOK = m["payload"].(map[string]any)
	if !correlationOK || !senderOK || !recipientOK || !payloadOK {
		return SpeechActEnvelope{}, ErrSpeechActInvalidEnvelope
	}
	if err := validateSpeechAct(e); err != nil {
		return SpeechActEnvelope{}, err
	}
	return e, nil
}
