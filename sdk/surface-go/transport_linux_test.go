//go:build linux

package surface

import (
	"context"
	"encoding/binary"
	"errors"
	"fmt"
	"io"
	"net"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"strings"
	"sync/atomic"
	"syscall"
	"testing"
	"time"
)

func TestFramingFragmentationCoalescingAndFatalLengths(t *testing.T) {
	raw := []byte{0xa0}
	f, e := Frame(raw)
	must(t, e)
	var p Frames
	var got [][]byte
	for _, b := range append(f, f...) {
		v, e := p.Feed([]byte{b})
		must(t, e)
		got = append(got, v...)
	}
	must(t, p.EOF())
	if !reflect.DeepEqual(got, [][]byte{raw, raw}) {
		t.Fatal(got)
	}
	for _, n := range []uint32{0, MaxFrame + 1} {
		var p Frames
		header := make([]byte, 4)
		binary.BigEndian.PutUint32(header, n)
		if _, e := p.Feed(header); e == nil {
			t.Fatal("bad length accepted")
		}
	}
	p = Frames{}
	_, e = p.Feed(f[:len(f)-1])
	must(t, e)
	if p.EOF() != io.ErrUnexpectedEOF {
		t.Fatal("partial frame accepted")
	}
}
func readFrame(t *testing.T, c net.Conn) map[string]any {
	t.Helper()
	must(t, c.SetReadDeadline(time.Now().Add(3*time.Second)))
	h := make([]byte, 4)
	_, e := io.ReadFull(c, h)
	must(t, e)
	n := binary.BigEndian.Uint32(h)
	if n == 0 || n > MaxFrame {
		t.Fatal("bad output length")
	}
	raw := make([]byte, n)
	_, e = io.ReadFull(c, raw)
	must(t, e)
	m, e := decodeMessage(raw)
	must(t, e)
	return m
}
func sendFragments(t *testing.T, c net.Conn, raw []byte) {
	t.Helper()
	fr, e := Frame(raw)
	must(t, e)
	must(t, c.SetWriteDeadline(time.Now().Add(3*time.Second)))
	for _, b := range fr {
		_, e = c.Write([]byte{b})
		must(t, e)
	}
}
func socketDir(t *testing.T) string {
	t.Helper() // long task TMPDIR must not exceed sockaddr_un.sun_path
	dir, e := os.MkdirTemp("", "cg-")
	must(t, e)
	t.Cleanup(func() { _ = os.RemoveAll(dir) })
	return dir
}
func TestAuthenticatedUnixRealSurfaceAndFatalDisconnect(t *testing.T) {
	h := newHost(t, false)
	must(t, h.s.Disconnect())
	l, e := ListenUnix(filepath.Join(socketDir(t), "s"), uint32(os.Getuid()), int32(os.Getpid()))
	must(t, e)
	defer l.Close()
	done := make(chan error, 1)
	go func() {
		c, e := l.Accept()
		if e != nil {
			done <- e
			return
		}
		defer c.Close()
		done <- ServeUnix(context.Background(), h.s, c, ServeOptions{HelloID: testID, Configured: func() error { return h.s.Grant(h.grants()) }})
	}()
	c, e := DialUnix(l.path, uint32(os.Getuid()), int32(os.Getpid()))
	must(t, e)
	defer c.Close()
	if readFrame(t, c)["type"] != "hello" {
		t.Fatal("no hello")
	}
	reply, e := message("hello_reply", map[string]any{"selection": map[string]any{"version": "0.1"}, "correlation_id": testID})
	must(t, e)
	sendFragments(t, c, reply)
	if readFrame(t, c)["type"] != "capabilities" || readFrame(t, c)["type"] != "grants" {
		t.Fatal("bad handshake")
	}
	sendFragments(t, c, action(t, testID, 2, 10000, args()))
	if body(readFrame(t, c))["accepted"] != true || body(readFrame(t, c))["kind"] != "action.outcome" {
		t.Fatal("no native dispatch")
	}
	_, e = c.Write([]byte{0, 0, 0, 0})
	must(t, e)
	select {
	case e := <-done:
		if e == nil {
			t.Fatal("malformed frame not fatal")
		}
	case <-time.After(3 * time.Second):
		t.Fatal("no fatal disconnect")
	}
	if h.s.Ready() || h.effects != 1 {
		t.Fatal("surface did not disconnect/execute")
	}
}
func TestUnixRejectsWrongUIDAndUnsafePaths(t *testing.T) {
	dir := socketDir(t)
	l, e := ListenUnix(filepath.Join(dir, "s"), uint32(os.Getuid()+1), 0)
	must(t, e)
	defer l.Close()
	done := make(chan error, 1)
	go func() {
		c, e := l.Accept()
		if c != nil {
			_ = c.Close()
		}
		done <- e
	}()
	c, e := net.Dial("unix", l.path)
	must(t, e)
	defer c.Close()
	if e = <-done; e == nil {
		t.Fatal("wrong UID allowed")
	}
	if _, e = ListenUnix(l.path, uint32(os.Getuid()), 0); e == nil {
		t.Fatal("preexisting path replaced")
	}
	must(t, os.Chmod(dir, 0755))
	if _, e = ListenUnix(filepath.Join(dir, "other"), uint32(os.Getuid()), 0); e == nil {
		t.Fatal("unsafe directory accepted")
	}
	must(t, os.Chmod(dir, 0700))
}
func TestUnixWrongPIDClosesConnection(t *testing.T) {
	l, e := ListenUnix(filepath.Join(socketDir(t), "s"), uint32(os.Getuid()), int32(os.Getpid()+1))
	must(t, e)
	defer l.Close()
	for _, dial := range []bool{false, true} {
		peer, got := (*net.UnixConn)(nil), error(nil)
		if dial {
			_, got = DialUnix(l.path, l.uid, l.pid)
			peer, e = l.listener.AcceptUnix()
		} else {
			peer, e = net.DialUnix("unix", nil, &net.UnixAddr{Name: l.path, Net: "unix"})
			_, got = l.Accept()
		}
		must(t, errors.Join(e, peer.SetReadDeadline(time.Now().Add(time.Second))))
		defer peer.Close()
		if _, e = peer.Read(make([]byte, 1)); e != io.EOF || got == nil || got.Error() != "unauthenticated runtime peer" {
			t.Fatal(dial, got, e)
		}
	}
}
func TestSurfaceConformance(t *testing.T) {
	dir := t.TempDir()
	binary := filepath.Join(dir, "surface")
	cmd := exec.Command("go", "build", "-o", binary, "./cmd/conformance")
	if out, e := cmd.CombinedOutput(); e != nil {
		t.Fatalf("build adapter: %s %v", out, e)
	}
	// Keep non-opted-in real-time qualification separate from fixture-clock cases.
	live := exec.Command("python3", "check_live_clock.py", binary)
	if out, e := live.CombinedOutput(); e != nil {
		t.Fatalf("real-clock adapter: %s %v", out, e)
	} else {
		t.Log(string(out))
	}
	// Observe real setup clock provisioning and run both unchanged suffix controls.
	stalled := exec.Command("python3", "check_fixture_clock_setup.py", binary)
	if out, e := stalled.CombinedOutput(); e != nil {
		t.Fatalf("fixture scheduler-stall regression: %s %v", out, e)
	} else {
		t.Log(string(out))
	}
	cmd = exec.Command("python3", "check_conformance.py", "--binary", binary, "--junit", filepath.Join(dir, "surface.xml"))
	if out, e := cmd.CombinedOutput(); e != nil {
		t.Fatalf("shared surface cases: %s %v", out, e)
	} else {
		t.Log(string(out))
	}
}

