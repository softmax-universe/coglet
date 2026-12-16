package main

import (
	"bytes"
	"encoding/json"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"

	surface "github.com/softmax-universe/coglet/sdk/surface-go"
)

const catalogJSON = `{"revision":"catalog.v1","expected_revision":"catalog.v1","tools":[{"id":"walk","schema":" {\n  \"type\": \"object\", \"title\": \"看 <>&\"\n}\n"},{"id":"look","schema":"opaque: not JSON\n  exact bytes\t"}],"logical_time":20,"previous_logical_time":10,"window":{"start":10,"end":20},"history":{"coverage":{"start":0,"end":20},"complete":true,"invocations":[{"id":"call.1","tool_id":"walk","time":15}]},"request_full":[],"max_input_bytes":1048576}`
const walkSchema = " {\n  \"type\": \"object\", \"title\": \"看 <>&\"\n}\n"
const lookSchema = "opaque: not JSON\n  exact bytes\t"

func catalogArgs(t *testing.T, config string) []string {
	t.Helper()
	args := files(t, templateJSON, tailJSON)
	path := filepath.Join(t.TempDir(), "catalog.json")
	if err := os.WriteFile(path, []byte(config), 0600); err != nil {
		t.Fatal(err)
	}
	return append(args, "--catalog-config", path)
}
func runCatalog(t *testing.T, config string) (int, string, string) {
	t.Helper()
	var out, diagnostic bytes.Buffer
	code := run(catalogArgs(t, config), &out, &diagnostic)
	return code, out.String(), diagnostic.String()
}
func decodeGateway(t *testing.T, out string) map[string]string {
	t.Helper()
	var result map[string]string
	if err := json.Unmarshal([]byte(out), &result); err != nil {
		t.Fatal(err)
	}
	if len(result) != 2 {
		t.Fatal("not a two-key envelope")
	}
	for _, key := range []string{"system", "user"} {
		if _, ok := result[key]; !ok {
			t.Fatal("missing gateway key")
		}
	}
	return result
}
func projected(t *testing.T, config string) map[string]string {
	t.Helper()
	code, out, diagnostic := runCatalog(t, config)
	if code != 0 || diagnostic != "" {
		t.Fatalf("exit %d stderr %q", code, diagnostic)
	}
	return decodeGateway(t, out)
}
func entries(t *testing.T, gateway map[string]string) []map[string]string {
	t.Helper()
	var tail struct {
		Observations struct {
			Original json.RawMessage     `json:"observations"`
			Catalog  []map[string]string `json:"tool_catalog"`
		} `json:"observations"`
		Events  json.RawMessage `json:"events"`
		Goals   json.RawMessage `json:"goals"`
		Program json.RawMessage `json:"program"`
	}
	if err := json.Unmarshal([]byte(gateway["user"]), &tail); err != nil {
		t.Fatal(err)
	}
	if string(tail.Observations.Original) != `{"tick":1}` || string(tail.Events) != `[1]` || string(tail.Goals) != `["goal 1"]` || string(tail.Program) != `{"cursor":1}` {
		t.Fatal("tail input lost")
	}
	return tail.Observations.Catalog
}

