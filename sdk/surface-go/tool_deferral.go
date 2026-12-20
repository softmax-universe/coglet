package surface

import (
	"encoding/json"
	"errors"
	"fmt"
	"unicode/utf8"
)

// Opt-in, offline prompt-presentation utility. No provider, clock, tokenizer,
// transport, grants, automatic pruning, trace, daemon, or authority expansion.
// The caller owns schema validity, history provenance, and current authorization.
// Overhead is exact serialized JSON bytes of this snapshot, never token savings.

const (
	// MaxToolDeferralTools is the inclusive catalog cardinality bound.
	MaxToolDeferralTools = 128
	// MaxToolDeferralSchemaBytes is the inclusive per-schema byte bound.
	MaxToolDeferralSchemaBytes = 65_536
	// MaxToolDeferralCatalogBytes is the inclusive sum of schema bytes.
	MaxToolDeferralCatalogBytes = 1_048_576
	// MaxToolDeferralInvocations is the inclusive history event bound.
	MaxToolDeferralInvocations = 4_096
	// MaxToolDeferralIdentityBytes is the inclusive identity length bound.
	MaxToolDeferralIdentityBytes = 128
	// MaxToolDeferralTime is the inclusive logical-time bound (2^53-1).
	MaxToolDeferralTime int64 = 9_007_199_254_740_991
)

var (
	ErrToolDeferralInvalidIdentity   = errors.New("tool deferral: invalid identity")
	ErrToolDeferralInvalidUTF8       = errors.New("tool deferral: invalid utf-8")
	ErrToolDeferralInvalidWindow     = errors.New("tool deferral: invalid window")
	ErrToolDeferralInvalidPolicy     = errors.New("tool deferral: invalid policy")
	ErrToolDeferralDuplicateID       = errors.New("tool deferral: duplicate id")
	ErrToolDeferralUnknownID         = errors.New("tool deferral: unknown id")
	ErrToolDeferralTimeRegression    = errors.New("tool deferral: time regression")
	ErrToolDeferralEventOutside      = errors.New("tool deferral: event outside history")
	ErrToolDeferralResourceExhausted = errors.New("tool deferral: resource exhausted")
)

// ToolDeferralTool is a caller-owned granted catalog entry. Schema bytes are
// opaque UTF-8 and retained verbatim; this is not a schema validator or grant.
type ToolDeferralTool struct {
	ID     string
	Schema []byte
}

// ToolDeferralWindow is caller-defined logical time, start inclusive / end
// exclusive. No wall clock or duration is inferred.
type ToolDeferralWindow struct {
	Start int64
	End   int64
}

// NewToolDeferralWindow rejects negative, empty, inverted, or oversized windows.
func NewToolDeferralWindow(start, end int64) (ToolDeferralWindow, error) {
	w := ToolDeferralWindow{Start: start, End: end}
	if err := w.validate(); err != nil {
		return ToolDeferralWindow{}, err
	}
	return w, nil
}

func (w ToolDeferralWindow) validate() error {
	if w.Start < 0 || w.Start >= w.End || w.End > MaxToolDeferralTime {
		return ErrToolDeferralInvalidWindow
	}
	return nil
}

// ToolDeferralPolicy is the explicit projection window. Integer bounds only:
// nonfinite values are not representable and negative/empty windows refuse.
type ToolDeferralPolicy struct {
	Window ToolDeferralWindow
}

func (p ToolDeferralPolicy) validate() error {
	if err := p.Window.validate(); err != nil {
		return ErrToolDeferralInvalidPolicy
	}
	return nil
}

// ToolDeferralInvocation is one observed call. Distinct invocation IDs may
// name the same tool. Time is the same logical domain as the window.
type ToolDeferralInvocation struct {
	ID     string
	ToolID string
	Time   int64
}

// ToolDeferralHistory Coverage must include every event. Complete asserts that
// ALL invocations in coverage (including failed calls) are present. Truncated
// or unknown observations must use Complete=false or a nil history. Validation
// checks consistency, not the truth of that assertion.
type ToolDeferralHistory struct {
	Coverage    ToolDeferralWindow
	Complete    bool
	Invocations []ToolDeferralInvocation
}

// ToolDeferralPresentation is the prompt form of one granted tool.
type ToolDeferralPresentation string

const (
	ToolDeferralFull      ToolDeferralPresentation = "full"
	ToolDeferralNamesOnly ToolDeferralPresentation = "names_only"
)

// ToolDeferralProjectedEntry keeps catalog order. Schema is a copy of the
// granted bytes for full entries and nil for names-only stubs.
type ToolDeferralProjectedEntry struct {
	ID              string
	Presentation    ToolDeferralPresentation
	Schema          []byte
	InvocationCount *int
}

