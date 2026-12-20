// Command coglet-prefix-audit audits caller-recorded acceptance offline.
package main

import (
	"bytes"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"strings"
	"syscall"
	"unicode/utf8"

	surface "github.com/softmax-universe/coglet/sdk/surface-go"
)

const (
	maxTotalBytes  = 1_048_576
	maxLineBytes   = 65_536
	maxRecords     = 4096
	maxStreams     = 128
	maxStreamBytes = 256
	maxOutputBytes = 524_288
	help           = "usage: coglet-prefix-audit RECORDS.jsonl\n"
	refusal        = "prefix audit: invalid or over-limit recording\n"
)

var errRecording = errors.New("invalid recording")

type record struct {
	stream   string
	accepted bool
	system   *string
}

type streamState struct {
	ordinal  int
	prefix   surface.PromptPrefixState
	previous int
}

type warningLine struct {
	PreviousRequestIndex int    `json:"previous_request_index"`
	PreviousSHA256       string `json:"previous_sha256"`
	RequestIndex         int    `json:"request_index"`
	StreamIndex          int    `json:"stream_index"`
	SystemSHA256         string `json:"system_sha256"`
}

// encoding/json replaces unpaired surrogates with U+FFFD. Validate escapes first
// so that malformed Unicode is refused, not silently turned into another prefix.
func validUnicode(raw []byte) bool {
	if !utf8.Valid(raw) {
		return false
	}
	for i := 0; i < len(raw); i++ {
		if raw[i] != '"' {
			continue
		}
		i++
		for ; i < len(raw) && raw[i] != '"'; i++ {
			if raw[i] != '\\' {
				continue
			}
			i++
			if i >= len(raw) {
				return false
			}
			if raw[i] != 'u' {
				continue
			}
			unit, ok := unicodeUnit(raw, i)
			if !ok {
				return false
			}
			i += 4
			if unit >= 0xdc00 && unit <= 0xdfff {
				return false
			}
			if unit >= 0xd800 && unit <= 0xdbff {
				if i+2 >= len(raw) || raw[i+1] != '\\' || raw[i+2] != 'u' {
					return false
				}
				low, ok := unicodeUnit(raw, i+2)
				if !ok || low < 0xdc00 || low > 0xdfff {
					return false
				}
				i += 6
			}
		}
	}
	return true
}

// pos points at the 'u', not the backslash.
func unicodeUnit(raw []byte, pos int) (uint16, bool) {
	if pos+4 >= len(raw) {
		return 0, false
	}
	var value uint16
	for _, c := range raw[pos+1 : pos+5] {
		value <<= 4
		switch {
		case c >= '0' && c <= '9':
			value += uint16(c - '0')
		case c >= 'a' && c <= 'f':
			value += uint16(c - 'a' + 10)
		case c >= 'A' && c <= 'F':
			value += uint16(c - 'A' + 10)
		default:
			return 0, false
		}
	}
	return value, true
}

func parseRecord(raw []byte) (record, error) {
	var r record
	if !validUnicode(raw) {
		return r, errRecording
	}
	d := json.NewDecoder(bytes.NewReader(raw))
	token, err := d.Token()
	if err != nil || token != json.Delim('{') {
		return r, errRecording
	}
	seen := make(map[string]bool, 3)
	for d.More() {
		token, err = d.Token()
		if err != nil {
			return r, errRecording
		}
		key, ok := token.(string)
		if !ok || seen[key] {
			return r, errRecording
		}
		seen[key] = true
		if key != "stream_id" && key != "accepted" && key != "system" {
			return r, errRecording
		}
		var value json.RawMessage
		if d.Decode(&value) != nil {
			return r, errRecording
		}
		if key == "accepted" {
			if bytes.Equal(value, []byte("true")) {
				r.accepted = true
			} else if !bytes.Equal(value, []byte("false")) {
				return r, errRecording
			}
		} else {
			if len(value) == 0 || value[0] != '"' {
				return r, errRecording
			}
			var text string
			if json.Unmarshal(value, &text) != nil {
				return r, errRecording
			}
			if key == "stream_id" {
				if len(text) == 0 || len(text) > maxStreamBytes {
					return r, errRecording
				}
				r.stream = text
			} else {
				r.system = &text
			}
		}
	}
	if token, err = d.Token(); err != nil || token != json.Delim('}') {
		return r, errRecording
	}
	if _, err = d.Token(); err != io.EOF {
		return r, errRecording
	}
	if !seen["stream_id"] || !seen["accepted"] {
		return r, errRecording
	}
	return r, nil
}

