package surface

import (
	"errors"
	"math"
	"sort"
)

// Tool overhead bounds apply to the entire supplied observation, not just the
// selected window. Identities are 1..128 ASCII letters, digits, '_', '.', ':', '-'.
const (
	ToolOverheadMaxRequests                    = 10000
	ToolOverheadMaxToolsPerRequest             = 128
	ToolOverheadMaxInvocationsPerRequest       = 256
	ToolOverheadMaxDistinctTools               = 10000
	ToolOverheadMaxTime                  int64 = 9007199254740991
	ToolOverheadMaxSchemaTokens          int64 = 1000000000
	ToolOverheadAccountingBasis                = "caller_supplied_schema_token_counts"
)

// ToolOverheadCatalogEntry describes one stable tool version. Change ToolID if
// its schema token count changes; counts must use the observation's count basis.
type ToolOverheadCatalogEntry struct {
	ToolID       string
	SchemaTokens int64
}

// ToolOverheadInvocation is one call, including repeated calls of the same tool.
// InvocationID must be unique across the entire observation.
type ToolOverheadInvocation struct {
	InvocationID string
	ToolID       string
}

// ToolOverheadRequest is a caller-owned complete catalog and invocation record.
// Both completeness flags must be true, even for empty catalogs/call lists.
// Requests must have unique IDs and nondecreasing logical times (ties allowed).
type ToolOverheadRequest struct {
	RequestID           string
	Time                int64
	CatalogComplete     bool
	InvocationsComplete bool
	Tools               []ToolOverheadCatalogEntry
	Invocations         []ToolOverheadInvocation
}

// ToolOverheadObservation supplies one scope and token-count basis. At least one
// request is required. This API does not inspect traces or measure token counts.
type ToolOverheadObservation struct {
	ScopeID         string
	TokenCountBasis string
	Requests        []ToolOverheadRequest
}

// ToolOverheadWindow selects start-inclusive, end-exclusive logical times.
// StartInclusive must be less than EndExclusive; a valid window may select no requests.
type ToolOverheadWindow struct {
	StartInclusive int64
	EndExclusive   int64
}

// ToolOverheadCounts counts catalog exposure per request, not per call. A tool
// used twice has two Invocations but one RequestsWithInvocation. Unused tokens
// are charged only on requests without that tool's invocation; later use never
// erases an earlier unused exposure. Zero-token entries still count exposures.
type ToolOverheadCounts struct {
	Exposures                  int64
	Invocations                int64
	RequestsWithInvocation     int64
	UnusedExposures            int64
	SuppliedSchemaTokens       int64
	UnusedSuppliedSchemaTokens int64
}

// ToolOverheadRow reports one tool appearing in the selected request catalogs.
type ToolOverheadRow struct {
	ToolID       string
	SchemaTokens int64
	ToolOverheadCounts
}

// ToolOverheadReport is detached from the input. Tools are sorted by ToolID.
// No input digest is invented for in-memory records. MeasuredProviderSavings is
// always nil (unknown): unused supplied counts are not actual provider savings.
type ToolOverheadReport struct {
	ScopeID                 string
	TokenCountBasis         string
	Window                  ToolOverheadWindow
	ValidatedRequests       int
	SelectedRequests        int
	AccountingBasis         string
	MeasuredProviderSavings *int64
	Tools                   []ToolOverheadRow
	Totals                  ToolOverheadCounts
}

var errToolOverhead = errors.New("tool overhead: invalid, incomplete, inconsistent, oversized input or total overflow")