// ToolDeferralAccounting reports exact JSON-encoded catalog bytes, including
// array framing and base64 encoding of Schema byte slices. OverheadBytes is
// FullCatalogBytes minus PresentedBytes (bytes avoided by this representation).
// It does not measure a caller's different provider serialization or token cost.
// MeasuredProviderSavings is always nil: this is not a tokenizer or billed-token claim.
type ToolDeferralAccounting struct {
	Basis                   string
	FullCatalogBytes        int
	PresentedBytes          int
	OverheadBytes           int
	MeasuredProviderSavings *int
}

// ToolDeferralProjection is one atomic snapshot. Failures never return a prefix.
type ToolDeferralProjection struct {
	Window          ToolDeferralWindow
	HistoryEligible bool
	Entries         []ToolDeferralProjectedEntry
	// CatalogJSON is the accounted prompt representation: a JSON array of
	// {"id":...,"schema":<base64 bytes>} or names-only {"id":...} objects.
	// It is caller-owned, not a provider or surface-protocol wire format.
	CatalogJSON []byte
	Accounting  ToolDeferralAccounting
}

// ToolDeferralCatalog is an immutable bounded snapshot of granted tools.
type ToolDeferralCatalog struct {
	tools []ToolDeferralTool
	index map[string]int
}

type toolDeferralJSON struct {
	ID     string `json:"id"`
	Schema []byte `json:"schema,omitempty"`
}

// NewToolDeferralCatalog snapshots 0..128 granted tools. IDs are 1..128 ASCII
// [A-Za-z0-9_.:-] bytes so identity is exact (no Unicode normalization).
// Duplicate IDs, invalid UTF-8, empty schemas, and cardinality/byte limits are
// refused before any clone. Caller slices and schema buffers are not retained.
func NewToolDeferralCatalog(tools []ToolDeferralTool) (*ToolDeferralCatalog, error) {
	if len(tools) > MaxToolDeferralTools {
		return nil, ErrToolDeferralResourceExhausted
	}
	index := make(map[string]int, len(tools))
	var schemaBytes int
	for i, tool := range tools {
		if err := toolDeferralIdentity(tool.ID); err != nil {
			return nil, err
		}
		if _, dup := index[tool.ID]; dup {
			return nil, fmt.Errorf("%w: %s", ErrToolDeferralDuplicateID, tool.ID)
		}
		n := len(tool.Schema)
		if n == 0 || n > MaxToolDeferralSchemaBytes || n > MaxToolDeferralCatalogBytes-schemaBytes {
			return nil, ErrToolDeferralResourceExhausted
		}
		if !utf8.Valid(tool.Schema) {
			return nil, ErrToolDeferralInvalidUTF8
		}
		index[tool.ID] = i
		schemaBytes += n
	}
	cloned := make([]ToolDeferralTool, len(tools))
	for i, tool := range tools {
		cloned[i] = ToolDeferralTool{ID: tool.ID, Schema: cloneToolBytes(tool.Schema)}
	}
	return &ToolDeferralCatalog{tools: cloned, index: index}, nil
}

// Tools returns a defensive copy in catalog order.
func (c *ToolDeferralCatalog) Tools() []ToolDeferralTool {
	if c == nil {
		return nil
	}
	out := make([]ToolDeferralTool, len(c.tools))
	for i, tool := range c.tools {
		out[i] = ToolDeferralTool{ID: tool.ID, Schema: cloneToolBytes(tool.Schema)}
	}
	return out
}