func TestPlanCommandProjectsUnusedToolsFromCompleteHistory(t *testing.T) {
	got := entries(t, projected(t, catalogJSON))
	if len(got) != 2 || got[0]["id"] != "walk" || got[0]["schema"] != walkSchema || got[1]["id"] != "look" || len(got[1]) != 1 {
		t.Fatalf("projection: %#v", got)
	}
	// Acceptance exercises the actual executable, not just the in-process runner.
	cmd := exec.Command("go", append([]string{"run", "."}, catalogArgs(t, catalogJSON)...)...)
	actual, err := cmd.Output()
	if err != nil {
		t.Fatal(err)
	}
	if decodeGateway(t, string(actual))["user"] != projected(t, catalogJSON)["user"] {
		t.Fatal("subprocess differs")
	}
}
func TestPlanCommandRequestedSchemaRestoresExactGrantedBytes(t *testing.T) {
	config := strings.Replace(catalogJSON, `"request_full":[]`, `"request_full":["look"]`, 1)
	got := entries(t, projected(t, config))
	if len(got) != 2 || got[1]["schema"] != lookSchema || got[0]["schema"] != walkSchema {
		t.Fatalf("schema bytes changed: %#v", got)
	}
}
func TestPlanCommandIncompleteHistoryKeepsFullCatalog(t *testing.T) {
	for _, config := range []string{
		strings.Replace(catalogJSON, `"complete":true`, `"complete":false`, 1),
		strings.Replace(catalogJSON, `"coverage":{"start":0,"end":20}`, `"coverage":{"start":11,"end":20}`, 1),
		strings.Replace(catalogJSON, `"history":{"coverage":{"start":0,"end":20},"complete":true,"invocations":[{"id":"call.1","tool_id":"walk","time":15}]}`, `"history":null`, 1),
	} {
		got := entries(t, projected(t, config))
		if len(got) != 2 || got[0]["schema"] != walkSchema || got[1]["schema"] != lookSchema {
			t.Fatal("incomplete history deferred schemas")
		}
	}
}
func refuseCatalog(t *testing.T, config string) {
	t.Helper()
	code, out, diagnostic := runCatalog(t, config)
	if code == 0 || out != "" || diagnostic != "coglet-plan: invalid catalog config\n" {
		t.Fatalf("exit %d stdout %q stderr %q", code, out, diagnostic)
	}
}
func TestPlanCommandCatalogRevisionAndByteRefusalsEmitNoStdout(t *testing.T) {
	for _, config := range []string{
		strings.Replace(catalogJSON, `"expected_revision":"catalog.v1"`, `"expected_revision":"private.revision"`, 1),
		strings.Replace(catalogJSON, `"revision":"catalog.v1"`, `"revision":"invalid private revision"`, 1),
		strings.Replace(catalogJSON, `"max_input_bytes":1048576`, `"max_input_bytes":1`, 1),
		strings.Replace(catalogJSON, `"max_input_bytes":1048576`, `"max_input_bytes":0`, 1),
		strings.Replace(catalogJSON, `"max_input_bytes":1048576`, `"max_input_bytes":16777217`, 1),
	} {
		refuseCatalog(t, config)
	}
	got := projected(t, catalogJSON)
	n := len(got["system"]) + len(got["user"])
	exact := strings.Replace(catalogJSON, `"max_input_bytes":1048576`, `"max_input_bytes":`+itoa(n), 1)
	if projected(t, exact)["user"] != got["user"] {
		t.Fatal("inclusive limit")
	}
	refuseCatalog(t, strings.Replace(exact, `"max_input_bytes":`+itoa(n), `"max_input_bytes":`+itoa(n-1), 1))
	// Also verify nonzero/no stdout from the real main() refusal path.
	cmd := exec.Command("go", append([]string{"run", "."}, catalogArgs(t, strings.Replace(catalogJSON, `"max_input_bytes":1048576`, `"max_input_bytes":1`, 1))...)...)
	var out, diagnostic bytes.Buffer
	cmd.Stdout, cmd.Stderr = &out, &diagnostic
	if err := cmd.Run(); err == nil || out.Len() != 0 || !strings.Contains(diagnostic.String(), "invalid catalog config") || strings.Contains(diagnostic.String(), "opaque") {
		t.Fatal("subprocess refusal not private/atomic")
	}
}
func TestPlanCommandCatalogModePreservesStandingPrefix(t *testing.T) {
	a := projected(t, catalogJSON)
	b := projected(t, strings.Replace(catalogJSON, `"request_full":[]`, `"request_full":["look"]`, 1))
	if a["system"] != systemGolden || b["system"] != a["system"] || a["user"] == b["user"] {
		t.Fatal("standing prefix changed")
	}
}
func TestPlanCommandLegacyOutputUnchanged(t *testing.T) {
	code, out, diagnostic := invoke(t, templateJSON, tailJSON)
	const golden = "{\"system\":\"{\\\"identity\\\":\\\"planner é\\\",\\\"instructions\\\":\\\"Use the kit. Return only the fixed reply schema.\\\",\\\"kit\\\":[\\\"walk\\\",\\\"look\\\"],\\\"reply_schema\\\":{\\\"required\\\":[\\\"steps\\\"],\\\"type\\\":\\\"object\\\"}}\",\"user\":\"{\\\"observations\\\":{\\\"tick\\\":1},\\\"events\\\":[1],\\\"goals\\\":[\\\"goal 1\\\"],\\\"program\\\":{\\\"cursor\\\":1}}\"}\n"
	if code != 0 || diagnostic != "" || out != golden {
		t.Fatalf("legacy bytes changed: %q", out)
	}
}