func socketPair(t *testing.T) (int, net.Conn) {
	t.Helper()
	fds, e := syscall.Socketpair(syscall.AF_UNIX, syscall.SOCK_STREAM|syscall.SOCK_CLOEXEC, 0)
	must(t, e)
	f := os.NewFile(uintptr(fds[1]), "peer")
	c, e := net.FileConn(f)
	must(t, e)
	must(t, f.Close())
	t.Cleanup(func() { _ = c.Close(); _ = syscall.Close(fds[0]) })
	return fds[0], c
}
func readAck(t *testing.T, c net.Conn) uint64 {
	t.Helper()
	must(t, c.SetReadDeadline(time.Now().Add(3*time.Second)))
	var raw [8]byte
	_, e := io.ReadFull(c, raw[:])
	must(t, e)
	return binary.BigEndian.Uint64(raw[:])
}

// The ADR-0021 fixture clock: time moves only by explicit advances, and every advance
// and frame is acknowledged with the logical time only after its output is written.
func TestFixtureClockAcknowledgesAfterOutputAndRejectsRetrograde(t *testing.T) {
	h := newHost(t, false)
	must(t, h.s.Disconnect())
	data, peer := socketPair(t)
	ctl, clockPeer := socketPair(t)
	var logical atomic.Uint64
	done := make(chan error, 1)
	go func() {
		done <- ServeFD(context.Background(), h.s, data, data, ServeOptions{HelloID: testID,
			Configured: func() error { return h.s.Grant(h.grants()) },
			Control:    ctl,
			Advance: func(m uint64) error {
				if m < logical.Load() {
					return errors.New("retrograde")
				}
				logical.Store(m)
				return nil
			},
			Now: logical.Load})
	}()
	if readFrame(t, peer)["type"] != "hello" {
		t.Fatal("no hello")
	}
	reply, e := message("hello_reply", map[string]any{"selection": map[string]any{"version": "0.1"}, "correlation_id": testID})
	must(t, e)
	sendFragments(t, peer, reply)
	if got := readAck(t, clockPeer); got != 0 {
		t.Fatalf("frame ack %d, want logical 0", got)
	}
	// The ack means the replies are already written: they must not need further time.
	if readFrame(t, peer)["type"] != "capabilities" || readFrame(t, peer)["type"] != "grants" {
		t.Fatal("bad handshake")
	}
	for _, micros := range []uint64{100_000, 100_000, 110_000} {
		var raw [8]byte
		binary.BigEndian.PutUint64(raw[:], micros)
		_, e = clockPeer.Write(raw[:])
		must(t, e)
		if got := readAck(t, clockPeer); got != micros {
			t.Fatalf("advance ack %d, want %d", got, micros)
		}
	}
	var raw [8]byte
	binary.BigEndian.PutUint64(raw[:], 109_999)
	_, e = clockPeer.Write(raw[:])
	must(t, e)
	select {
	case e = <-done:
		if e == nil || !strings.Contains(e.Error(), "retrograde") {
			t.Fatalf("retrograde advance accepted: %v", e)
		}
	case <-time.After(3 * time.Second):
		t.Fatal("retrograde advance did not stop the server")
	}
}

