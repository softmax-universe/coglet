package surface

import (
	"bytes"
	"encoding/json"
	"fmt"
	"sort"
	"unicode/utf8"
)

// CalibrationMaxRecords and CalibrationMaxBytes are local collection bounds,
// not wire/ABI limits. The latter includes JSON escaping and final newlines.
const (
	CalibrationMaxRecords = 8192
	CalibrationMaxBytes   = 8 << 20
)

// CalibrationChoice binds one caller-authorized local answer to its original
// legal menu and explicit offline identities. DecisionID identifies one answered
// question, not a multi-question call. Question is an exact versioned identity;
// callers must change it when semantics change. BackendErr refuses collection.
// Candidate values are never executed or exported.
type CalibrationChoice[T any] struct {
	DecisionID string
	Question   string
	Menu       DecisionMenu[T]
	Answer     *ChoiceAnswer
	BackendErr error
}

// CalibrationScore is the Score counterpart of CalibrationChoice. Scale must
// be the original ordered scale; answers are existing local SDK values, not a
// new result format.
type CalibrationScore struct {
	DecisionID string
	Question   string
	Scale      ScoreScale
	Answer     *ScoreAnswer
	BackendErr error
}

type calibrationRecord struct {
	DecisionID string     `json:"decision_id"`
	Question   string     `json:"question"`
	Confidence Millionths `json:"confidence_millionths"`
}

// CollectCalibrationRecords returns deterministic JSONL for the existing
// tools.offline decision calibration CLI, sorted by decision ID. It validates
// through the existing Choice/Score Select methods at threshold zero, keeping
// reported confidence (including zero), ties and non-argmax answers unchanged.
// It does not infer correctness, compute statistics or export candidate data.
//
// Collection is atomic: any invalid identity, duplicate ID (across both kinds),
// invalid menu/scale/answer, backend error or exceeded bound returns nil, error,
// never a partial export. Identities are exact, non-normalized strings of
// 1..256 Unicode scalar characters, as in the offline format. Version semantics
// cannot be verified by this helper; no version spelling is imposed.
//
// This pure opt-in helper performs no I/O, callbacks, provider calls, discovery,
// persistence or input mutation. It grants no authority. Callers must supply
// already-authorized data, correlate answers with original questions, and check
// freshness themselves. Inputs must not be concurrently mutated during the
// call. No input references are retained in the output.
func CollectCalibrationRecords[T any](choices []CalibrationChoice[T], scores []CalibrationScore) ([]byte, error) {
	if len(choices) > CalibrationMaxRecords || len(scores) > CalibrationMaxRecords-len(choices) {
		return nil, fmt.Errorf("calibration record limit exceeded")
	}
	records := make([]calibrationRecord, 0, len(choices)+len(scores))
	seen := make(map[string]bool, cap(records))
	add := func(id, question string, confidence Millionths) error {
		if !calibrationIdentity(id) || !calibrationIdentity(question) {
			return fmt.Errorf("calibration identities require 1..256 Unicode scalar characters")
		}
		if seen[id] {
			return fmt.Errorf("duplicate calibration decision ID")
		}
		seen[id] = true
		records = append(records, calibrationRecord{id, question, confidence})
		return nil
	}
	for _, c := range choices {
		if c.Menu.Select(c.Answer, c.BackendErr, 0).Reason() != DecisionSelected {
			return nil, fmt.Errorf("calibration Choice refused")
		}
		if err := add(c.DecisionID, c.Question, c.Answer.Confidence); err != nil {
			return nil, err
		}
	}
	for _, s := range scores {
		if s.Scale.Select(s.Answer, s.BackendErr, 0).Reason() != DecisionSelected {
			return nil, fmt.Errorf("calibration Score refused")
		}
		if err := add(s.DecisionID, s.Question, s.Answer.Confidence); err != nil {
			return nil, err
		}
	}
	sort.Slice(records, func(i, j int) bool { return records[i].DecisionID < records[j].DecisionID })
	var output bytes.Buffer
	for _, record := range records {
		line, err := json.Marshal(record)
		if err != nil {
			return nil, fmt.Errorf("calibration encoding refused")
		}
		if len(line)+1 > CalibrationMaxBytes-output.Len() {
			return nil, fmt.Errorf("calibration output limit exceeded")
		}
		output.Write(line)
		output.WriteByte('\n')
	}
	return output.Bytes(), nil
}

func calibrationIdentity(s string) bool {
	return len(s) > 0 && len(s) <= 256*utf8.UTFMax && utf8.ValidString(s) && utf8.RuneCountInString(s) <= 256
}
