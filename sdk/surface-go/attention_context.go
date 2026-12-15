package surface

import (
	"encoding/json"
	"errors"
	"math"
	"strings"
	"unicode/utf8"
)

// AttentionFragment includes its own separators. Tokens is an exact caller-
// supplied accounting charge, not a tokenizer estimate or provider count.
type AttentionFragment struct {
	Text   string
	Tokens uint64
}

// AttentionLimits bounds each tier independently. RecentUS is logical microseconds.
// Caps match the fast-loop reference: TTL <= one hour, recent bytes/tokens <=
// 32768, recent count <= 256, notes count <= 32, note bytes/tokens <= 2048.
type AttentionLimits struct {
	RecentUS     uint64
	RecentBytes  int
	RecentTokens uint64
	RecentMax    int
	NotesMax     int
	NoteBytes    int
	NoteTokens   uint64
}

var (
	ErrAttentionInvalid = errors.New("attention: invalid input or backwards logical time")
	ErrAttentionRefused = errors.New("attention: bounded capacity or no completed prefix")
	ErrAttentionStale   = errors.New("attention: stale generation or persistence acknowledgment")
)

// AttentionNote identifies the exact completed event range summarized.
type AttentionNote struct {
	Generation uint64
	First      uint64
	Through    uint64
	Fragment   AttentionFragment
}

// AttentionSummary is an immutable copy of a completed prefix for caller-owned
// asynchronous note generation. Prompt contains only that prefix, not later data.
type AttentionSummary struct {
	Generation uint64
	First      uint64
	Through    uint64
	Prompt     AttentionFragment
}

// AttentionPersistence identifies both sides of a rollover. The caller must
// durably persist Oldest before acknowledging this exact pair. It conveys no
// authorization and performs no I/O. Pending is not yet part of the prompt.
type AttentionPersistence struct {
	Oldest  AttentionNote
	Pending AttentionNote
}

type attentionEvent struct {
	Seq       uint64
	At        uint64
	Completed bool
	Fragment  AttentionFragment
}

type attentionState struct {
	Now        uint64
	NextSeq    uint64
	Generation uint64
	Recent     []attentionEvent
	Notes      []AttentionNote
	Flight     *AttentionSummary
	Pending    *AttentionNote
}

// AttentionContext is a caller-owned deterministic two-timescale state machine.
// Use NewAttentionContext; its zero value refuses operations. It is not safe for
// concurrent mutation: the caller serializes operations and records inputs for
// replay. No clock, provider, tokenizer, scheduler or persistence is invoked.
// Recent raw fragments slide out at TTL/capacity (retain originals in your own
// journal). Episodic notes NEVER slide out without explicit persistence success.
// Every error is atomic, including logical time and expiration. Copying this
// value is not a clone; use separate constructors and replay recorded inputs.
type AttentionContext struct {
	limits   AttentionLimits
	system   AttentionFragment
	presence AttentionFragment
	state    attentionState
}

func attentionFragmentValid(f AttentionFragment) bool {
	return len(f.Text) > 0 && len(f.Text) <= 8192 && utf8.ValidString(f.Text) && f.Tokens > 0 && f.Tokens <= 8192
}

func NewAttentionContext(l AttentionLimits, system, presence AttentionFragment) (*AttentionContext, error) {
	if l.RecentUS == 0 || l.RecentUS > 3_600_000_000 || l.RecentBytes < 1 || l.RecentBytes > 32768 || l.RecentTokens < 1 || l.RecentTokens > 32768 || l.RecentMax < 1 || l.RecentMax > 256 || l.NotesMax < 1 || l.NotesMax > 32 || l.NoteBytes < 1 || l.NoteBytes > 2048 || l.NoteTokens < 1 || l.NoteTokens > 2048 || !attentionFragmentValid(system) || !attentionFragmentValid(presence) {
		return nil, ErrAttentionInvalid
	}
	return &AttentionContext{limits: l, system: system, presence: presence, state: attentionState{NextSeq: 1}}, nil
}

// transition uses a bounded copy so failed operations cannot expire or partially
// modify live data. Strings are immutable; slices/pointers must be copied.
func (a *AttentionContext) transition(now uint64, accept func(*attentionState) error) error {
	if a == nil || a.state.NextSeq == 0 || now < a.state.Now {
		return ErrAttentionInvalid
	}
	s := a.state
	s.Recent = append([]attentionEvent(nil), s.Recent...)
	s.Notes = append([]AttentionNote(nil), s.Notes...)
	if s.Flight != nil {
		f := *s.Flight
		s.Flight = &f
	}
	if s.Pending != nil {
		p := *s.Pending
		s.Pending = &p
	}
	s.Now = now
	before := uint64(0)
	if now > a.limits.RecentUS {
		before = now - a.limits.RecentUS
	}
	retained := s.Recent[:0]
	for _, e := range s.Recent {
		if e.At >= before {
			retained = append(retained, e)
		}
	}
	s.Recent = retained
	if err := accept(&s); err != nil {
		return err
	}
	a.state = s
	return nil
}

// AddEvent retains a bounded recent window. At capacity, oldest raw fragments
// are removed; an individual over-limit fragment refuses without any eviction.
// Completed=false blocks note snapshots at this event until it slides out.
func (a *AttentionContext) AddEvent(now uint64, f AttentionFragment, completed bool) (seq uint64, err error) {
	err = a.transition(now, func(s *attentionState) error {
		if !attentionFragmentValid(f) {
			return ErrAttentionInvalid
		}
		if len(f.Text) > a.limits.RecentBytes || f.Tokens > a.limits.RecentTokens || s.NextSeq == math.MaxUint64 {
			return ErrAttentionRefused
		}
		bytes, tokens := len(f.Text), f.Tokens
		for _, e := range s.Recent {
			bytes += len(e.Fragment.Text)
			tokens += e.Fragment.Tokens
		}
		for len(s.Recent) >= a.limits.RecentMax || bytes > a.limits.RecentBytes || tokens > a.limits.RecentTokens {
			e := s.Recent[0]
			s.Recent = s.Recent[1:]
			bytes -= len(e.Fragment.Text)
			tokens -= e.Fragment.Tokens
		}
		seq = s.NextSeq
		s.NextSeq++
		s.Recent = append(s.Recent, attentionEvent{seq, now, completed, f})
		return nil
	})
	return
}

