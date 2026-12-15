package surface

import (
	"errors"
	"unicode/utf8"
)

// Reader-perspective bounds are inclusive local rendering limits, not wire
// limits or permissions. They match the Swift SDK renderer.
const (
	MaxReaderPerspectiveIDBytes     = 128
	MaxReaderPerspectiveNameBytes   = 256
	MaxReaderPerspectiveBindings    = 256
	MaxReaderPerspectiveInputBytes  = 16384
	MaxReaderPerspectiveOutputBytes = 65536
)

// ReaderPerspectiveName is one caller-supplied reader-local name. Use a slice,
// not a map, so duplicate IDs can be detected rather than silently overwritten.
// IDs are matched by exact UTF-8 bytes, without normalization or case folding.
type ReaderPerspectiveName struct {
	ID          string
	DisplayName string
}

// Refusals return an empty string, never partial output. Invalid UTF-8 is
// rejected in all supplied strings, even unused bindings and quoted text.
var (
	ErrReaderPerspectiveInvalidReader   = errors.New("reader perspective: invalid reader")
	ErrReaderPerspectiveInvalidID       = errors.New("reader perspective: invalid ID")
	ErrReaderPerspectiveNameTooLarge    = errors.New("reader perspective: name too large")
	ErrReaderPerspectiveTooManyBindings = errors.New("reader perspective: too many bindings")
	ErrReaderPerspectiveDuplicateID     = errors.New("reader perspective: duplicate ID")
	ErrReaderPerspectiveInputTooLarge   = errors.New("reader perspective: input too large")
	ErrReaderPerspectiveOutputTooLarge  = errors.New("reader perspective: output too large")
	ErrReaderPerspectiveInvalidUTF8     = errors.New("reader perspective: invalid UTF-8")
)

// RenderReaderPerspective is a pure, opt-in renderer of explicit {id}
// references. The caller owns the text and reader-local name pairs. It performs
// no recall, identity lookup, access control, storage, I/O, or prompt injection.
//
// Reader and binding IDs must be nonempty and at most 128 UTF-8 bytes. Display
// names may be empty and are at most 256 bytes. At most 256 bindings, 16384 input
// bytes and 65536 output bytes are accepted, inclusively. All strings must be
// valid UTF-8. Excesses refuse, never truncate; duplicate binding IDs refuse
// even when names agree or the binding is unused or names the reader itself.
//
// References end at the next } and are valid only when nonempty and containing
// neither { nor a double quote. Valid unquoted reference IDs obey the ID bound;
// malformed or quoted text is literal. A malformed opener is copied and scanning
// resumes at the next byte, so an inner valid opener may still render.
// Unescaped double quotes protect through their closing quote or end of input;
// a quote is escaped exactly when preceded by an odd run of backslashes.
// Backslashes do not escape braces. Unknown IDs render without their braces.
// Self renders as You only at the start of rendered output or after exactly
// ". ", "! " or "? "; otherwise you. Self takes precedence over a supplied name.
// Names are opaque: never reparsed or markup-escaped. This is not an output
// sanitizer; callers remain responsible for their destination's escaping rules.
func RenderReaderPerspective(text, reader string, names []ReaderPerspectiveName) (string, error) {
	if reader == "" || len(reader) > MaxReaderPerspectiveIDBytes {
		return "", ErrReaderPerspectiveInvalidReader
	}
	if len(text) > MaxReaderPerspectiveInputBytes {
		return "", ErrReaderPerspectiveInputTooLarge
	}
	if len(names) > MaxReaderPerspectiveBindings {
		return "", ErrReaderPerspectiveTooManyBindings
	}
	if !utf8.ValidString(reader) || !utf8.ValidString(text) {
		return "", ErrReaderPerspectiveInvalidUTF8
	}
	lookup := make(map[string]string, len(names))
	for _, name := range names {
		if name.ID == "" || len(name.ID) > MaxReaderPerspectiveIDBytes {
			return "", ErrReaderPerspectiveInvalidID
		}
		if len(name.DisplayName) > MaxReaderPerspectiveNameBytes {
			return "", ErrReaderPerspectiveNameTooLarge
		}
		if !utf8.ValidString(name.ID) || !utf8.ValidString(name.DisplayName) {
			return "", ErrReaderPerspectiveInvalidUTF8
		}
		if _, exists := lookup[name.ID]; exists {
			return "", ErrReaderPerspectiveDuplicateID
		}
		lookup[name.ID] = name.DisplayName
	}

	out := make([]byte, 0, len(text))
	quoted, oddSlashes := false, false
	for pos := 0; pos < len(text); {
		b := text[pos]
		if b == '"' && !oddSlashes {
			quoted = !quoted
		}
		oddSlashes = b == '\\' && !oddSlashes
		if b == '{' && !quoted {
			end, valid := pos+1, true
			for end < len(text) && text[end] != '}' {
				if text[end] == '{' || text[end] == '"' {
					valid = false
				}
				end++
			}
			if end < len(text) && end > pos+1 && valid {
				id := text[pos+1 : end]
				if len(id) > MaxReaderPerspectiveIDBytes {
					return "", ErrReaderPerspectiveInvalidID
				}
				replacement, known := lookup[id]
				if id == reader {
					n := len(out)
					boundary := n == 0 || (n >= 2 && out[n-1] == ' ' &&
						(out[n-2] == '.' || out[n-2] == '!' || out[n-2] == '?'))
					replacement = "you"
					if boundary {
						replacement = "You"
					}
				} else if !known {
					replacement = id
				}
				if len(replacement) > MaxReaderPerspectiveOutputBytes-len(out) {
					return "", ErrReaderPerspectiveOutputTooLarge
				}
				out = append(out, replacement...)
				pos = end + 1
				oddSlashes = false
				continue
			}
		}
		if len(out) == MaxReaderPerspectiveOutputBytes {
			return "", ErrReaderPerspectiveOutputTooLarge
		}
		out = append(out, b)
		pos++
	}
	// ASCII delimiters cannot split scalars in the validated UTF-8 inputs.
	return string(out), nil
}
