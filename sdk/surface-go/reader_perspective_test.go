package surface

import (
	"errors"
	"fmt"
	"strings"
	"testing"
)

func assertPerspective(t *testing.T, text, reader string, names []ReaderPerspectiveName, want string) {
	t.Helper()
	got, err := RenderReaderPerspective(text, reader, names)
	if err != nil || got != want {
		t.Fatalf("render(%q, %q) = %q, %v; want %q", text, reader, got, err, want)
	}
}

// Cases mirror the Swift contract, with byte-exact Go string comparisons.
func TestReaderPerspectiveGoldenParity(t *testing.T) {
	names := []ReaderPerspectiveName{{"ann", "Annie"}}
	for _, tc := range []struct{ text, reader, want string }{
		{"{ann} met {bob}. {bob} thanked {ann}.", "ann", "You met bob. bob thanked you."},
		{"{ann} met {bob}. {bob} thanked {ann}.", "bob", "Annie met you. You thanked Annie."},
		{"{ann} {unknown} {ANN}", "r", "Annie unknown ANN"},
		{"ann bob", "ann", "ann bob"},
		{"{r}. {r}! {r}? {r}, {r}\n{r}.  {r}\t{r}", "r", "You. You! You? You, you\nyou.  you\tyou"},
		{"{{ann}}", "r", "{Annie}"},
		{"{ann}{ann}", "ann", "Youyou"},
		{"", "r", ""},
	} {
		t.Run(tc.text+tc.reader, func(t *testing.T) { assertPerspective(t, tc.text, tc.reader, names, tc.want) })
	}
	assertPerspective(t, "{ann}", "r", nil, "ann")
	assertPerspective(t, "{ann}", "r", []ReaderPerspectiveName{{"ann", "Friend"}}, "Friend")
	assertPerspective(t, "{a}{r}", "r", []ReaderPerspectiveName{{"a", "Done. "}}, "Done. You")
	assertPerspective(t, "{a}{r}", "r", []ReaderPerspectiveName{{"a", ""}}, "You")
	assertPerspective(t, "{ann} {r}", "r", []ReaderPerspectiveName{{"ann", `"{r}"\`}}, `"{r}"\ you`)
	assertPerspective(t, "{ann}", "r", []ReaderPerspectiveName{{"ann", "<b>&"}}, "<b>&")
	exact := []ReaderPerspectiveName{{"é", "C"}, {"e\u0301", "D"}}
	assertPerspective(t, "{é} {e\u0301}", "r", exact, "C D")
	assertPerspective(t, "{é} {e\u0301}", "é", exact, "You D")
	assertPerspective(t, "{e\u0301}", "r", nil, "e\u0301")
	// No extra ID grammar: whitespace, controls and non-ASCII bytes are literal IDs.
	assertPerspective(t, "{\x00} {a b} {😀}", "\x00", []ReaderPerspectiveName{{"a b", "Space"}}, "You Space 😀")
	text := `{ann} saw {bob}. {bob} said "{ann}" then {ann} left.`
	for i := 0; i < 100; i++ {
		assertPerspective(t, text, "bob", names, `Annie saw you. You said "{ann}" then Annie left.`)
	}
}

func TestReaderPerspectiveQuotesAndEscapes(t *testing.T) {
	names := []ReaderPerspectiveName{{"ann", "Annie"}}
	quoted := "\"{ann} e\u0301 \\ {bob}\""
	assertPerspective(t, quoted, "ann", names, quoted)
	for count := 0; count <= 6; count++ {
		slash := strings.Repeat(`\`, count)
		outside, inside := "{ann}", "Annie"
		if count%2 == 1 {
			outside, inside = inside, outside
		}
		assertPerspective(t, `x `+slash+`"{ann}`, "r", names, `x `+slash+`"`+outside)
		assertPerspective(t, `"x `+slash+`"{ann}`, "r", names, `"x `+slash+`"`+inside)
	}
	assertPerspective(t, `\{ann}\"{ann}\" {ann}`, "r", names, `\Annie\"Annie\" Annie`)
	assertPerspective(t, `{ann} said "x \"{ann}\" y {ann}" then {ann}.`, "ann", names, `You said "x \"{ann}\" y {ann}" then you.`)
	assertPerspective(t, `{ann} "open \"{ann}\" {ann}`, "r", names, `Annie "open \"{ann}\" {ann}`)
	for _, literal := range []string{"{}", "{ann", `{a"nn}`, "}", "{", `{"ann}`} {
		assertPerspective(t, literal, "r", names, literal)
	}
	// Backslashes in an ID are not quotes, and replacements cannot change quote state.
	assertPerspective(t, `{a\} "{ann}" {ann}`, "r", []ReaderPerspectiveName{{`a\`, `"`}, {"ann", "Annie"}}, `" "{ann}" Annie`)
}

func refusePerspective(t *testing.T, text, reader string, names []ReaderPerspectiveName, want error) {
	t.Helper()
	out, err := RenderReaderPerspective(text, reader, names)
	if !errors.Is(err, want) || out != "" {
		t.Fatalf("refusal: got %q, %v; want empty, %v", out, err, want)
	}
}

func TestReaderPerspectiveBounds(t *testing.T) {
	// UTF-8 byte limits, not rune counts; exactly the inclusive Swift bounds.
	id, name := strings.Repeat("é", 64), strings.Repeat("é", 128)
	assertPerspective(t, "{"+id+"}", id, nil, "You")
	assertPerspective(t, "{"+id+"}", "r", []ReaderPerspectiveName{{id, name}}, name)
	bindings := make([]ReaderPerspectiveName, 256)
	for i := range bindings {
		bindings[i] = ReaderPerspectiveName{fmt.Sprint(i), ""}
	}
	assertPerspective(t, "{0}", "r", bindings, "")
	text := strings.Repeat("é", 8192)
	assertPerspective(t, text, "r", nil, text)
	expanded := strings.Repeat("{a}", 256)
	names := []ReaderPerspectiveName{{"a", name}}
	assertPerspective(t, expanded, "r", names, strings.Repeat(name, 256))
	refusePerspective(t, expanded+"x", "r", names, ErrReaderPerspectiveOutputTooLarge)
	refusePerspective(t, expanded+"{a}", "r", names, ErrReaderPerspectiveOutputTooLarge)
	// An empty replacement at the output bound is still legal.
	assertPerspective(t, expanded+"{empty}", "r", append(names, ReaderPerspectiveName{"empty", ""}), strings.Repeat(name, 256))
	refusePerspective(t, text+"x", "r", nil, ErrReaderPerspectiveInputTooLarge)
	refusePerspective(t, "", "r", append(bindings, ReaderPerspectiveName{"extra", ""}), ErrReaderPerspectiveTooManyBindings)
	refusePerspective(t, "", "", nil, ErrReaderPerspectiveInvalidReader)
	refusePerspective(t, "", id+"x", nil, ErrReaderPerspectiveInvalidReader)
	refusePerspective(t, "", "r", []ReaderPerspectiveName{{"", ""}}, ErrReaderPerspectiveInvalidID)
	refusePerspective(t, "", "r", []ReaderPerspectiveName{{id + "x", ""}}, ErrReaderPerspectiveInvalidID)
	refusePerspective(t, "", "r", []ReaderPerspectiveName{{"a", name + "x"}}, ErrReaderPerspectiveNameTooLarge)
	refusePerspective(t, "prefix {"+id+"x}", "r", nil, ErrReaderPerspectiveInvalidID)
	for _, n := range []string{"A", "B", ""} {
		refusePerspective(t, "", "a", []ReaderPerspectiveName{{"a", "A"}, {"a", n}}, ErrReaderPerspectiveDuplicateID)
	}
	literal := `"{` + id + `x}"`
	assertPerspective(t, literal, "r", nil, literal)
	literal = "{" + id + "x" // No closing brace, so not an ID to validate.
	assertPerspective(t, literal, "r", nil, literal)
	if MaxReaderPerspectiveIDBytes != 128 || MaxReaderPerspectiveNameBytes != 256 || MaxReaderPerspectiveBindings != 256 || MaxReaderPerspectiveInputBytes != 16384 || MaxReaderPerspectiveOutputBytes != 65536 {
		t.Fatal("parity limits changed")
	}
}

func TestReaderPerspectiveInvalidUTF8(t *testing.T) {
	for _, invalid := range []string{"\xff", "\xc0\xaf", "\xed\xa0\x80", "\xe2\x82"} {
		refusePerspective(t, invalid, "r", nil, ErrReaderPerspectiveInvalidUTF8)
		refusePerspective(t, `"`+invalid+`"`, "r", nil, ErrReaderPerspectiveInvalidUTF8)
		refusePerspective(t, "{"+invalid+"}", "r", nil, ErrReaderPerspectiveInvalidUTF8)
		refusePerspective(t, "", invalid, nil, ErrReaderPerspectiveInvalidUTF8)
		refusePerspective(t, "", "r", []ReaderPerspectiveName{{invalid, "unused"}}, ErrReaderPerspectiveInvalidUTF8)
		refusePerspective(t, "{r}", "r", []ReaderPerspectiveName{{"r", invalid}}, ErrReaderPerspectiveInvalidUTF8)
	}
	assertPerspective(t, "{�}", "r", []ReaderPerspectiveName{{"�", "valid replacement scalar"}}, "valid replacement scalar")
}