// BeginNote snapshots only the currently retained contiguous completed prefix.
// At most one generation or pending rollover exists. Later events remain live.
func (a *AttentionContext) BeginNote(now uint64) (summary AttentionSummary, err error) {
	err = a.transition(now, func(s *attentionState) error {
		if s.Flight != nil || s.Pending != nil || len(s.Recent) == 0 || !s.Recent[0].Completed || s.Generation == math.MaxUint64 {
			return ErrAttentionRefused
		}
		summary.First = s.Recent[0].Seq
		var text strings.Builder
		for _, e := range s.Recent {
			if !e.Completed {
				break
			}
			summary.Through = e.Seq
			text.WriteString(e.Fragment.Text)
			summary.Prompt.Tokens += e.Fragment.Tokens
		}
		summary.Prompt.Text = text.String()
		s.Generation++
		summary.Generation = s.Generation
		f := summary
		s.Flight = &f
		return nil
	})
	return
}

func attentionInstall(s *attentionState, n AttentionNote) {
	retained := s.Recent[:0]
	for _, e := range s.Recent {
		if e.Seq < n.First || e.Seq > n.Through {
			retained = append(retained, e)
		}
	}
	s.Recent = retained
	s.Notes = append(s.Notes, n)
}

// CompleteNote installs a matching generation, or stages one bounded pending
// replacement when notes are full. It never removes newer events or an oldest
// unpersisted note. Query Persistence to obtain the exact required rollover.
func (a *AttentionContext) CompleteNote(now, generation uint64, f AttentionFragment) error {
	return a.transition(now, func(s *attentionState) error {
		if s.Flight == nil || s.Flight.Generation != generation {
			return ErrAttentionStale
		}
		if !attentionFragmentValid(f) {
			return ErrAttentionInvalid
		}
		if len(f.Text) > a.limits.NoteBytes || f.Tokens > a.limits.NoteTokens {
			return ErrAttentionRefused
		}
		n := AttentionNote{generation, s.Flight.First, s.Flight.Through, f}
		s.Flight = nil
		if len(s.Notes) == a.limits.NotesMax {
			s.Pending = &n
		} else {
			attentionInstall(s, n)
		}
		return nil
	})
}

// Persistence returns a value copy, not a mutable handle into the context.
func (a *AttentionContext) Persistence() (AttentionPersistence, bool) {
	if a == nil || a.state.Pending == nil {
		return AttentionPersistence{}, false
	}
	return AttentionPersistence{a.state.Notes[0], *a.state.Pending}, true
}

// AcknowledgePersistence is valid ONLY after caller-verified durable success.
// Failure, timeout, staging, and unavailable persistence must not be passed as
// success. Both generations must match; stale/duplicate acknowledgments refuse.
// A false success flag leaves all state unchanged and permits a later retry.
func (a *AttentionContext) AcknowledgePersistence(now, oldestGeneration, pendingGeneration uint64, success bool) error {
	return a.transition(now, func(s *attentionState) error {
		if s.Pending == nil || s.Pending.Generation != pendingGeneration || len(s.Notes) == 0 || s.Notes[0].Generation != oldestGeneration {
			return ErrAttentionStale
		}
		if !success {
			return ErrAttentionRefused
		}
		n := *s.Pending
		s.Pending = nil
		s.Notes = s.Notes[1:]
		attentionInstall(s, n)
		return nil
	})
}

// Prompt advances supplied logical time and returns exact concatenated bytes:
// system + presence + installed notes (oldest first) + recent fragments. At the
// TTL boundary an event is retained; only ages strictly greater than TTL expire.
func (a *AttentionContext) Prompt(now uint64) (prompt AttentionFragment, err error) {
	err = a.transition(now, func(s *attentionState) error {
		var text strings.Builder
		add := func(f AttentionFragment) { text.WriteString(f.Text); prompt.Tokens += f.Tokens }
		add(a.system)
		add(a.presence)
		for _, n := range s.Notes {
			add(n.Fragment)
		}
		for _, e := range s.Recent {
			add(e.Fragment)
		}
		prompt.Text = text.String()
		return nil
	})
	return
}

// Notes and RecentSequences return copies for caller inspection.
func (a *AttentionContext) Notes() []AttentionNote {
	if a == nil {
		return nil
	}
	return append([]AttentionNote(nil), a.state.Notes...)
}
func (a *AttentionContext) RecentSequences() []uint64 {
	if a == nil {
		return nil
	}
	out := make([]uint64, len(a.state.Recent))
	for i, e := range a.state.Recent {
		out[i] = e.Seq
	}
	return out
}

// StateBytes returns deterministic diagnostic/replay-comparison JSON. This is
// not a frozen wire format or a restore API. Replay uses the exact recorded
// public method inputs; no serialized state from untrusted sources is accepted.
func (a *AttentionContext) StateBytes() []byte {
	if a == nil {
		return nil
	}
	b, _ := json.Marshal(struct {
		Limits           AttentionLimits
		System, Presence AttentionFragment
		State            attentionState
	}{a.limits, a.system, a.presence, a.state})
	return b
}
