package surface_test

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"reflect"
	"strings"
	"testing"
	"unicode/utf8"

	surface "github.com/softmax-universe/coglet/sdk/surface-go"
)

var (
	searchSchema = []byte("search-schema")
	readSchema   = []byte("read-schema")
	writeSchema  = []byte("write-schema-bytes")
)

type toolJSON struct {
	ID     string `json:"id"`
	Schema []byte `json:"schema,omitempty"`
}

func mustWindow(t *testing.T, start, end int64) surface.ToolDeferralWindow {
	t.Helper()
	w, err := surface.NewToolDeferralWindow(start, end)
	if err != nil {
		t.Fatal(err)
	}
	return w
}

func policy(t *testing.T) surface.ToolDeferralPolicy {
	t.Helper()
	return surface.ToolDeferralPolicy{Window: mustWindow(t, 10, 20)}
}

func tool(id string, schema []byte) surface.ToolDeferralTool {
	return surface.ToolDeferralTool{ID: id, Schema: schema}
}

func catalog(t *testing.T) *surface.ToolDeferralCatalog {
	t.Helper()
	c, err := surface.NewToolDeferralCatalog([]surface.ToolDeferralTool{
		tool("search:v1", searchSchema),
		tool("read:v1", readSchema),
		tool("write:v1", writeSchema),
	})
	if err != nil {
		t.Fatal(err)
	}
	return c
}

func history(t *testing.T, complete bool, start, end int64, events []surface.ToolDeferralInvocation) *surface.ToolDeferralHistory {
	t.Helper()
	return &surface.ToolDeferralHistory{
		Coverage:    mustWindow(t, start, end),
		Complete:    complete,
		Invocations: events,
	}
}

func call(toolID, id string, time int64) surface.ToolDeferralInvocation {
	return surface.ToolDeferralInvocation{ID: id, ToolID: toolID, Time: time}
}

func kinds(p surface.ToolDeferralProjection) [][2]string {
	out := make([][2]string, len(p.Entries))
	for i, e := range p.Entries {
		out[i] = [2]string{e.ID, string(e.Presentation)}
	}
	return out
}

func counts(p surface.ToolDeferralProjection) []*int {
	out := make([]*int, len(p.Entries))
	for i, e := range p.Entries {
		out[i] = e.InvocationCount
	}
	return out
}

func pint(n int) *int { return &n }

func TestToolDeferralEmptyAndMixedHistory(t *testing.T) {
	c := catalog(t)
	p := policy(t)

	mixed, err := c.Project(p, history(t, true, 0, 100, []surface.ToolDeferralInvocation{
		call("search:v1", "c1", 12),
	}), nil)
	if err != nil {
		t.Fatal(err)
	}
	if !mixed.HistoryEligible {
		t.Fatal("mixed complete history should be eligible")
	}
	if got, want := kinds(mixed), [][2]string{
		{"search:v1", string(surface.ToolDeferralFull)},
		{"read:v1", string(surface.ToolDeferralNamesOnly)},
		{"write:v1", string(surface.ToolDeferralNamesOnly)},
	}; !reflect.DeepEqual(got, want) {
		t.Fatalf("mixed kinds %v, want %v", got, want)
	}
	if got, want := counts(mixed), []*int{pint(1), pint(0), pint(0)}; !reflect.DeepEqual(got, want) {
		t.Fatalf("mixed counts %v, want %v", got, want)
	}

	incomplete, err := c.Project(p, history(t, false, 0, 100, []surface.ToolDeferralInvocation{
		call("search:v1", "c1", 12),
	}), nil)
	if err != nil {
		t.Fatal(err)
	}
	if incomplete.HistoryEligible {
		t.Fatal("incomplete history must not defer")
	}
	for _, e := range incomplete.Entries {
		if e.Presentation != surface.ToolDeferralFull || e.InvocationCount != nil {
			t.Fatalf("incomplete entry %+v", e)
		}
	}

	narrow, err := c.Project(p, history(t, true, 10, 15, []surface.ToolDeferralInvocation{
		call("search:v1", "c1", 12),
	}), nil)
	if err != nil {
		t.Fatal(err)
	}
	if narrow.HistoryEligible {
		t.Fatal("narrow coverage must not defer")
	}

	missing, err := c.Project(p, nil, nil)
	if err != nil {
		t.Fatal(err)
	}
	if missing.HistoryEligible {
		t.Fatal("missing history must not defer")
	}

	empty, err := c.Project(p, history(t, true, 0, 100, nil), nil)
	if err != nil {
		t.Fatal(err)
	}
	if !empty.HistoryEligible {
		t.Fatal("empty complete history should be eligible")
	}
	for _, e := range empty.Entries {
		if e.Presentation != surface.ToolDeferralNamesOnly {
			t.Fatalf("empty history kept full schema: %+v", e)
		}
		if e.InvocationCount == nil || *e.InvocationCount != 0 {
			t.Fatalf("empty history count %+v", e.InvocationCount)
		}
	}
}

