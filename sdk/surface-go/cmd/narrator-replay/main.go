// narrator-replay inspects explicitly caller-exported diary data offline.
package main

import (
	"encoding/json"
	"flag"
	"fmt"
	"io"
	"os"

	surface "github.com/softmax-universe/coglet/sdk/surface-go"
)

const maxDiaryBytes = surface.NarratorDiaryMaxEntries * (surface.NarratorDiaryMaxLineBytes + 1)

type report struct {
	Entries        int                            `json:"entries"`
	HeadDigest     string                         `json:"head_digest"`
	Recent         []surface.NarratorDiaryEntry   `json:"recent"`
	ReplayBoundary surface.NarratorDiaryInjection `json:"replay_boundary"`
	ReplayText     string                         `json:"replay_text"`
}

func run(args []string, stdin io.Reader, stdout, stderr io.Writer) error {
	flags := flag.NewFlagSet("narrator-replay", flag.ContinueOnError)
	flags.SetOutput(stderr)
	input := flags.String("input", "-", "caller-exported canonical diary JSONL file, or - for stdin")
	recent := flags.Int("recent", surface.NarratorDiaryRecentEntries, "recent entries to inspect and replay (0..50)")
	limit := flags.Int64("max-bytes", maxDiaryBytes, "maximum diary input bytes (1..SDK maximum)")
	flags.Usage = func() {
		fmt.Fprintln(stderr, "Usage: narrator-replay [-input FILE|-] [-recent N] [-max-bytes N]")
		fmt.Fprintln(stderr, "Offline inspection only; caller claims and drift digests confer no authority.")
		flags.PrintDefaults()
	}
	if err := flags.Parse(args); err != nil {
		return err
	}
	if flags.NArg() != 0 {
		return fmt.Errorf("unexpected positional arguments; use -input")
	}
	if *recent < 0 || *recent > surface.NarratorDiaryRecentEntries {
		return fmt.Errorf("recent must be between 0 and %d", surface.NarratorDiaryRecentEntries)
	}
	if *limit < 1 || *limit > maxDiaryBytes {
		return fmt.Errorf("max-bytes must be between 1 and %d", maxDiaryBytes)
	}
	reader := stdin
	if *input != "-" {
		f, err := os.Open(*input)
		if err != nil {
			return fmt.Errorf("open diary: %w", err)
		}
		defer f.Close()
		reader = f
	}
	// Read at most one byte beyond the cap: exact-size inputs are accepted, and
	// oversize inputs are rejected rather than silently validating a prefix.
	data, err := io.ReadAll(io.LimitReader(reader, *limit+1))
	if err != nil {
		return fmt.Errorf("read diary: %w", err)
	}
	if int64(len(data)) > *limit {
		return fmt.Errorf("diary exceeds max-bytes (%d)", *limit)
	}
	diary, err := surface.ParseNarratorDiary(data)
	if err != nil {
		return err
	}
	boundary, _ := diary.InjectRecent(*recent)
	text, err := boundary.Replay(diary)
	if err != nil {
		return err
	}
	head := ""
	if diary.Len() > 0 {
		head = diary.Recent(1)[0].Digest
	}
	// Emit a single deterministic JSON document only after complete validation.
	// JSON quoting keeps diary text (including control characters) inert on stdout.
	return json.NewEncoder(stdout).Encode(report{
		Entries: diary.Len(), HeadDigest: head, Recent: diary.Recent(*recent),
		ReplayBoundary: boundary, ReplayText: text,
	})
}

func main() {
	if err := run(os.Args[1:], os.Stdin, os.Stdout, os.Stderr); err != nil {
		if err == flag.ErrHelp {
			return
		}
		fmt.Fprintln(os.Stderr, "narrator-replay:", err)
		os.Exit(1)
	}
}
