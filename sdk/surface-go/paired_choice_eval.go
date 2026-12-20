package surface

import (
	"encoding/json"
	"fmt"
	"unicode/utf8"
)

// PairedChoiceRecord is one local evaluation record accepted by
// tools.offline decision order. It deliberately excludes snapshots, probabilities and
// confidence. It is not a wire message, grant, or calibrated performance claim.
type PairedChoiceRecord struct {
	CaseID     string   `json:"case_id"`
	Order      string   `json:"order"`
	Candidates []string `json:"candidates"`
	Expected   string   `json:"expected"`
	Choice     string   `json:"choice"`
}

// PairedChoice evaluates a menu in original and exactly reversed label order.
// Calling it explicitly authorizes up to TWO synchronous callback calls. The
// caller supplies, authorizes and accounts for any provider use/cost inside ask;
// this helper has no provider, retry, fallback, scoring or automatic spend path.
// A refusal or error stops immediately and returns nil, never a partial pair.
// Callback effects/costs already incurred cannot be rolled back.
//
// The same snapshot value is passed to both calls, without fetching new state.
// Values (including pointers/maps/slices inside snapshot) are shallow-copied:
// the caller and callback must keep the snapshot stable and synchronize mutable
// data for the entire call. Each label slice is a fresh copy, isolated from the
// menu, records and other call. Answers must not be concurrently mutated.
//
// Both answers are validated by DecisionMenu.Select at threshold zero before
// either record is returned. Confidence is validated, not used to filter evals.
// The collector's identities have the reporter's stricter 256-byte UTF-8 limit;
// preflight also ensures each JSON-encoded record plus newline fits 64 KiB.
// The caller owns case-ID uniqueness across a dataset, truth/legality, privacy,
// record publication and aggregate reporter budgets (8 MiB / 20,000 records).
// No snapshot is recorded and no choice is executed or authorized by this call.
func PairedChoice[S, T any](caseID string, snapshot S, menu DecisionMenu[T], expected string,
	ask func(S, []string) (*ChoiceAnswer, error)) ([]PairedChoiceRecord, error) {
	identity := func(s string) bool { return s != "" && len(s) <= 256 && utf8.ValidString(s) }
	labels := menu.Labels()
	if !identity(caseID) || !identity(expected) || len(labels) < 2 || len(labels) > 255 || ask == nil {
		return nil, fmt.Errorf("paired choice: invalid case, menu, expected identity or callback")
	}
	found := false
	longest := ""
	longestBytes := 0
	for _, label := range labels {
		if !identity(label) {
			return nil, fmt.Errorf("paired choice: invalid reporter candidate identity")
		}
		found = found || label == expected
		encoded, _ := json.Marshal(label) // Valid UTF-8 strings always marshal.
		if len(encoded) > longestBytes {
			longest, longestBytes = label, len(encoded)
		}
	}
	if !found {
		return nil, fmt.Errorf("paired choice: expected identity is not offered")
	}
	reversed := append([]string(nil), labels...)
	for i, j := 0, len(reversed)-1; i < j; i, j = i+1, j-1 {
		reversed[i], reversed[j] = reversed[j], reversed[i]
	}
	records := []PairedChoiceRecord{
		{CaseID: caseID, Order: "original", Candidates: labels, Expected: expected},
		{CaseID: caseID, Order: "reversed", Candidates: reversed, Expected: expected},
	}
	// Preflight the largest possible encoded choice before authorizing callbacks.
	for _, record := range records {
		record.Choice = longest
		encoded, err := json.Marshal(record)
		if err != nil || len(encoded)+1 > 64*1024 {
			return nil, fmt.Errorf("paired choice: reporter line byte limit exceeded")
		}
	}
	for i := range records {
		answer, err := ask(snapshot, append([]string(nil), records[i].Candidates...))
		if reason := menu.Select(answer, err, 0).Reason(); reason != DecisionSelected {
			// Do not include caller snapshot, labels, answers or backend diagnostics.
			if err != nil {
				return nil, fmt.Errorf("paired choice: %s callback: %s", records[i].Order, reason)
			}
			return nil, fmt.Errorf("paired choice: %s answer: %s", records[i].Order, reason)
		}
		records[i].Choice = answer.Choice
	}
	return records, nil
}
