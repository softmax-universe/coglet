//go:build linux

package surface

import (
	"context"
	"errors"
	"syscall"
	"testing"
)

func setupFlags(t *testing.T, fd int) uintptr {
	t.Helper()
	flags, _, err := syscall.Syscall(syscall.SYS_FCNTL, uintptr(fd), syscall.F_GETFL, 0)
	if err != 0 {
		t.Fatal(err)
	}
	return flags
}

func setupPair(t *testing.T, nonblock bool) [2]int {
	t.Helper()
	fds, err := syscall.Socketpair(syscall.AF_UNIX, syscall.SOCK_STREAM|syscall.SOCK_CLOEXEC, 0)
	must(t, err)
	t.Cleanup(func() {
		_ = syscall.Close(fds[0])
		_ = syscall.Close(fds[1])
	})
	// Include an unrelated status flag so the assertion covers exact restoration,
	// not just the O_NONBLOCK bit.
	flags := setupFlags(t, fds[0]) | syscall.O_APPEND
	if nonblock {
		flags |= syscall.O_NONBLOCK
	}
	_, _, e := syscall.Syscall(syscall.SYS_FCNTL, uintptr(fds[0]), syscall.F_SETFL, flags)
	if e != 0 {
		t.Fatal(e)
	}
	return fds
}

func TestServeFDSetupPartialFailureRestoresFlags(t *testing.T) {
	for _, nonblock := range []bool{false, true} {
		name := "blocking"
		if nonblock {
			name = "nonblocking"
		}
		t.Run(name, func(t *testing.T) {
			h := newHost(t, false)
			fds := setupPair(t, nonblock)
			before := setupFlags(t, fds[0])
			// A closed, in-range descriptor reaches F_GETFL after input setup.
			bad, err := syscall.Dup(fds[1])
			must(t, err)
			must(t, syscall.Close(bad))
			err = ServeFD(context.Background(), h.s, fds[0], bad, ServeOptions{HelloID: testID})
			if !errors.Is(err, syscall.EBADF) {
				t.Fatalf("setup error = %v, want EBADF", err)
			}
			if got := setupFlags(t, fds[0]); got != before {
				t.Fatalf("input flags = %#x, want original %#x", got, before)
			}
			if h.s.Ready() {
				t.Fatal("setup failure did not disconnect surface")
			}
		})
	}
}

func TestServeFDSetupNormalTerminationRestoresFlags(t *testing.T) {
	for _, shared := range []bool{false, true} {
		name := "distinct"
		if shared {
			name = "shared"
		}
		t.Run(name, func(t *testing.T) {
			for _, nonblock := range []bool{false, true} {
				name := "blocking"
				if nonblock {
					name = "nonblocking"
				}
				t.Run(name, func(t *testing.T) {
					h := newHost(t, false)
					must(t, h.s.Disconnect())
					input := setupPair(t, nonblock)
					out := input[0]
					if !shared {
						out = setupPair(t, nonblock)[0]
					}
					before := map[int]uintptr{input[0]: setupFlags(t, input[0]), out: setupFlags(t, out)}
					// EOF is a successful transport termination, not a setup error.
					must(t, syscall.Shutdown(input[1], syscall.SHUT_WR))
					ready := false
					err := ServeFD(context.Background(), h.s, input[0], out, ServeOptions{HelloID: testID, Ready: func() {
						ready = true
						for fd := range before {
							if setupFlags(t, fd)&syscall.O_NONBLOCK == 0 {
								t.Errorf("descriptor %d was not made nonblocking", fd)
							}
						}
					}})
					must(t, err)
					if !ready || h.s.Ready() {
						t.Fatal("transport did not open and disconnect")
					}
					for fd, want := range before {
						if got := setupFlags(t, fd); got != want {
							t.Errorf("descriptor %d flags = %#x, want original %#x", fd, got, want)
						}
					}
				})
			}
		})
	}
}