// AccountToolOverhead validates the entire observation before returning a report.
// Refusal is atomic: nil report and an error, never partial totals. Input is not
// mutated or retained; callers must not mutate slices concurrently with the call.
// This is bounded, offline accounting only: no tokenizer, provider, ledger,
// deferral, transport, grants, or other side effects are involved.
func AccountToolOverhead(observation ToolOverheadObservation, window ToolOverheadWindow) (*ToolOverheadReport, error) {
	if !toolOverheadID(observation.ScopeID) || !toolOverheadID(observation.TokenCountBasis) ||
		!toolOverheadTime(window.StartInclusive) || !toolOverheadTime(window.EndExclusive) ||
		window.StartInclusive >= window.EndExclusive || len(observation.Requests) == 0 || len(observation.Requests) > ToolOverheadMaxRequests {
		return nil, errToolOverhead
	}
	requests := make(map[string]bool)
	invocations := make(map[string]bool)
	counts := make(map[string]int64)
	rows := make(map[string]ToolOverheadRow)
	result := &ToolOverheadReport{ScopeID: observation.ScopeID, TokenCountBasis: observation.TokenCountBasis,
		Window: window, ValidatedRequests: len(observation.Requests), AccountingBasis: ToolOverheadAccountingBasis,
		Tools: make([]ToolOverheadRow, 0)}
	lastTime := int64(-1)
	for _, request := range observation.Requests {
		if !toolOverheadID(request.RequestID) || requests[request.RequestID] || !toolOverheadTime(request.Time) ||
			request.Time < lastTime || !request.CatalogComplete || !request.InvocationsComplete ||
			len(request.Tools) > ToolOverheadMaxToolsPerRequest || len(request.Invocations) > ToolOverheadMaxInvocationsPerRequest {
			return nil, errToolOverhead
		}
		requests[request.RequestID] = true
		lastTime = request.Time
		catalog := make(map[string]int64)
		used := make(map[string]int64)
		for _, tool := range request.Tools {
			_, duplicate := catalog[tool.ToolID]
			previous, known := counts[tool.ToolID]
			if !toolOverheadID(tool.ToolID) || duplicate || tool.SchemaTokens < 0 || tool.SchemaTokens > ToolOverheadMaxSchemaTokens ||
				(known && previous != tool.SchemaTokens) {
				return nil, errToolOverhead
			}
			counts[tool.ToolID] = tool.SchemaTokens
			if len(counts) > ToolOverheadMaxDistinctTools {
				return nil, errToolOverhead
			}
			catalog[tool.ToolID] = tool.SchemaTokens
		}
		for _, call := range request.Invocations {
			_, present := catalog[call.ToolID]
			if !toolOverheadID(call.InvocationID) || !toolOverheadID(call.ToolID) || invocations[call.InvocationID] || !present {
				return nil, errToolOverhead
			}
			invocations[call.InvocationID] = true
			used[call.ToolID]++ // bounded by ToolOverheadMaxInvocationsPerRequest
		}
		if request.Time < window.StartInclusive || request.Time >= window.EndExclusive {
			continue
		}
		result.SelectedRequests++
		for id, tokens := range catalog {
			delta := ToolOverheadCounts{Exposures: 1, Invocations: used[id], SuppliedSchemaTokens: tokens}
			if used[id] == 0 {
				delta.UnusedExposures = 1
				delta.UnusedSuppliedSchemaTokens = tokens
			} else {
				delta.RequestsWithInvocation = 1
			}
			row := rows[id]
			row.ToolID, row.SchemaTokens = id, tokens
			if !addToolOverheadCounts(&row.ToolOverheadCounts, delta) {
				return nil, errToolOverhead
			}
			rows[id] = row
		}
	}
	for _, row := range rows {
		if !addToolOverheadCounts(&result.Totals, row.ToolOverheadCounts) {
			return nil, errToolOverhead
		}
		result.Tools = append(result.Tools, row)
	}
	sort.Slice(result.Tools, func(i, j int) bool { return result.Tools[i].ToolID < result.Tools[j].ToolID })
	return result, nil
}

func toolOverheadTime(value int64) bool { return value >= 0 && value <= ToolOverheadMaxTime }

func toolOverheadID(value string) bool {
	if len(value) == 0 || len(value) > 128 {
		return false
	}
	for i := 0; i < len(value); i++ {
		c := value[i]
		if !(c >= 'a' && c <= 'z' || c >= 'A' && c <= 'Z' || c >= '0' && c <= '9' || c == '_' || c == '.' || c == ':' || c == '-') {
			return false
		}
	}
	return true
}

// Work on a copy so even an overflow cannot expose partly updated counts.
func addToolOverheadCounts(target *ToolOverheadCounts, delta ToolOverheadCounts) bool {
	next := *target
	pairs := [][2]*int64{
		{&next.Exposures, &delta.Exposures}, {&next.Invocations, &delta.Invocations},
		{&next.RequestsWithInvocation, &delta.RequestsWithInvocation}, {&next.UnusedExposures, &delta.UnusedExposures},
		{&next.SuppliedSchemaTokens, &delta.SuppliedSchemaTokens}, {&next.UnusedSuppliedSchemaTokens, &delta.UnusedSuppliedSchemaTokens},
	}
	for _, pair := range pairs {
		if *pair[0] < 0 || *pair[1] < 0 || *pair[0] > math.MaxInt64-*pair[1] {
			return false
		}
		*pair[0] += *pair[1]
	}
	*target = next
	return true
}
