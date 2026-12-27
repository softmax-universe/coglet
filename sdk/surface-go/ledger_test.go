package surface

import "testing"

// Retention is indexed in memory, so a reopened ledger must rebuild it: each
// record goes 24 h after the later of its end and its deadline.
func TestReopenedLedgerRebuildsRetention(t *testing.T) {
	h := newHost(t, true)
	finished, rejected, unfinished := testID, "22222222222222222222222222222222", "33333333333333333333333333333333"
	must(t, h.s.Receive(action(t, finished, 1, 5000, args())))
	_, e := h.s.Complete(h.ctx, "succeeded", map[string]any{}, "")
	must(t, e)
	must(t, h.s.Receive(action(t, rejected, 2, 9000, args()))) // wrong epoch
	must(t, h.s.Receive(action(t, unfinished, 1, 7000, args())))
	if h.s.pending() != 1 {
		t.Fatal("pending", h.s.pending())
	}
	h.s.ledger.close() // abrupt loss: the unfinished action is recovered
	h.cfg.Create = false
	s, e := New(h.cfg)
	must(t, e)
	h.s = s
	if s.pending() != 0 {
		t.Fatal("recovered action still pending")
	}
	left := 3
	for _, deadline := range []uint64{5000, 7000, 9000} {
		for _, n := range []uint64{deadline + retention - 1, deadline + retention} {
			h.n.Store(n)
			_, e = s.now()
			must(t, e)
			s.prune()
			if n == deadline+retention {
				left--
			}
			if len(s.ledger.data.Actions) != left {
				t.Fatal("at", n, "want", left, "got", len(s.ledger.data.Actions))
			}
		}
	}
}