func blank(raw []byte) bool {
	for _, b := range raw {
		// Match Python bytes.strip(), not Unicode whitespace.
		if b != ' ' && (b < '\t' || b > '\r') {
			return false
		}
	}
	return true
}

// readLine does no buffered read-ahead: every read is within both remaining
// caps plus one refusal sentinel. The fixed line buffer bounds parsing memory.
func readLine(source io.Reader, line []byte, total int) ([]byte, error) {
	limit := min(maxLineBytes, maxTotalBytes-total) + 1
	for n := 0; n < limit; {
		got, err := source.Read(line[n : n+1])
		n += got
		if n > maxLineBytes || total+n > maxTotalBytes {
			return nil, errRecording
		}
		if err != nil && err != io.EOF {
			return nil, errRecording
		}
		if err == io.EOF || (got > 0 && line[n-1] == '\n') {
			return line[:n], nil
		}
		if got == 0 {
			return nil, errRecording
		}
	}
	return nil, errRecording
}

func audit(path string) ([]byte, error) {
	// O_NONBLOCK ensures opening a FIFO cannot hang before the regular-file check.
	source, err := os.OpenFile(path, os.O_RDONLY|syscall.O_NONBLOCK, 0)
	if err != nil {
		return nil, errRecording
	}
	defer source.Close()
	info, err := source.Stat()
	if err != nil || !info.Mode().IsRegular() {
		return nil, errRecording
	}
	return auditReader(source, maxOutputBytes)
}

func auditReader(source io.Reader, outputLimit int) ([]byte, error) {
	line := make([]byte, maxLineBytes+1)
	streams := make(map[string]streamState)
	// Reserve only the fixed report budget, never append-grow past that budget.
	output := make([]byte, 0, outputLimit)
	total, count, index := 0, 0, 0
	for {
		raw, err := readLine(source, line, total)
		if err != nil {
			return nil, errRecording
		}
		if len(raw) == 0 {
			break
		}
		total += len(raw)
		index++
		if blank(raw) {
			continue
		}
		if count == maxRecords {
			return nil, errRecording
		}
		count++
		r, err := parseRecord(raw)
		if err != nil {
			return nil, errRecording
		}
		state, exists := streams[r.stream]
		if !exists {
			if len(streams) == maxStreams {
				return nil, errRecording
			}
			state.ordinal = len(streams) + 1
		}
		next, warning := surface.ObservePromptPrefix(state.prefix, r.system, r.accepted)
		if warning != nil {
			report := warningLine{state.previous, hex.EncodeToString(warning.PreviousSHA256[:]), index, state.ordinal, hex.EncodeToString(warning.CurrentSHA256[:])}
			encoded, err := json.Marshal(report)
			if err != nil || len(encoded)+1 > outputLimit-len(output) {
				return nil, errRecording
			}
			output = append(output, encoded...)
			output = append(output, '\n')
		}
		if r.accepted && r.system != nil {
			state.previous = index
		}
		state.prefix = next
		streams[r.stream] = state
	}
	if count == 0 {
		return nil, errRecording
	}
	return output, nil
}

func run(args []string, stdout, stderr io.Writer) int {
	if len(args) == 1 && args[0] == "--help" {
		if _, err := io.WriteString(stdout, help); err == nil {
			return 0
		}
	} else if len(args) == 1 && !strings.HasPrefix(args[0], "-") {
		if output, err := audit(args[0]); err == nil {
			n, err := stdout.Write(output)
			if err == nil && n == len(output) {
				return 0
			}
		}
	}
	fmt.Fprint(stderr, refusal)
	return 2
}

func main() { os.Exit(run(os.Args[1:], os.Stdout, os.Stderr)) }