func TestToolDeferralUsedUnusedProjection(t *testing.T) {
	c := catalog(t)
	p := policy(t)
	got, err := c.Project(p, history(t, true, 0, 100, []surface.ToolDeferralInvocation{
		call("search:v1", "c1", 10),
		call("search:v1", "c2", 19),
	}), []string{"write:v1"})
	if err != nil {
		t.Fatal(err)
	}
	if kinds(got)[0][1] != string(surface.ToolDeferralFull) || !bytes.Equal(got.Entries[0].Schema, searchSchema) {
		t.Fatalf("used tool lost full schema: %+v", got.Entries[0])
	}
	if got.Entries[1].Presentation != surface.ToolDeferralNamesOnly || got.Entries[1].Schema != nil {
		t.Fatalf("unused tool not names-only: %+v", got.Entries[1])
	}
	if got.Entries[2].Presentation != surface.ToolDeferralFull || !bytes.Equal(got.Entries[2].Schema, writeSchema) {
		t.Fatalf("requested unused tool not restored full: %+v", got.Entries[2])
	}
	if got, want := counts(got), []*int{pint(2), pint(0), pint(0)}; !reflect.DeepEqual(got, want) {
		t.Fatalf("counts %v", got)
	}

	stale, err := c.Project(p, history(t, true, 0, 100, []surface.ToolDeferralInvocation{
		call("search:v1", "old", 0),
		call("read:v1", "in", 15),
	}), nil)
	if err != nil {
		t.Fatal(err)
	}
	if got, want := kinds(stale), [][2]string{
		{"search:v1", string(surface.ToolDeferralNamesOnly)},
		{"read:v1", string(surface.ToolDeferralFull)},
		{"write:v1", string(surface.ToolDeferralNamesOnly)},
	}; !reflect.DeepEqual(got, want) {
		t.Fatalf("stale window %v, want %v", got, want)
	}
}

