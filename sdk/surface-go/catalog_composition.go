package surface

import (
	"bytes"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"sort"
	"strings"
)

const MaxTrustedCatalogs = 16

type catalogMember struct {
	Digest string
	Raw    []byte
}

// ComposeTrustedCatalogs combines 1..16 independently verified artifacts. Local
// rule names are artifact-scoped; entries, resources, operations and schema URIs
// must be disjoint (namespaces need not be). Order does not affect identity.
// One artifact preserves its original exact-byte identity. Composed inputs are
// flattened, with the bound and collision checks applied to individual artifacts.
func ComposeTrustedCatalogs(catalogs ...*TrustedCatalog) (*TrustedCatalog, error) {
	if len(catalogs) < 1 || len(catalogs) > MaxTrustedCatalogs {
		return nil, errors.New("trusted catalog composition requires 1..16 artifacts")
	}
	verified := make([]*TrustedCatalog, 0, len(catalogs))
	for _, c := range catalogs {
		if c == nil {
			return nil, errors.New("expected verified catalog")
		}
		units := 1
		if c.members != nil {
			units = len(c.members)
		}
		if len(verified)+units > MaxTrustedCatalogs {
			return nil, errors.New("composition exceeds 16 artifacts")
		}
		v, err := c.verifiedCopy()
		if err != nil {
			return nil, err
		}
		if v.members == nil {
			verified = append(verified, v)
		} else {
			for _, m := range v.members {
				unit, err := NewTrustedCatalog(m.Raw, m.Digest)
				if err != nil {
					return nil, err
				}
				verified = append(verified, unit)
			}
		}
	}
	if len(verified) == 1 {
		return verified[0], nil
	}
	sort.Slice(verified, func(i, j int) bool {
		if verified[i].art.Namespace != verified[j].art.Namespace {
			return verified[i].art.Namespace < verified[j].art.Namespace
		}
		return verified[i].digest < verified[j].digest
	})
	out := &TrustedCatalog{
		art:   &artifact{Entries: map[string][]string{}, Operations: map[string]*artifactOp{}, Schemas: map[string]string{}},
		rules: map[string]any{}, in: map[string]string{}, out: map[string]string{},
	}
	resources := map[string]bool{}
	for _, c := range verified {
		for n, rs := range c.art.Entries {
			if _, dup := out.art.Entries[n]; dup {
				return nil, fmt.Errorf("duplicate catalog entry %s", n)
			}
			out.art.Entries[n] = rs
			for _, r := range rs {
				if resources[r] {
					return nil, fmt.Errorf("duplicate catalog resource %s", r)
				}
				resources[r] = true
			}
		}
		for n, op := range c.art.Operations {
			if _, dup := out.art.Operations[n]; dup {
				return nil, fmt.Errorf("duplicate catalog operation %s", n)
			}
			out.art.Operations[n] = op
			out.in[n], out.out[n] = c.in[n], c.out[n]
		}
		for uri, rule := range c.art.Schemas {
			if _, dup := out.art.Schemas[uri]; dup {
				return nil, fmt.Errorf("duplicate catalog schema URI %s", uri)
			}
			out.art.Schemas[uri] = rule
		}
		for n, r := range c.rules {
			if _, dup := out.rules[n]; dup {
				return nil, errors.New("duplicate catalog rule scope")
			}
			out.rules[n] = r
		}
		out.members = append(out.members, catalogMember{c.digest, append([]byte(nil), c.raw...)})
	}
	// Private durable representation, never accepted as a catalog artifact or sent
	// on the wire. It binds exact bytes and each pin, not just a merged rule table.
	raw, err := json.Marshal(out.members)
	if err != nil {
		return nil, err
	}
	out.raw = append([]byte("coglet-go-catalog-composition-v1\n"), raw...)
	pins := make([]string, len(out.members))
	for i, m := range out.members {
		pins[i] = m.Digest
	}
	sum := sha256.Sum256([]byte("coglet-catalog-set-v1:" + strings.Join(pins, ",")))
	out.digest = hex.EncodeToString(sum[:])
	if _, err = buildSchema(false, out); err != nil {
		return nil, err
	}
	return out, nil
}

// verifiedCopy rechecks all retained pins before any ledger open/save/recovery.
// No cached merged rules or caller-owned slices become dispatch authority.
func (c *TrustedCatalog) verifiedCopy() (*TrustedCatalog, error) {
	if c.members == nil {
		return NewTrustedCatalog(c.raw, c.digest)
	}
	if len(c.members) < 2 || len(c.members) > MaxTrustedCatalogs {
		return nil, errors.New("invalid composition")
	}
	cats := make([]*TrustedCatalog, 0, len(c.members))
	for _, m := range c.members {
		v, err := NewTrustedCatalog(m.Raw, m.Digest)
		if err != nil {
			return nil, err
		}
		cats = append(cats, v)
	}
	v, err := ComposeTrustedCatalogs(cats...)
	if err != nil {
		return nil, err
	}
	if v.digest != c.digest || !bytes.Equal(v.raw, c.raw) {
		return nil, errors.New("composition identity mismatch")
	}
	return v, nil
}