// Project defers only zero-use tools in a fully covered, complete window.
// Missing, incomplete, or insufficient coverage keeps every schema full and
// counts unknown. Do not concurrently mutate inputs during any call. No input
// references are retained by projection. Requested names and tools used inside the policy window stay
// full. Ineligible history still validates: bad observations are not ignored.
func (c *ToolDeferralCatalog) Project(policy ToolDeferralPolicy, history *ToolDeferralHistory, requestFull []string) (ToolDeferralProjection, error) {
	if c == nil {
		return ToolDeferralProjection{}, ErrToolDeferralResourceExhausted
	}
	if err := policy.validate(); err != nil {
		return ToolDeferralProjection{}, err
	}
	requested, err := c.validatedIDs(requestFull)
	if err != nil {
		return ToolDeferralProjection{}, err
	}
	used := map[string]int{}
	eligible := false
	if history != nil {
		if err := history.Coverage.validate(); err != nil {
			return ToolDeferralProjection{}, err
		}
		if len(history.Invocations) > MaxToolDeferralInvocations {
			return ToolDeferralProjection{}, ErrToolDeferralResourceExhausted
		}
		seen := make(map[string]struct{}, len(history.Invocations))
		var previous *int64
		for _, event := range history.Invocations {
			if err := toolDeferralIdentity(event.ID); err != nil {
				return ToolDeferralProjection{}, err
			}
			if err := c.requireTool(event.ToolID); err != nil {
				return ToolDeferralProjection{}, err
			}
			if _, dup := seen[event.ID]; dup {
				return ToolDeferralProjection{}, fmt.Errorf("%w: %s", ErrToolDeferralDuplicateID, event.ID)
			}
			seen[event.ID] = struct{}{}
			if previous != nil && event.Time < *previous {
				return ToolDeferralProjection{}, ErrToolDeferralTimeRegression
			}
			if event.Time < history.Coverage.Start || event.Time >= history.Coverage.End {
				return ToolDeferralProjection{}, ErrToolDeferralEventOutside
			}
			t := event.Time
			previous = &t
			if event.Time >= policy.Window.Start && event.Time < policy.Window.End {
				used[event.ToolID]++
			}
		}
		eligible = history.Complete && history.Coverage.Start <= policy.Window.Start && history.Coverage.End >= policy.Window.End
	}
	entries := make([]ToolDeferralProjectedEntry, len(c.tools))
	fullJSON := make([]toolDeferralJSON, len(c.tools))
	presentedJSON := make([]toolDeferralJSON, len(c.tools))
	for i, tool := range c.tools {
		var count *int
		if eligible {
			n := used[tool.ID]
			count = &n
		}
		_, keepFull := requested[tool.ID]
		deferred := eligible && used[tool.ID] == 0 && !keepFull
		entry := ToolDeferralProjectedEntry{ID: tool.ID, InvocationCount: count}
		fullJSON[i] = toolDeferralJSON{ID: tool.ID, Schema: tool.Schema}
		if deferred {
			entry.Presentation = ToolDeferralNamesOnly
			presentedJSON[i] = toolDeferralJSON{ID: tool.ID}
		} else {
			entry.Presentation = ToolDeferralFull
			entry.Schema = cloneToolBytes(tool.Schema)
			presentedJSON[i] = toolDeferralJSON{ID: tool.ID, Schema: tool.Schema}
		}
		entries[i] = entry
	}
	fullRaw, err := json.Marshal(fullJSON)
	if err != nil {
		return ToolDeferralProjection{}, err
	}
	presentedRaw, err := json.Marshal(presentedJSON)
	if err != nil {
		return ToolDeferralProjection{}, err
	}
	return ToolDeferralProjection{
		Window:          policy.Window,
		HistoryEligible: eligible,
		Entries:         entries,
		CatalogJSON:     presentedRaw,
		Accounting: ToolDeferralAccounting{
			Basis:            "serialized_bytes",
			FullCatalogBytes: len(fullRaw),
			PresentedBytes:   len(presentedRaw),
			OverheadBytes:    len(fullRaw) - len(presentedRaw),
		},
	}, nil
}

// RestoreGranted returns original caller-catalog entries for the requested
// names, in catalog order. A stub confers no authority and supplies no
// replacement schema. Unknown or duplicate names refuse the entire batch.
func (c *ToolDeferralCatalog) RestoreGranted(ids []string) ([]ToolDeferralTool, error) {
	if c == nil {
		return nil, ErrToolDeferralResourceExhausted
	}
	requested, err := c.validatedIDs(ids)
	if err != nil {
		return nil, err
	}
	out := make([]ToolDeferralTool, 0, len(requested))
	for _, tool := range c.tools {
		if _, ok := requested[tool.ID]; ok {
			out = append(out, ToolDeferralTool{ID: tool.ID, Schema: cloneToolBytes(tool.Schema)})
		}
	}
	return out, nil
}

func (c *ToolDeferralCatalog) requireTool(id string) error {
	if err := toolDeferralIdentity(id); err != nil {
		return err
	}
	if _, ok := c.index[id]; !ok {
		return fmt.Errorf("%w: %s", ErrToolDeferralUnknownID, id)
	}
	return nil
}

func (c *ToolDeferralCatalog) validatedIDs(ids []string) (map[string]struct{}, error) {
	if len(ids) > MaxToolDeferralTools {
		return nil, ErrToolDeferralResourceExhausted
	}
	seen := make(map[string]struct{}, len(ids))
	for _, id := range ids {
		if err := c.requireTool(id); err != nil {
			return nil, err
		}
		if _, dup := seen[id]; dup {
			return nil, fmt.Errorf("%w: %s", ErrToolDeferralDuplicateID, id)
		}
		seen[id] = struct{}{}
	}
	return seen, nil
}

func toolDeferralIdentity(value string) error {
	if !utf8.ValidString(value) {
		return ErrToolDeferralInvalidUTF8
	}
	n := len(value)
	if n < 1 || n > MaxToolDeferralIdentityBytes {
		return ErrToolDeferralInvalidIdentity
	}
	for i := 0; i < n; i++ {
		b := value[i]
		ok := (b >= 'A' && b <= 'Z') || (b >= 'a' && b <= 'z') || (b >= '0' && b <= '9') ||
			b == '_' || b == '.' || b == ':' || b == '-'
		if !ok {
			return ErrToolDeferralInvalidIdentity
		}
	}
	return nil
}

func cloneToolBytes(b []byte) []byte {
	if b == nil {
		return nil
	}
	return append([]byte(nil), b...)
}