func TestToolDeferralExactAndOverBounds(t *testing.T) {
	exactTools := make([]surface.ToolDeferralTool, surface.MaxToolDeferralTools)
	for i := range exactTools {
		exactTools[i] = tool(fmt.Sprintf("t%d", i), []byte("a"))
	}
	c, err := surface.NewToolDeferralCatalog(exactTools)
	if err != nil || len(c.Tools()) != surface.MaxToolDeferralTools {
		t.Fatalf("exact tool bound: %v %d", err, len(c.Tools()))
	}
	over := append(append([]surface.ToolDeferralTool{}, exactTools...), tool("t128", []byte("a")))
	if _, err := surface.NewToolDeferralCatalog(over); !errors.Is(err, surface.ErrToolDeferralResourceExhausted) {
		t.Fatalf("over tool bound: %v", err)
	}

	if _, err := surface.NewToolDeferralCatalog([]surface.ToolDeferralTool{
		tool("x", make([]byte, surface.MaxToolDeferralSchemaBytes+1)),
	}); !errors.Is(err, surface.ErrToolDeferralResourceExhausted) {
		t.Fatalf("over schema: %v", err)
	}
	if _, err := surface.NewToolDeferralCatalog([]surface.ToolDeferralTool{
		tool("x", make([]byte, surface.MaxToolDeferralSchemaBytes)),
	}); err != nil {
		t.Fatalf("exact schema: %v", err)
	}
	if _, err := surface.NewToolDeferralCatalog([]surface.ToolDeferralTool{tool("x", nil)}); !errors.Is(err, surface.ErrToolDeferralResourceExhausted) {
		t.Fatalf("empty schema: %v", err)
	}

	big := make([]surface.ToolDeferralTool, 17)
	chunk := make([]byte, 65_536)
	for i := range big {
		big[i] = tool(fmt.Sprintf("b%d", i), chunk)
	}
	if _, err := surface.NewToolDeferralCatalog(big); !errors.Is(err, surface.ErrToolDeferralResourceExhausted) {
		t.Fatalf("over catalog bytes: %v", err)
	}

	if _, err := surface.NewToolDeferralCatalog(big[:16]); err != nil {
		t.Fatalf("exact catalog bytes: %v", err)
	}
	if _, err := surface.NewToolDeferralCatalog([]surface.ToolDeferralTool{tool("x", []byte{0xff})}); !errors.Is(err, surface.ErrToolDeferralInvalidUTF8) {
		t.Fatalf("invalid schema utf8: %v", err)
	}
	cat := catalog(t)
	p := policy(t)
	events := make([]surface.ToolDeferralInvocation, surface.MaxToolDeferralInvocations+1)
	for i := range events {
		events[i] = call("search:v1", fmt.Sprintf("i%d", i), 10)
	}
	if _, err := cat.Project(p, history(t, true, 0, 100, events), nil); !errors.Is(err, surface.ErrToolDeferralResourceExhausted) {
		t.Fatalf("over invocations: %v", err)
	}
	exactInv := events[:surface.MaxToolDeferralInvocations]
	if _, err := cat.Project(p, history(t, true, 0, 100, exactInv), nil); err != nil {
		t.Fatalf("exact invocations: %v", err)
	}

	tooManyIDs := make([]string, surface.MaxToolDeferralTools+1)
	for i := range tooManyIDs {
		tooManyIDs[i] = fmt.Sprintf("search:v1%d", i)
	}
	if _, err := cat.Project(p, nil, tooManyIDs); !errors.Is(err, surface.ErrToolDeferralResourceExhausted) {
		t.Fatalf("over requested: %v", err)
	}

	if _, err := surface.NewToolDeferralWindow(5, 5); !errors.Is(err, surface.ErrToolDeferralInvalidWindow) {
		t.Fatalf("empty window: %v", err)
	}
	if _, err := surface.NewToolDeferralWindow(-1, 2); !errors.Is(err, surface.ErrToolDeferralInvalidWindow) {
		t.Fatalf("negative window: %v", err)
	}
	if _, err := surface.NewToolDeferralWindow(0, surface.MaxToolDeferralTime+1); !errors.Is(err, surface.ErrToolDeferralInvalidWindow) {
		t.Fatalf("oversized window: %v", err)
	}
	if _, err := cat.Project(surface.ToolDeferralPolicy{}, nil, nil); !errors.Is(err, surface.ErrToolDeferralInvalidPolicy) {
		t.Fatalf("zero policy: %v", err)
	}
	if _, err := cat.Project(surface.ToolDeferralPolicy{Window: surface.ToolDeferralWindow{Start: -4, End: 10}}, nil, nil); !errors.Is(err, surface.ErrToolDeferralInvalidPolicy) {
		t.Fatalf("negative policy: %v", err)
	}

	if _, err := surface.NewToolDeferralCatalog([]surface.ToolDeferralTool{tool("", searchSchema)}); !errors.Is(err, surface.ErrToolDeferralInvalidIdentity) {
		t.Fatalf("empty id: %v", err)
	}
	if _, err := surface.NewToolDeferralCatalog([]surface.ToolDeferralTool{tool(strings.Repeat("a", 129), searchSchema)}); !errors.Is(err, surface.ErrToolDeferralInvalidIdentity) {
		t.Fatalf("long id: %v", err)
	}
	if _, err := surface.NewToolDeferralCatalog([]surface.ToolDeferralTool{tool("é", searchSchema)}); !errors.Is(err, surface.ErrToolDeferralInvalidIdentity) {
		t.Fatalf("non-ascii id: %v", err)
	}
	invalid := string([]byte{0xff})
	if utf8.ValidString(invalid) {
		t.Fatal("fixture is valid utf-8")
	}
	if _, err := surface.NewToolDeferralCatalog([]surface.ToolDeferralTool{tool(invalid, searchSchema)}); !errors.Is(err, surface.ErrToolDeferralInvalidUTF8) {
		t.Fatalf("invalid utf-8: %v", err)
	}
}

