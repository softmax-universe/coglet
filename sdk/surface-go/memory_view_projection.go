package surface

import (
	"fmt"
	"sort"
	"unicode"
	"unicode/utf8"
)

// Memory view bounds are inclusive local SDK limits, not permissions or wire limits.
const (
	MaxMemoryViewRecords   = 2048
	MaxMemoryViewGroups    = 64
	MaxMemoryViewWitnesses = 64 // includes the implicit writer
	MaxMemoryViewMembers   = 64
	MaxMemoryViewIDBytes   = 128
)

// MemoryViewRecord is already-authorized metadata, not a private-memory handle.
// WriterID always counts as a witness; it may also appear once in WitnessIDs.
type MemoryViewRecord struct {
	ID         string
	WriterID   string
	WitnessIDs []string
}

// MemoryViewSharing controls presentation only. Unknown policies refuse.
type MemoryViewSharing string

const (
	MemoryViewShared       MemoryViewSharing = "shared"
	MemoryViewPerCharacter MemoryViewSharing = "per_character"
)

// MemoryViewGroup supplies CURRENT membership afresh for each projection.
// PerCharacter never broadens a reader's own witnessed view.
type MemoryViewGroup struct {
	ID        string
	Sharing   MemoryViewSharing
	MemberIDs []string
}

// ProjectMemoryView is pure ADVISORY presentation filtering over caller-owned,
// already-authorized snapshots. It is NOT an authorization boundary: the caller
// must authorize ALL input, including records that will be excluded. Returned
// IDs do not authorize reads or change grants. No private memory, persistence,
// network, models, clock, global state, or automatic prompt injection is used.
//
// Include a record if the reader witnessed it (writer included), or a witness
// belongs to a current Shared group containing the reader. Sharing is one-hop:
// seeing a record never transfers its witnesses or carries it into another group.
// Reproject with current membership after departure; no previous view is retained.
//
// IDs are nonempty, control-free valid UTF-8 of at most 128 bytes. Identity and
// result order use raw UTF-8 bytes, without normalization or case folding.
// Duplicate record/group IDs and duplicate witnesses/members within a collection
// refuse, even if unused. IDs may recur across collections. All input is validated
// before projection, including excluded records and unused/PerCharacter groups.
// Failure returns nil and an error, never partial IDs. Inputs are never mutated;
// callers must not concurrently mutate their slices during this call. Results
// own their slice and contain only record IDs, never expanded witness metadata.
func ProjectMemoryView(records []MemoryViewRecord, readerID string, groups []MemoryViewGroup) ([]string, error) {
	if len(records) > MaxMemoryViewRecords || len(groups) > MaxMemoryViewGroups {
		return nil, fmt.Errorf("memory view: record or group limit exceeded")
	}
	if !validMemoryViewID(readerID) {
		return nil, fmt.Errorf("memory view: invalid reader ID")
	}
	recordIDs := make(map[string]struct{}, len(records))
	witnesses := make([]map[string]struct{}, len(records))
	for i, record := range records {
		if !validMemoryViewID(record.ID) || !validMemoryViewID(record.WriterID) {
			return nil, fmt.Errorf("memory view: invalid record or writer ID")
		}
		if _, exists := recordIDs[record.ID]; exists {
			return nil, fmt.Errorf("memory view: duplicate record ID")
		}
		recordIDs[record.ID] = struct{}{}
		known, err := memoryViewCollection(record.WitnessIDs, MaxMemoryViewWitnesses)
		if err != nil {
			return nil, err
		}
		known[record.WriterID] = struct{}{}
		if len(known) > MaxMemoryViewWitnesses {
			return nil, fmt.Errorf("memory view: effective witness limit exceeded")
		}
		witnesses[i] = known
	}
	groupIDs := make(map[string]struct{}, len(groups))
	sharedPeers := make(map[string]struct{})
	for _, group := range groups {
		if !validMemoryViewID(group.ID) || (group.Sharing != MemoryViewShared && group.Sharing != MemoryViewPerCharacter) {
			return nil, fmt.Errorf("memory view: invalid group ID or policy")
		}
		if _, exists := groupIDs[group.ID]; exists {
			return nil, fmt.Errorf("memory view: duplicate group ID")
		}
		groupIDs[group.ID] = struct{}{}
		members, err := memoryViewCollection(group.MemberIDs, MaxMemoryViewMembers)
		if err != nil {
			return nil, err
		}
		if _, containsReader := members[readerID]; containsReader && group.Sharing == MemoryViewShared {
			for member := range members {
				sharedPeers[member] = struct{}{}
			}
		}
	}
	out := make([]string, 0, len(records))
	for i, record := range records {
		_, include := witnesses[i][readerID]
		for witness := range witnesses[i] {
			if _, shared := sharedPeers[witness]; shared {
				include = true
				break
			}
		}
		if include {
			out = append(out, record.ID)
		}
	}
	sort.Strings(out)
	return out, nil
}

func validMemoryViewID(id string) bool {
	if id == "" || len(id) > MaxMemoryViewIDBytes || !utf8.ValidString(id) {
		return false
	}
	for _, r := range id {
		if unicode.IsControl(r) {
			return false
		}
	}
	return true
}

func memoryViewCollection(ids []string, maximum int) (map[string]struct{}, error) {
	if len(ids) > maximum {
		return nil, fmt.Errorf("memory view: collection limit exceeded")
	}
	out := make(map[string]struct{}, len(ids))
	for _, id := range ids {
		if !validMemoryViewID(id) {
			return nil, fmt.Errorf("memory view: invalid collection ID")
		}
		if _, exists := out[id]; exists {
			return nil, fmt.Errorf("memory view: duplicate collection ID")
		}
		out[id] = struct{}{}
	}
	return out, nil
}
