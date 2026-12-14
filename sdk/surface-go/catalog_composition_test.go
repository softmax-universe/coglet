package surface

import (
	"bytes"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/softmax-universe/coglet/sdk/surface-go/types"
)

// Every artifact deliberately reuses the same local rule names, including a
// nested ref; their incompatible literal payloads must never alias.
func compositionArtifact(ns, suffix, value string) string {
	return fmt.Sprintf(`{"version":1,"namespace":%q,
 "entries":{%q:[%q]},
 "schemas":{%q:"payload",%q:"empty"},
 "rules":{"empty":{"op":"record","fields":[]},
 "value":{"op":"literal","value":%q},
 "payload":{"op":"record","fields":[{"name":"value","optional":false,"type":{"op":"ref","name":"value"}}]}},
 "operations":{
 %q:{"entry":%q,"direction":"read","input":%q,"output":%q,"resources":[],"single_owner":true},
 %q:{"entry":%q,"direction":"action","input":%q,"output":%q,"resources":[%q],"single_owner":true}}}`,
		ns, ns+".entry"+suffix, ns+".res"+suffix,
		"https://example.invalid/"+ns+suffix+"#payload", "https://example.invalid/"+ns+suffix+"#empty", value,
		ns+".read"+suffix, ns+".entry"+suffix, "https://example.invalid/"+ns+suffix+"#empty", "https://example.invalid/"+ns+suffix+"#payload",
		ns+".act"+suffix, ns+".entry"+suffix, "https://example.invalid/"+ns+suffix+"#payload", "https://example.invalid/"+ns+suffix+"#empty", ns+".res"+suffix)
}
func compose(t *testing.T, cats ...*TrustedCatalog) *TrustedCatalog {
	t.Helper()
	c, e := ComposeTrustedCatalogs(cats...)
	must(t, e)
	return c
}
func TestCatalogCompositionRegistrationReadActIsolationAndRetries(t *testing.T) {
	a := mustCatalog(t, compositionArtifact("alpha", "", "a"))
	b := mustCatalog(t, compositionArtifact("beta", "", "b"))
	c := compose(t, a, b)
	h := newPHost(t)
	s := h.open(t, ProfileSurface01, c, true)
	effects := map[string]int{}
	for _, ns := range []string{"alpha", "beta"} {
		ns := ns
		op, e := s.BoundOperation(ns+".act", nil, func(_ map[string]any, ctx RequestContext) (map[string]any, error) {
			effects[ns]++ // Execute already runs inside the Surface effect fence.
			return map[string]any{}, nil
		})
		must(t, e)
		must(t, s.Register(op))
		op, e = s.BoundOperation(ns+".read", nil, func(map[string]any, RequestContext) (map[string]any, error) {
			return map[string]any{"value": ns[:1]}, nil
		})
		must(t, e)
		must(t, s.Register(op))
	}
	caps := capNames(handshake(t, s, "0.1")[0])
	if len(caps) != 2 || caps["alpha.entry"] == nil || caps["beta.entry"] == nil {
		t.Fatalf("capabilities: %v", caps)
	}
	must(t, s.Grant([]types.Grant{{Coglet: testCoglet, Operations: []string{"alpha.act", "alpha.read", "beta.act", "beta.read"}, Resources: []string{"alpha.res", "beta.res"}, Expires: 10_000_000}}))
	epoch := s.Epoch()
	s.Drain()
	for i, ns := range []string{"alpha", "beta"} {
		id := fmt.Sprintf("%032x", i+1)
		must(t, sendAct(t, s, ns+".act", id, epoch, map[string]any{"value": ns[:1]}))
		ms := messages(t, s)
		if len(ms) != 2 || acceptCode(ms[0]) != "" {
			t.Fatalf("act %s: %v", ns, ms)
		}
		must(t, sendAct(t, s, ns+".act", id, epoch, map[string]any{"value": ns[:1]}))
		messages(t, s)
		if effects[ns] != 1 {
			t.Fatalf("retry effected %s %d times", ns, effects[ns])
		}
		must(t, sendAct(t, s, ns+".act", fmt.Sprintf("%032x", i+10), epoch, map[string]any{"value": "wrong"}))
		if ms = messages(t, s); acceptCode(ms[0]) != "invalid_argument" {
			t.Fatalf("sibling schema admitted: %v", ms)
		}
		must(t, sendRead(t, s, ns+".read", fmt.Sprintf("%032x", i+20), epoch, map[string]any{}))
		if ms = messages(t, s); body(ms[0])["ok"] != true || body(ms[0])["value"].(map[string]any)["value"] != ns[:1] {
			t.Fatalf("read %s: %v", ns, ms)
		}
	}
	must(t, s.Close())
	reopened := h.open(t, ProfileSurface01, compose(t, b, a), false)
	// Recorded retries precede current grant/registration checks after reopening.
	handshake(t, reopened, "0.1")
	for i, ns := range []string{"alpha", "beta"} {
		must(t, sendAct(t, reopened, ns+".act", fmt.Sprintf("%032x", i+1), epoch, map[string]any{"value": ns[:1]}))
		ms := messages(t, reopened)
		if len(ms) != 2 || acceptCode(ms[0]) != "" {
			t.Fatalf("recovered retry: %v", ms)
		}
		if effects[ns] != 1 {
			t.Fatal("second effect")
		}
	}
}
func TestCatalogCompositionBoundsVerificationAndCollisions(t *testing.T) {
	raw := compositionArtifact("alpha", "", "a")
	a := mustCatalog(t, raw)
	for _, cats := range [][]*TrustedCatalog{nil, {nil}, {&TrustedCatalog{}}, make([]*TrustedCatalog, 17)} {
		if _, e := ComposeTrustedCatalogs(cats...); e == nil {
			t.Fatal("accepted invalid count/unverified input")
		}
	}
	if c := compose(t, a); c.Digest() != a.Digest() || !bytes.Equal(c.raw, a.raw) {
		t.Fatal("single identity changed")
	}
	many := []*TrustedCatalog{}
	for i := 0; i < 16; i++ {
		many = append(many, mustCatalog(t, compositionArtifact("alpha", fmt.Sprintf("_%d", i), "a")))
	}
	compose(t, many...)
	if flat := compose(t, compose(t, many...)); flat.Digest() != compose(t, many...).Digest() {
		t.Fatal("flattened identity changed")
	}
	if _, e := ComposeTrustedCatalogs(compose(t, many...), a); e == nil {
		t.Fatal("flattened overflow")
	}
	if _, e := ComposeTrustedCatalogs(compose(t, a, mustCatalog(t, compositionArtifact("beta", "", "b"))), a); e == nil {
		t.Fatal("flattened duplicate")
	}
	b := mustCatalog(t, compositionArtifact("beta", "", "b"))
	if got, want := compose(t, b, a).Digest(), pin("coglet-catalog-set-v1:"+a.Digest()+","+b.Digest()); got != want {
		t.Fatalf("canonical digest %s != %s", got, want)
	}
	// Same namespace is legal; collisions are not. Mutate independent valid
	// artifacts so each rejection exercises a different collision category.
	other := compositionArtifact("alpha", "_two", "b")
	for label, rawB := range map[string]string{
		"entry":     strings.ReplaceAll(other, "alpha.entry_two", "alpha.entry"),
		"resource":  strings.ReplaceAll(other, "alpha.res_two", "alpha.res"),
		"operation": strings.ReplaceAll(other, "alpha.act_two", "alpha.act"),
		"schema":    strings.ReplaceAll(other, "alpha_two#payload", "alpha#payload"),
	} {
		t.Run(label, func(t *testing.T) {
			_, e := ComposeTrustedCatalogs(a, mustCatalog(t, rawB))
			if e == nil || !strings.Contains(e.Error(), label) {
				t.Fatalf("collision not rejected: %v", e)
			}
		})
	}
}
func TestCatalogCompositionDurableIdentityRefusesBeforeRecovery(t *testing.T) {
	a := mustCatalog(t, compositionArtifact("alpha", "", "a"))
	b := mustCatalog(t, compositionArtifact("beta", "", "b"))
	c := compose(t, a, b)
	h := newPHost(t)
	s := h.open(t, ProfileSurface01, c, true)
	must(t, s.Close())
	path := filepath.Join(h.dir, "ledger")
	// Mark unfinished work: refusal must happen before startup recovery can save.
	m := ledgerMap(t, path)
	m["Running"] = true
	writeLedgerMap(t, path, m)
	before, e := os.ReadFile(path)
	must(t, e)
	bad := compose(t, a, b)
	bad.members[0].Raw[0] = '!'
	removed := compose(t, a, b)
	removed.members = removed.members[:1]
	altered := mustCatalog(t, compositionArtifact("beta", "", "changed"))
	for label, cat := range map[string]*TrustedCatalog{"removed": a, "altered": compose(t, a, altered), "corrupt": bad, "truncated": removed, "omitted": nil} {
		t.Run(label, func(t *testing.T) {
			if s, e := New(h.cfg(ProfileSurface01, cat, false)); e == nil {
				s.Close()
				t.Fatal("changed identity reopened")
			}
			after, e := os.ReadFile(path)
			must(t, e)
			if !bytes.Equal(before, after) {
				t.Fatal("refusal saved/recovered ledger")
			}
		})
	}
	// Even a resealed retained catalog edit cannot be silently normalized away.
	m = ledgerMap(t, path)
	m["Catalog"] = []byte("corrupt retained constituent")
	writeLedgerMap(t, path, m)
	before, e = os.ReadFile(path)
	must(t, e)
	if s, e := New(h.cfg(ProfileSurface01, c, false)); e == nil {
		s.Close()
		t.Fatal("corrupt retained bytes accepted")
	}
	after, e := os.ReadFile(path)
	must(t, e)
	if !bytes.Equal(before, after) {
		t.Fatal("corrupt retained bytes saved")
	}
}
func TestCatalogCompositionSingleLedgerCompatibility(t *testing.T) {
	a := mustCatalog(t, compositionArtifact("alpha", "", "a"))
	b := mustCatalog(t, compositionArtifact("beta", "", "b"))
	h := newPHost(t)
	s := h.open(t, ProfileSurface01, a, true)
	must(t, s.Close())
	path := filepath.Join(h.dir, "ledger")
	before, e := os.ReadFile(path)
	must(t, e)
	if s, e := New(h.cfg(ProfileSurface01, compose(t, a, b), false)); e == nil {
		s.Close()
		t.Fatal("singular ledger silently upgraded")
	}
	after, e := os.ReadFile(path)
	must(t, e)
	if !bytes.Equal(before, after) {
		t.Fatal("singular ledger changed")
	}
	s = h.open(t, ProfileSurface01, compose(t, a), false)
	must(t, s.Close())
	m := ledgerMap(t, path)
	if m["CatalogDigest"] != a.Digest() {
		t.Fatal("singular digest changed")
	}
	var retained []byte
	encoded, _ := json.Marshal(m["Catalog"])
	must(t, json.Unmarshal(encoded, &retained))
	if !bytes.Equal(retained, a.raw) {
		t.Fatal("singular bytes changed")
	}
}