func TestToolDeferralUnknownNames(t *testing.T) {
	c := catalog(t)
	p := policy(t)
	h := history(t, true, 0, 100, []surface.ToolDeferralInvocation{call("search:v1", "c1", 12)})
	if _, err := c.Project(p, h, []string{"nope"}); !errors.Is(err, surface.ErrToolDeferralUnknownID) {
		t.Fatalf("unknown request: %v", err)
	}
	if _, err := c.Project(p, history(t, true, 0, 100, []surface.ToolDeferralInvocation{
		call("missing:v1", "c1", 12),
	}), nil); !errors.Is(err, surface.ErrToolDeferralUnknownID) {
		t.Fatalf("unknown invocation tool: %v", err)
	}
	if _, err := c.RestoreGranted([]string{"ghost"}); !errors.Is(err, surface.ErrToolDeferralUnknownID) {
		t.Fatalf("unknown restore: %v", err)
	}
	if _, err := c.Project(p, h, []string{"read:v1", "read:v1"}); !errors.Is(err, surface.ErrToolDeferralDuplicateID) {
		t.Fatalf("dup request: %v", err)
	}
	if _, err := c.Project(p, history(t, true, 0, 100, []surface.ToolDeferralInvocation{
		call("search:v1", "dup", 10),
		call("read:v1", "dup", 11),
	}), nil); !errors.Is(err, surface.ErrToolDeferralDuplicateID) {
		t.Fatalf("dup invocation: %v", err)
	}
	if _, err := surface.NewToolDeferralCatalog([]surface.ToolDeferralTool{
		tool("same", searchSchema), tool("same", readSchema),
	}); !errors.Is(err, surface.ErrToolDeferralDuplicateID) {
		t.Fatalf("dup catalog: %v", err)
	}
	if _, err := c.RestoreGranted([]string{"read:v1", "read:v1"}); !errors.Is(err, surface.ErrToolDeferralDuplicateID) {
		t.Fatalf("dup restore: %v", err)
	}
	if _, err := c.Project(p, history(t, true, 0, 100, []surface.ToolDeferralInvocation{
		call("search:v1", "a", 12),
		call("read:v1", "b", 11),
	}), nil); !errors.Is(err, surface.ErrToolDeferralTimeRegression) {
		t.Fatalf("time regression: %v", err)
	}
	if _, err := c.Project(p, history(t, true, 0, 100, []surface.ToolDeferralInvocation{
		call("search:v1", "a", 12),
		call("read:v1", "b", 12),
	}), nil); err != nil {
		t.Fatalf("equal time: %v", err)
	}
	if _, err := c.Project(p, history(t, true, 0, 100, []surface.ToolDeferralInvocation{
		call("search:v1", "a", 100),
	}), nil); !errors.Is(err, surface.ErrToolDeferralEventOutside) {
		t.Fatalf("outside coverage: %v", err)
	}
}

func TestToolDeferralDeterministicRepeat(t *testing.T) {
	c := catalog(t)
	p := policy(t)
	h := history(t, true, 0, 100, []surface.ToolDeferralInvocation{
		call("write:v1", "later", 18),
		call("search:v1", "earlier", 18),
	})
	first, err := c.Project(p, h, []string{"read:v1"})
	if err != nil {
		t.Fatal(err)
	}
	second, err := c.Project(p, h, []string{"read:v1"})
	if err != nil {
		t.Fatal(err)
	}
	if !reflect.DeepEqual(first, second) {
		t.Fatal("repeat projection differed")
	}
	if got := []string{first.Entries[0].ID, first.Entries[1].ID, first.Entries[2].ID}; !reflect.DeepEqual(got, []string{"search:v1", "read:v1", "write:v1"}) {
		t.Fatalf("catalog order %v", got)
	}
	restored, err := c.RestoreGranted([]string{"write:v1", "search:v1"})
	if err != nil {
		t.Fatal(err)
	}
	if got := []string{restored[0].ID, restored[1].ID}; !reflect.DeepEqual(got, []string{"search:v1", "write:v1"}) {
		t.Fatalf("restore order %v", got)
	}
	originalByte := searchSchema[0]
	defer func() { searchSchema[0] = originalByte }()
	searchSchema[0] = ' '
	again, err := c.Project(p, h, nil)
	if err != nil {
		t.Fatal(err)
	}
	if again.Entries[0].Presentation != surface.ToolDeferralFull || !bytes.Equal(again.Entries[0].Schema, []byte("search-schema")) {
		t.Fatalf("catalog mutated by later caller write: %q", again.Entries[0].Schema)
	}
}

func TestToolDeferralImmutableInputs(t *testing.T) {
	schema := []byte("search-schema")
	original := []surface.ToolDeferralTool{tool("search:v1", schema)}
	c, err := surface.NewToolDeferralCatalog(original)
	if err != nil {
		t.Fatal(err)
	}
	p := policy(t)
	if _, err := c.Project(p, history(t, true, 0, 30, nil), nil); err != nil {
		t.Fatal(err)
	}
	original[0].ID = "mutated"
	original[0].Schema[0] = 'X'
	if original[0].ID != "mutated" {
		t.Fatal("fixture")
	}
	tools := c.Tools()
	if tools[0].ID != "search:v1" || !bytes.Equal(tools[0].Schema, []byte("search-schema")) {
		t.Fatalf("catalog mutated from caller slice: %+v", tools[0])
	}
	tools[0].Schema[0] = 'Y'
	restored, err := c.RestoreGranted([]string{"search:v1"})
	if err != nil {
		t.Fatal(err)
	}
	if !bytes.Equal(restored[0].Schema, []byte("search-schema")) {
		t.Fatalf("restore used mutated copy: %q", restored[0].Schema)
	}
	restored[0].Schema[0] = 'Z'
	again := c.Tools()
	if !bytes.Equal(again[0].Schema, []byte("search-schema")) {
		t.Fatalf("tools() alias: %q", again[0].Schema)
	}
}

