//go:build linux

package surface

import (
	"context"
	"errors"
	"fmt"
	"syscall"
	"testing"
	"time"
)

func cancellationReply(t *testing.T) []byte {
	t.Helper()
	raw, err := message("hello_reply", map[string]any{"selection": map[string]any{"version": "0.1"}, "correlation_id": testID})
	must(t, err)
	return raw
}

func cancellationBatch(t *testing.T, raws ...[]byte) []byte {
	t.Helper()
	var batch []byte
	for _, raw := range raws {
		frame, err := Frame(raw)
		must(t, err)
		batch = append(batch, frame...)
	}
	return batch
}

func awaitCancellation(t *testing.T, done <-chan error) {
	t.Helper()
	select {
	case err := <-done:
		if !errors.Is(err, context.Canceled) {
			t.Fatalf("ServeFD = %v, want context.Canceled", err)
		}
	case <-time.After(3 * time.Second):
		t.Fatal("cancellation did not terminate idle transport")
	}
}

func assertCancellationCleanup(t *testing.T, h *testHost, effects, actions int) {
	t.Helper()
	if h.s.Ready() || len(h.s.grants) != 0 || h.effects != effects || len(h.s.ledger.data.Actions) != actions {
		t.Fatalf("after cancellation: ready=%v grants=%d effects=%d actions=%d; want false/0/%d/%d",
			h.s.Ready(), len(h.s.grants), h.effects, len(h.s.ledger.data.Actions), effects, actions)
	}
}

func TestServeFDConfiguredCancellationStopsCoalescedAct(t *testing.T) {
	h := newHost(t, false)
	must(t, h.s.Disconnect())
	fds := setupPair(t, false)
	before := setupFlags(t, fds[0])
	// Preload one small write before ServeFD starts, so both frames are in the
	// same decoded batch, independent of goroutine or network scheduling.
	batch := cancellationBatch(t, cancellationReply(t), action(t, testID, 2, 10000, args()))
	n, err := syscall.Write(fds[1], batch)
	must(t, err)
	if n != len(batch) {
		t.Fatal("short batch write")
	}
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	err = ServeFD(ctx, h.s, fds[0], fds[0], ServeOptions{HelloID: testID, Configured: func() error {
		if err := h.s.Grant(h.grants()); err != nil {
			return err
		}
		cancel()
		return nil
	}})
	if !errors.Is(err, context.Canceled) {
		t.Fatalf("ServeFD = %v, want context.Canceled", err)
	}
	assertCancellationCleanup(t, h, 0, 0)
	if got := setupFlags(t, fds[0]); got != before {
		t.Fatalf("flags = %#x, want %#x", got, before)
	}
}

func TestServeFDPollCancellationPreventsNextAct(t *testing.T) {
	h := newHost(t, false)
	must(t, h.s.Disconnect())
	fds := setupPair(t, false)
	_, err := syscall.Write(fds[1], cancellationBatch(t, cancellationReply(t)))
	must(t, err)
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	pollCancelled := false
	err = ServeFD(ctx, h.s, fds[0], fds[0], ServeOptions{HelloID: testID,
		Configured: func() error { return h.s.Grant(h.grants()) },
		Poll: func() error {
			if h.s.Ready() {
				batch := cancellationBatch(t, action(t, testID, 2, 10000, args()))
				n, err := syscall.Write(fds[1], batch)
				if err != nil {
					return err
				}
				if n != len(batch) {
					return fmt.Errorf("short action write: %d", n)
				}
				pollCancelled = true
				cancel()
			}
			return nil
		}})
	if !errors.Is(err, context.Canceled) || !pollCancelled {
		t.Fatalf("ServeFD = %v, poll cancelled = %v", err, pollCancelled)
	}
	assertCancellationCleanup(t, h, 0, 0)
}

func TestServeFDIdleCancellationClearsGrantsAndStaleEffect(t *testing.T) {
	h := newHost(t, true)
	must(t, h.s.Disconnect())
	fd, peer := socketPair(t)
	before := setupFlags(t, fd)
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	done := make(chan error, 1)
	go func() {
		done <- ServeFD(ctx, h.s, fd, fd, ServeOptions{HelloID: testID,
			Configured: func() error { return h.s.Grant(h.grants()) }})
	}()
	if readFrame(t, peer)["type"] != "hello" {
		t.Fatal("no hello")
	}
	sendFragments(t, peer, cancellationReply(t))
	readFrame(t, peer) // capabilities
	readFrame(t, peer) // grants
	sendFragments(t, peer, action(t, testID, 2, 10000, args()))
	if body(readFrame(t, peer))["accepted"] != true {
		t.Fatal("action not admitted before cancellation")
	}
	// No EOF or additional input wakes the server; its bounded select must end.
	cancel()
	awaitCancellation(t, done)
	assertCancellationCleanup(t, h, 1, 1)
	called := false
	if err := h.ctx.Effect(func() error { called = true; return nil }); err == nil || called {
		t.Fatalf("stale Effect after disconnect: err=%v called=%v", err, called)
	}
	if got := setupFlags(t, fd); got != before {
		t.Fatalf("flags = %#x, want %#x", got, before)
	}
}

func TestServeFDCancellationRestoresDescriptorFlags(t *testing.T) {
	for _, layout := range []string{"distinct", "same", "dup"} {
		for _, nonblock := range []bool{false, true} {
			t.Run(fmt.Sprintf("%s/nonblock=%v", layout, nonblock), func(t *testing.T) {
				h := newHost(t, false)
				must(t, h.s.Disconnect())
				in := setupPair(t, nonblock)[0]
				out := in
				switch layout {
				case "distinct":
					out = setupPair(t, nonblock)[0]
				case "dup":
					var err error
					out, err = syscall.Dup(in)
					must(t, err)
					t.Cleanup(func() { _ = syscall.Close(out) })
				}
				before := map[int]uintptr{in: setupFlags(t, in), out: setupFlags(t, out)}
				ctx, cancel := context.WithCancel(context.Background())
				defer cancel()
				err := ServeFD(ctx, h.s, in, out, ServeOptions{HelloID: testID, Ready: cancel})
				if !errors.Is(err, context.Canceled) {
					t.Fatalf("ServeFD = %v, want context.Canceled", err)
				}
				assertCancellationCleanup(t, h, 0, 0)
				for fd, want := range before {
					if got := setupFlags(t, fd); got != want {
						t.Errorf("descriptor %d flags = %#x, want original %#x", fd, got, want)
					}
				}
			})
		}
	}
}
