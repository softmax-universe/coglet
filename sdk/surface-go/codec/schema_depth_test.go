package codec_test

import (
	"errors"
	"strconv"
	"testing"

	"github.com/softmax-universe/coglet/sdk/surface-go/codec"
	"github.com/softmax-universe/coglet/sdk/surface-go/types"
)

// nestedArrays wraps leaf in n arrays: wire depth n for the leaf.
func nestedArrays(n int, leaf any) any {
	v := leaf
	for i := 0; i < n; i++ {
		v = []any{v}
	}
	return v
}

// nestedMaps wraps leaf in n single-key maps.
func nestedMaps(n int, leaf any) any {
	v := leaf
	for i := 0; i < n; i++ {
		v = map[string]any{"k": v}
	}
	return v
}

// TestProfileRulesAcceptEveryLegalWireDepth proves schema traversal does not
// spend the independent CBOR container budget (MaxDepth) on ref/union hops.
func TestProfileRulesAcceptEveryLegalWireDepth(t *testing.T) {
	s := codec.MustParseSchema(types.SchemaJSON)
	for _, depth := range []int{1, 16, 42, 48, 63, codec.MaxDepth} {
		cases := []struct {
			rule string
			v    any
		}{
			{"common::profile-value", nestedArrays(depth, uint64(0))},
			{"common::profile-value", nestedMaps(depth, "x")},
			{"common::profile-map", map[string]any{"k": nestedArrays(depth-1, nil)}},
			{"common::profile-map", nestedMaps(depth, true)},
		}
		for i, c := range cases {
			raw, err := s.Encode(c.rule, c.v)
			if err != nil {
				t.Errorf("depth %d case %d %s Encode: %v", depth, i, c.rule, err)
				continue
			}
			if err := s.Validate(c.rule, c.v); err != nil {
				t.Errorf("depth %d case %d %s Validate: %v", depth, i, c.rule, err)
			}
			got, err := s.Decode(c.rule, raw)
			if err != nil {
				t.Errorf("depth %d case %d %s Decode: %v", depth, i, c.rule, err)
				continue
			}
			again, err := s.Encode(c.rule, got)
			if err != nil || string(again) != string(raw) {
				t.Errorf("depth %d case %d %s round trip: %v", depth, i, c.rule, err)
			}
		}
	}
}

// TestProfileRulesRejectBeyondWireDepth keeps the independent wire bound.
func TestProfileRulesRejectBeyondWireDepth(t *testing.T) {
	s := codec.MustParseSchema(types.SchemaJSON)
	over := codec.MaxDepth + 1
	for _, c := range []struct {
		rule string
		v    any
	}{
		{"common::profile-value", nestedArrays(over, uint64(0))},
		{"common::profile-value", nestedMaps(over, "x")},
		{"common::profile-map", nestedMaps(over, true)},
	} {
		if _, err := s.Encode(c.rule, c.v); !errors.Is(err, codec.ErrProfile) {
			t.Errorf("%s Encode depth %d: %v", c.rule, over, err)
		}
		if err := s.Validate(c.rule, c.v); !errors.Is(err, codec.ErrProfile) {
			t.Errorf("%s Validate depth %d: %v", c.rule, over, err)
		}
	}
	raw := make([]byte, 0, over+1)
	for i := 0; i < over; i++ {
		raw = append(raw, 0x81)
	}
	raw = append(raw, 0x00)
	if _, err := s.Decode("common::profile-value", raw); !errors.Is(err, codec.ErrProfile) {
		t.Errorf("Decode depth %d: %v", over, err)
	}
}

// TestSchemaHopsAreBoundedWithoutConsumingValueDepth covers cyclic
// non-consuming references: they must fail closed, never overflow the stack,
// and never touch the container budget.
func TestSchemaHopsAreBoundedWithoutConsumingValueDepth(t *testing.T) {
	for name, ir := range map[string]string{
		"self":         `{"a":{"op":"ref","name":"a"}}`,
		"mutual":       `{"a":{"op":"ref","name":"b"},"b":{"op":"ref","name":"a"}}`,
		"union-cycle":  `{"a":{"op":"union","items":[{"op":"ref","name":"a"}]}}`,
		"default-loop": `{"a":{"op":"default","item":{"op":"ref","name":"a"}}}`,
		"inter-loop":   `{"a":{"op":"intersection","items":[{"op":"ref","name":"a"}]}}`,
	} {
		s := codec.MustParseSchema(ir)
		for _, v := range []any{"x", nestedArrays(codec.MaxDepth, uint64(0))} {
			if err := s.Validate("a", v); !errors.Is(err, codec.ErrShape) {
				t.Errorf("%s: want ErrShape, got %v", name, err)
			}
			if _, err := s.Encode("a", v); !errors.Is(err, codec.ErrShape) {
				t.Errorf("%s Encode: want ErrShape, got %v", name, err)
			}
		}
	}

	// A long but finite non-cyclic hop chain beyond the budget is refused,
	// while a recursive container rule at full wire depth is accepted.
	chain := `{"r0":{"op":"primitive","name":"tstr"}`
	for i := 1; i <= codec.MaxSchemaDepth+8; i++ {
		chain += `,"r` + strconv.Itoa(i) + `":{"op":"ref","name":"r` + strconv.Itoa(i-1) + `"}`
	}
	chain += `}`
	s := codec.MustParseSchema(chain)
	if err := s.Validate("r1", "x"); err != nil {
		t.Errorf("short chain: %v", err)
	}
	if err := s.Validate("r"+strconv.Itoa(codec.MaxSchemaDepth+8), "x"); !errors.Is(err, codec.ErrShape) {
		t.Errorf("long chain: want ErrShape, got %v", err)
	}
}

// TestValidateVariantBoundsValueDepth: ValidateVariant calls the checker
// directly, so it must still reject over-deep and cyclic Go values.
func TestValidateVariantBoundsValueDepth(t *testing.T) {
	s := codec.MustParseSchema(types.SchemaJSON)
	if err := s.ValidateVariant("common::profile-value", 4, nestedArrays(codec.MaxDepth, uint64(0))); err != nil {
		t.Errorf("wire depth %d: %v", codec.MaxDepth, err)
	}
	if err := s.ValidateVariant("common::profile-value", 4, nestedArrays(codec.MaxDepth+1, uint64(0))); !errors.Is(err, codec.ErrProfile) {
		t.Errorf("over-deep: %v", err)
	}
	cyc := []any{nil}
	cyc[0] = cyc
	if err := s.ValidateVariant("common::profile-value", 4, cyc); !errors.Is(err, codec.ErrProfile) {
		t.Errorf("cyclic: %v", err)
	}
}
