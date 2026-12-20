package main

import (
	"bytes"
	"encoding/json"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
)

const templateJSON = `{"identity":"planner é","instructions":"Use the kit. Return only the fixed reply schema.","kit":["walk","look"],"reply_schema":{"type":"object","required":["steps"]}}`
const tailJSON = `{"observations":{"tick":1},"events":[1],"goals":["goal 1"],"program":{"cursor":1}}`
const systemGolden = `{"identity":"planner é","instructions":"Use the kit. Return only the fixed reply schema.","kit":["walk","look"],"reply_schema":{"required":["steps"],"type":"object"}}`

func files(t *testing.T, standing, tail string) []string {
	t.Helper()
	dir := t.TempDir()
	a, b := filepath.Join(dir, "standing.json"), filepath.Join(dir, "tail.json")
	for path, data := range map[string]string{a: standing, b: tail} {
		if err := os.WriteFile(path, []byte(data), 0600); err != nil {
			t.Fatal(err)
		}
	}
	return []string{"--template", a, "--tail", b}
}

func invoke(t *testing.T, standing, tail string) (int, string, string) {
	t.Helper()
	var out, err bytes.Buffer
	code := run(files(t, standing, tail), &out, &err)
	return code, out.String(), err.String()
}

func gateway(t *testing.T, standing, tail string) map[string]string {
	t.Helper()
	code, out, diagnostic := invoke(t, standing, tail)
	if code != 0 || diagnostic != "" {
		t.Fatalf("exit %d: %s", code, diagnostic)
	}
	var result map[string]string
	if err := json.Unmarshal([]byte(out), &result); err != nil {
		t.Fatal(err)
	}
	if len(result) != 2 {
		t.Fatalf("gateway keys: %v", result)
	}
	return result
}

func TestPlanCommandEmitsExactGatewayInput(t *testing.T) {
	code, out, diagnostic := invoke(t, templateJSON, tailJSON)
	expected, _ := json.Marshal(map[string]string{"system": systemGolden, "user": tailJSON})
	if code != 0 || diagnostic != "" || out != string(expected)+"\n" {
		t.Fatalf("exit %d stderr %q\n got %s\nwant %s", code, diagnostic, out, expected)
	}
	// Exercise the real entrypoint as well as the injectable command runner.
	cmd := exec.Command("go", append([]string{"run", "."}, files(t, templateJSON, tailJSON)...)...)
	actual, err := cmd.Output()
	if err != nil {
		t.Fatal(err)
	}
	if string(actual) != out {
		t.Fatalf("entrypoint emitted %q", actual)
	}
}

func TestPlanCommandTailChangesPreserveSystemBytes(t *testing.T) {
	a := gateway(t, templateJSON, tailJSON)
	b := gateway(t, templateJSON, strings.ReplaceAll(tailJSON, "1", "2"))
	if a["system"] != systemGolden || a["system"] != b["system"] || a["user"] == b["user"] {
		t.Fatal("prefix/tail separation")
	}
}

func TestPlanCommandPreservesKitOrderAndUnicode(t *testing.T) {
	standing := `{"kit":["看","walk","看"],"reply_schema":{"é":"café","z":"<>&","a":[null,true,false,-9223372036854775808,9223372036854775807]},"instructions":"Say \"hi\".\nThen plan.\t\\uD800","identity":"🦉\ud83d\ude00"}`
	want := `{"identity":"🦉😀","instructions":"Say \"hi\".\nThen plan.\t\\uD800","kit":["看","walk","看"],"reply_schema":{"a":[null,true,false,-9223372036854775808,9223372036854775807],"z":"<>&","é":"café"}}`
	got := gateway(t, standing, tailJSON)
	if got["system"] != want {
		t.Fatalf("got %s\nwant %s", got["system"], want)
	}
	if gateway(t, strings.Replace(standing, `["看","walk","看"]`, `["walk","看","看"]`, 1), tailJSON)["system"] == want {
		t.Fatal("kit was sorted")
	}
}

