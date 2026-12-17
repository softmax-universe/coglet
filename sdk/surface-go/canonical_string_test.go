package surface

import "testing"

// Canonical strings retain Unicode/HTML and distinguish actual separators from
// literal escape text; changing these bytes changes diary and capsule digests.
func TestCanonicalStringConsumers(t *testing.T) {
	cases := []struct{ input, want string }{
		{"", `""`},
		{"\"\\\b\f\n\r\t", `"\"\\\b\f\n\r\t"`},
		{"<>&\u2028\u2029é😀", "\"<>&\u2028\u2029é😀\""},
		{`\u2028\u2029`, `"\\u2028\\u2029"`},
		{string([]byte{0xff, 0xfe}), "\"��\""},
	}
	const hex = "0123456789abcdef"
	for c := byte(0); c < 32; c++ {
		want := `"\u00` + string([]byte{hex[c>>4], hex[c&15]}) + `"`
		if short, ok := map[byte]string{8: `\b`, 9: `\t`, 10: `\n`, 12: `\f`, 13: `\r`}[c]; ok {
			want = `"` + short + `"`
		}
		cases = append(cases, struct{ input, want string }{string([]byte{c}), want})
	}
	for _, tc := range cases {
		for name, quote := range map[string]func(string) string{
			"diary": diaryQuote, "capsule": capsuleString,
			"planning": func(s string) string { return string(appendJSONString(nil, s)) },
		} {
			if got := quote(tc.input); got != tc.want {
				t.Errorf("%s(%q) = %q, want %q", name, tc.input, got, tc.want)
			}
		}
		if got := string(appendJSONString([]byte("prefix:"), tc.input)); got != "prefix:"+tc.want {
			t.Errorf("appendJSONString did not preserve prefix: %q", got)
		}
	}
}