func TestToolDeferralAccountingAgainstEncodedBytes(t *testing.T) {
	c := catalog(t)
	p := policy(t)
	proj, err := c.Project(p, history(t, true, 0, 100, []surface.ToolDeferralInvocation{
		call("search:v1", "c1", 12),
	}), nil)
	if err != nil {
		t.Fatal(err)
	}
	if proj.Accounting.Basis != "serialized_bytes" || proj.Accounting.MeasuredProviderSavings != nil {
		t.Fatalf("invented savings: %+v", proj.Accounting)
	}
	full := []toolJSON{
		{ID: "search:v1", Schema: searchSchema},
		{ID: "read:v1", Schema: readSchema},
		{ID: "write:v1", Schema: writeSchema},
	}
	presented := []toolJSON{
		{ID: "search:v1", Schema: searchSchema},
		{ID: "read:v1"},
		{ID: "write:v1"},
	}
	fullRaw, err := json.Marshal(full)
	if err != nil {
		t.Fatal(err)
	}
	presentedRaw, err := json.Marshal(presented)
	if err != nil {
		t.Fatal(err)
	}
	if proj.Accounting.FullCatalogBytes != len(fullRaw) || proj.Accounting.PresentedBytes != len(presentedRaw) {
		t.Fatalf("accounting %d/%d, encoded %d/%d", proj.Accounting.FullCatalogBytes, proj.Accounting.PresentedBytes, len(fullRaw), len(presentedRaw))
	}
	if proj.Accounting.OverheadBytes != len(fullRaw)-len(presentedRaw) {
		t.Fatalf("overhead %d, want %d", proj.Accounting.OverheadBytes, len(fullRaw)-len(presentedRaw))
	}
	if !bytes.Equal(proj.CatalogJSON, presentedRaw) || proj.Accounting.PresentedBytes != len(proj.CatalogJSON) {
		t.Fatal("accounting not bound to returned bytes")
	}
	if proj.Accounting.OverheadBytes <= 0 {
		t.Fatal("deferred schemas must shrink encoded bytes")
	}

	empty, err := surface.NewToolDeferralCatalog(nil)
	if err != nil {
		t.Fatal(err)
	}
	zero, err := empty.Project(p, nil, nil)
	if err != nil {
		t.Fatal(err)
	}
	emptyRaw, err := json.Marshal([]toolJSON{})
	if err != nil {
		t.Fatal(err)
	}
	if zero.Accounting.FullCatalogBytes != len(emptyRaw) || zero.Accounting.PresentedBytes != len(emptyRaw) || zero.Accounting.OverheadBytes != 0 {
		t.Fatalf("empty accounting %+v encoded %d", zero.Accounting, len(emptyRaw))
	}
	if len(zero.Entries) != 0 {
		t.Fatalf("empty entries %v", zero.Entries)
	}
}

func TestToolDeferralRestoreGrantedFromOriginalCatalog(t *testing.T) {
	schema := []byte("search-schema")
	c, err := surface.NewToolDeferralCatalog([]surface.ToolDeferralTool{tool("search:v1", schema)})
	if err != nil {
		t.Fatal(err)
	}
	proj, err := c.Project(policy(t), history(t, true, 0, 30, nil), nil)
	if err != nil {
		t.Fatal(err)
	}
	if proj.Entries[0].Presentation != surface.ToolDeferralNamesOnly {
		t.Fatal("expected names-only")
	}
	restored, err := c.RestoreGranted([]string{"search:v1"})
	if err != nil {
		t.Fatal(err)
	}
	if restored[0].ID != "search:v1" || !bytes.Equal(restored[0].Schema, []byte("search-schema")) {
		t.Fatalf("restore %+v", restored[0])
	}
	none, err := c.RestoreGranted(nil)
	if err != nil || len(none) != 0 {
		t.Fatalf("empty restore %v %v", none, err)
	}
	schema[0] = 'Q'
	again, err := c.RestoreGranted([]string{"search:v1"})
	if err != nil {
		t.Fatal(err)
	}
	if !bytes.Equal(again[0].Schema, []byte("search-schema")) {
		t.Fatalf("restore did not use original catalog bytes: %q", again[0].Schema)
	}
}