func TestPlanCommandRejectsDuplicateUnknownAndNonportableFields(t *testing.T) {
	cases := []struct{ name, standing, tail string }{
		{"duplicate top", strings.Replace(templateJSON, `"identity":`, `"identity":"x","identity":`, 1), tailJSON},
		{"duplicate nested", strings.Replace(templateJSON, `"type":"object"`, `"type":"object","\u0074ype":null`, 1), tailJSON},
		{"unknown", strings.Replace(templateJSON, `"identity":`, `"extra":0,"identity":`, 1), tailJSON},
		{"case alias", strings.Replace(templateJSON, `"identity"`, `"Identity"`, 1), tailJSON},
		{"missing", strings.Replace(templateJSON, `"kit":["walk","look"],`, "", 1), tailJSON},
		{"identity type", strings.Replace(templateJSON, `"planner é"`, `null`, 1), tailJSON},
		{"instructions type", strings.Replace(templateJSON, `"Use the kit. Return only the fixed reply schema."`, `[]`, 1), tailJSON},
		{"kit null", strings.Replace(templateJSON, `["walk","look"]`, `null`, 1), tailJSON},
		{"kit item", strings.Replace(templateJSON, `["walk","look"]`, `[1]`, 1), tailJSON},
		{"tail unknown", templateJSON, strings.Replace(tailJSON, `"program"`, `"other"`, 1)},
		{"tail duplicate", templateJSON, strings.Replace(tailJSON, `"tick":1`, `"tick":1,"tick":2`, 1)},
		{"UTF8", strings.Replace(templateJSON, "planner é", "bad\xff", 1), tailJSON},
		{"surrogate high", strings.Replace(templateJSON, "planner é", `\ud800`, 1), tailJSON},
		{"surrogate low", templateJSON, strings.Replace(tailJSON, `"goal 1"`, `"\udfff"`, 1)},
		{"surrogate mismatch", strings.Replace(templateJSON, "planner é", `\ud800\u0041`, 1), tailJSON},
		{"trailing", templateJSON + ` {}`, tailJSON},
		{"root array", `[]`, tailJSON},
	}
	for _, number := range []string{"1.0", "1e0", "1E1", "9223372036854775808", "-9223372036854775809", "NaN", "Infinity", "01", "+1"} {
		cases = append(cases, struct{ name, standing, tail string }{"number " + number, templateJSON, strings.Replace(tailJSON, `"tick":1`, `"tick":`+number, 1)})
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			code, out, diagnostic := invoke(t, tc.standing, tc.tail)
			if code == 0 || out != "" || diagnostic == "" {
				t.Fatalf("exit %d stdout %q stderr %q", code, out, diagnostic)
			}
			if strings.Contains(diagnostic, "planner") || strings.Contains(diagnostic, "goal") {
				t.Fatal("private input in diagnostic")
			}
		})
	}
}

func TestPlanCommandMalformedTailAndByteLimitsProduceNoStdout(t *testing.T) {
	for _, pair := range [][2]string{
		{templateJSON, tailJSON[:len(tailJSON)-1]},
		{templateJSON, tailJSON + " garbage"},
		{templateJSON, ""},
		{templateJSON, strings.Repeat(" ", maxFileBytes+1)},
		{strings.Repeat(" ", maxFileBytes+1), tailJSON},
		{templateJSON, strings.Replace(tailJSON, `{"tick":1}`, strings.Repeat("[", maxDepth+1)+"0"+strings.Repeat("]", maxDepth+1), 1)},
	} {
		code, out, diagnostic := invoke(t, pair[0], pair[1])
		if code == 0 || out != "" || diagnostic == "" {
			t.Fatalf("exit %d output %q", code, out)
		}
	}
	// Limit is inclusive and counts UTF-8 bytes, including whitespace.
	for _, pair := range [][2]string{
		{templateJSON + strings.Repeat(" ", maxFileBytes-len(templateJSON)), tailJSON},
		{templateJSON, tailJSON + strings.Repeat(" ", maxFileBytes-len(tailJSON))},
	} {
		gateway(t, pair[0], pair[1])
	}
}

func TestPlanCommandDoesNotModifyInputFiles(t *testing.T) {
	for _, tail := range []string{tailJSON, "malformed"} {
		args := files(t, templateJSON, tail)
		beforeA, _ := os.Stat(args[1])
		beforeB, _ := os.Stat(args[3])
		if err := os.Chmod(args[1], 0400); err != nil {
			t.Fatal(err)
		}
		if err := os.Chmod(args[3], 0400); err != nil {
			t.Fatal(err)
		}
		var out, diagnostic bytes.Buffer
		run(args, &out, &diagnostic)
		for _, item := range []struct {
			path, want string
			before     os.FileInfo
		}{{args[1], templateJSON, beforeA}, {args[3], tail, beforeB}} {
			data, err := os.ReadFile(item.path)
			if err != nil || string(data) != item.want {
				t.Fatal("input bytes changed")
			}
			after, _ := os.Stat(item.path)
			if !after.ModTime().Equal(item.before.ModTime()) || after.Mode().Perm() != 0400 {
				t.Fatal("input metadata changed")
			}
		}
	}
}

func TestPlanCommandRequiresExplicitFiles(t *testing.T) {
	good := files(t, templateJSON, tailJSON)
	for _, args := range [][]string{nil, {"--template", good[1]}, append(append([]string{}, good...), "extra"), {"--wat"}, {"--template", t.TempDir(), "--tail", good[3]}, {"--template", good[1], "--tail", filepath.Join(t.TempDir(), "absent")}} {
		var out, diagnostic bytes.Buffer
		if run(args, &out, &diagnostic) == 0 || out.Len() != 0 {
			t.Fatal("invalid arguments accepted")
		}
	}
}