func TestPlanCommandCatalogRejectsMalformedEvidence(t *testing.T) {
	for name, config := range map[string]string{
		"duplicate":            strings.Replace(catalogJSON, `"revision":`, `"revision":"private","revision":`, 1),
		"nested duplicate":     strings.Replace(catalogJSON, `"start":0`, `"start":0,"\u0073tart":0`, 1),
		"unknown":              strings.Replace(catalogJSON, `"complete":true`, `"complete":true,"extra":null`, 1),
		"wrong case":           strings.Replace(catalogJSON, `"tools":`, `"Tools":`, 1),
		"missing":              strings.Replace(catalogJSON, `"request_full":[],`, ``, 1),
		"null tools":           strings.Replace(catalogJSON, `"request_full":[]`, `"request_full":null`, 1),
		"tool shape":           strings.Replace(catalogJSON, `"id":"walk","schema":`, `"id":"walk","extra":null,"schema":`, 1),
		"schema type":          strings.Replace(catalogJSON, `"schema":"opaque: not JSON\n  exact bytes\t"`, `"schema":{}`, 1),
		"unknown request":      strings.Replace(catalogJSON, `"request_full":[]`, `"request_full":["private.unknown"]`, 1),
		"duplicate request":    strings.Replace(catalogJSON, `"request_full":[]`, `"request_full":["look","look"]`, 1),
		"duplicate tool":       strings.Replace(catalogJSON, `"id":"look"`, `"id":"walk"`, 1),
		"unknown history tool": strings.Replace(catalogJSON, `"tool_id":"walk"`, `"tool_id":"private.unknown"`, 1),
		"history bool":         strings.Replace(catalogJSON, `"complete":true`, `"complete":null`, 1),
		"history shape":        strings.Replace(catalogJSON, `"invocations":[`, `"extra":null,"invocations":[`, 1),
		"event shape":          strings.Replace(catalogJSON, `"time":15`, `"Time":15`, 1),
		"event outside":        strings.Replace(catalogJSON, `"time":15`, `"time":20`, 1),
		"clock regression":     strings.Replace(catalogJSON, `"previous_logical_time":10`, `"previous_logical_time":21`, 1),
		"future coverage":      strings.Replace(catalogJSON, `"logical_time":20`, `"logical_time":19`, 1),
		"negative window":      strings.Replace(catalogJSON, `"start":10`, `"start":-1`, 1),
		"integer type":         strings.Replace(catalogJSON, `"logical_time":20`, `"logical_time":"20"`, 1),
		"float":                strings.Replace(catalogJSON, `"logical_time":20`, `"logical_time":20.0`, 1),
		"trailing":             catalogJSON + ` {}`,
		"surrogate":            strings.Replace(catalogJSON, "opaque", `\ud800`, 1),
		"encoding":             strings.Replace(catalogJSON, "opaque", "\xff", 1),
		"file limit":           catalogJSON + strings.Repeat(" ", maxFileBytes),
		"depth":                strings.Replace(catalogJSON, `"request_full":[]`, `"request_full":`+strings.Repeat("[", 65)+`0`+strings.Repeat("]", 65), 1),
	} {
		t.Run(name, func(t *testing.T) { refuseCatalog(t, config) })
	}
}

func itoa(n int) string { // Marshal only a local integer, never private data.
	raw, _ := json.Marshal(n)
	return string(raw)
}
func TestPlanCommandCatalogSDKBoundsAndFiles(t *testing.T) {
	// Generate valid JSON beyond individual SDK cardinality/schema bounds, below
	// the config file bound. These must not bypass validation through decoding.
	var obj map[string]any
	if err := json.Unmarshal([]byte(catalogJSON), &obj); err != nil {
		t.Fatal(err)
	}
	check := func(t *testing.T, key string, value any) {
		t.Helper()
		old := obj[key]
		obj[key] = value
		raw, err := json.Marshal(obj)
		if err != nil {
			t.Fatal(err)
		}
		refuseCatalog(t, string(raw))
		obj[key] = old
	}
	many := make([]any, surface.MaxToolDeferralTools+1)
	for i := range many {
		many[i] = map[string]any{"id": "tool." + itoa(i), "schema": "s"}
	}
	check(t, "tools", many)
	check(t, "request_full", make([]string, surface.MaxToolDeferralTools+1))
	check(t, "tools", []any{map[string]any{"id": "walk", "schema": strings.Repeat("x", surface.MaxToolDeferralSchemaBytes+1)}})
	events := make([]any, surface.MaxToolDeferralInvocations+1)
	for i := range events {
		events[i] = map[string]any{"id": "call." + itoa(i), "tool_id": "walk", "time": 15}
	}
	check(t, "history", map[string]any{"coverage": map[string]int{"start": 0, "end": 20}, "complete": true, "invocations": events})
	for _, path := range []string{"", t.TempDir(), filepath.Join(t.TempDir(), "absent")} {
		var out, diagnostic bytes.Buffer
		args := append(files(t, templateJSON, tailJSON), "--catalog-config", path)
		if run(args, &out, &diagnostic) == 0 || out.Len() != 0 || diagnostic.String() != "coglet-plan: invalid catalog config\n" {
			t.Fatal("non-file accepted")
		}
	}
	args := catalogArgs(t, catalogJSON)
	before, err := os.Stat(args[5])
	if err != nil {
		t.Fatal(err)
	}
	if err := os.Chmod(args[5], 0400); err != nil {
		t.Fatal(err)
	}
	var out, diagnostic bytes.Buffer
	if run(args, &out, &diagnostic) != 0 {
		t.Fatal(diagnostic.String())
	}
	after, err := os.Stat(args[5])
	if err != nil {
		t.Fatal(err)
	}
	raw, err := os.ReadFile(args[5])
	if err != nil {
		t.Fatal(err)
	}
	if string(raw) != catalogJSON || !before.ModTime().Equal(after.ModTime()) || after.Mode().Perm() != 0400 {
		t.Fatal("config modified")
	}
}