// Several hundred actions in one write cause far more output than the queues
// hold. Each still gets its answer and the link stays up.
func TestServeFDAnswersBurstLargerThanOutputQueue(t *testing.T) {
	for _, async := range []bool{false, true} {
		t.Run(fmt.Sprintf("async=%v", async), func(t *testing.T) {
			count := 300
			if async {
				count = 150
			}
			h := newHost(t, async)
			must(t, h.s.Disconnect())
			fd, peer := socketPair(t)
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
			raws := [][]byte{cancellationReply(t)}
			for i := range count {
				raws = append(raws, action(t, fmt.Sprintf("%032x", i), 2, 10000, args()))
			}
			must(t, peer.SetWriteDeadline(time.Now().Add(3*time.Second)))
			_, err := peer.Write(cancellationBatch(t, raws...))
			must(t, err)
			// Unfinished actions are limited to 64: the rest are refused, without
			// an outcome.
			wantAccepted, wantOutcomes := count, count
			if async {
				wantAccepted, wantOutcomes = 64, 0
			}
			accepts, outcomes := map[any]bool{}, map[any]bool{}
			accepted := 0
			for len(accepts) < count || len(outcomes) < wantOutcomes {
				switch m := readFrame(t, peer); {
				case m["type"] == "accept":
					accepts[body(m)["id"]] = true
					if body(m)["accepted"] == true {
						accepted++
					}
				case m["type"] == "event" && body(m)["kind"] == "action.outcome":
					outcome := body(m)["payload"].(map[string]any)
					if outcome["status"] != "succeeded" {
						t.Fatal(outcome)
					}
					outcomes[outcome["id"]] = true
				}
			}
			if accepted != wantAccepted {
				t.Fatalf("accepted %d, want %d", accepted, wantAccepted)
			}
			select {
			case err := <-done:
				t.Fatalf("link dropped: %v", err)
			default:
			}
			cancel()
			awaitCancellation(t, done)
		})
	}
}

// Frames that wait for output room, the peer's health among them, must not let
// the heartbeat expire while the peer keeps sending.
func TestServeFDCountsWaitingFramesAsHeartbeat(t *testing.T) {
	h := newHost(t, false)
	must(t, h.s.Disconnect())
	fd, peer := socketPair(t)
	// A small buffer stalls output after a few frames, so input has to wait.
	must(t, syscall.SetsockoptInt(fd, syscall.SOL_SOCKET, syscall.SO_SNDBUF, 4096))
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	done := make(chan error, 1)
	go func() {
		done <- ServeFD(ctx, h.s, fd, fd, ServeOptions{HelloID: testID,
			Configured: func() error { return h.s.Grant(h.grants()) }})
	}()
	raws := [][]byte{cancellationReply(t)}
	for i := range 100 {
		raws = append(raws, action(t, fmt.Sprintf("%032x", i), 2, 30_000_000, args()))
	}
	_, err := peer.Write(cancellationBatch(t, raws...))
	must(t, err)
	health, err := message("health", map[string]any{"state": "ready", "clock": uint64(1), "pending": 0, "correlation_id": testID})
	must(t, err)
	alive := func() {
		t.Helper()
		select {
		case err := <-done:
			t.Fatalf("link dropped: %v", err)
		case <-time.After(200 * time.Millisecond):
		}
	}
	// Move time only once output has stalled and frames really wait: until then
	// every received action refreshes the heartbeat by itself.
	admitted := func() int {
		h.s.mu.Lock()
		defer h.s.mu.Unlock()
		return len(h.s.ledger.data.Actions)
	}
	for last := -1; last != admitted() || last == 0; {
		last = admitted()
		alive()
		alive()
	}
	if n := admitted(); n >= 100 {
		t.Fatalf("output did not stall: %d actions received", n)
	}
	// 5.8 s of surface time pass with a health frame half way.
	h.n.Add(2_900_000)
	_, err = peer.Write(cancellationBatch(t, health))
	must(t, err)
	alive()
	h.n.Add(2_900_000)
	alive()
	for outcomes := 0; outcomes < 100; {
		if m := readFrame(t, peer); m["type"] == "event" {
			outcomes++
		}
	}
	cancel()
	awaitCancellation(t, done)
}
