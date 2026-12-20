// coglet-watch-replay evaluates one explicit watch AST over recorded snapshots.
package main

import (
	"bytes"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"io"
	"os"

	surface "github.com/softmax-universe/coglet/sdk/surface-go"
)

const (
	maxTraceBytes  = 4 << 20
	maxSteps       = 256
	maxOutputBytes = 1 << 20
)

var (
	errInvalid   = errors.New("invalid input")
	errExhausted = errors.New("limit exhausted")
	errKernel    = errors.New("missing kernel")
)

func main() {
	if err := run(os.Args[1:], os.Stdout); err != nil {
		// Never print decoder, filesystem, flag or kernel errors: they may
		// contain private input, paths, arguments or kernel names.
		fmt.Fprintln(os.Stderr, "coglet-watch-replay:", err)
		os.Exit(1)
	}
}

func readLocal(path string, limit int64) ([]byte, error) {
	info, err := os.Lstat(path)
	if err != nil || !info.Mode().IsRegular() {
		return nil, errInvalid
	}
	if info.Size() > limit {
		return nil, errExhausted
	}
	f, err := os.Open(path)
	if err != nil {
		return nil, errInvalid
	}
	defer f.Close()
	b, err := io.ReadAll(io.LimitReader(f, limit+1))
	if err != nil {
		return nil, errInvalid
	}
	if int64(len(b)) > limit {
		return nil, errExhausted
	}
	return b, nil
}

// Decode only the trace framing; the SDK owns all AST/value validation,
// including duplicate fields, Unicode, depth, nodes and numeric semantics.
func decodeTrace(raw []byte) ([]json.RawMessage, error) {
	d := json.NewDecoder(bytes.NewReader(raw))
	t, err := d.Token()
	if err != nil || t != json.Delim('[') {
		return nil, errInvalid
	}
	var snapshots []json.RawMessage
	for d.More() {
		if len(snapshots) == maxSteps {
			return nil, errExhausted
		}
		var snapshot json.RawMessage
		if d.Decode(&snapshot) != nil {
			return nil, errInvalid
		}
		snapshots = append(snapshots, snapshot)
	}
	if t, err = d.Token(); err != nil || t != json.Delim(']') {
		return nil, errInvalid
	}
	if _, err = d.Token(); err != io.EOF || len(snapshots) == 0 {
		return nil, errInvalid
	}
	return snapshots, nil
}

func run(args []string, stdout io.Writer) error {
	fs := flag.NewFlagSet("coglet-watch-replay", flag.ContinueOnError)
	fs.SetOutput(io.Discard)
	exprPath := fs.String("expr", "", "local watch AST JSON file")
	tracePath := fs.String("trace", "", "local nonempty snapshot JSON array file")
	operations := fs.Uint64("operations", surface.WatchExprMaxOperations, "operation ceiling per snapshot")
	if fs.Parse(args) != nil || fs.NArg() != 0 || *exprPath == "" || *tracePath == "" {
		return errInvalid
	}
	if *operations > surface.WatchExprMaxOperations {
		return errExhausted
	}
	expr, err := readLocal(*exprPath, surface.WatchExprMaxInputBytes)
	if err != nil {
		return err
	}
	raw, err := readLocal(*tracePath, maxTraceBytes)
	if err != nil {
		return err
	}
	snapshots, err := decodeTrace(raw)
	if err != nil {
		return err
	}
	// Buffer every value before publishing anything. No wakes, registrations,
	// discovery, clocks or callbacks are attached to this offline evaluator.
	out := []byte{'['}
	var previous []byte // nil only for the first step; recorded null is non-nil.
	for i, snapshot := range snapshots {
		value, err := surface.EvaluateWatchExpr(expr, snapshot, previous, nil, *operations)
		if err != nil {
			var missing surface.WatchExprMissingKernel
			switch {
			case errors.Is(err, surface.ErrWatchExprExhausted):
				return errExhausted
			case errors.As(err, &missing):
				return errKernel
			default:
				return errInvalid
			}
		}
		separator := 0
		if i > 0 {
			separator = 1
		}
		if len(value)+separator > maxOutputBytes-len(out)-2 {
			return errExhausted
		}
		if i > 0 {
			out = append(out, ',')
		}
		out = append(out, value...)
		previous = snapshot
	}
	out = append(out, ']', '\n')
	if n, err := stdout.Write(out); err != nil || n != len(out) {
		return errors.New("output failed")
	}
	return nil
}
