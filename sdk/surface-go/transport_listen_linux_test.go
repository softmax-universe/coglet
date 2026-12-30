//go:build linux

package surface

import (
	"errors"
	"io/fs"
	"net"
	"os"
	"path/filepath"
	"testing"
)

// failSetup runs a listener setup whose chmod, after the bind, calls change and fails.
func failSetup(t *testing.T, path string, change func()) {
	t.Helper()
	failure := errors.New("injected setup failure")
	l, err := listenUnix(path, uint32(os.Getuid()), 0, func(string, os.FileMode) error {
		change()
		return failure
	})
	if l != nil || !errors.Is(err, failure) {
		t.Fatalf("listener %v, error %v", l, err)
	}
}

func TestListenUnixFailedSetupRemovesOwnEntry(t *testing.T) {
	path := filepath.Join(socketDir(t), "s")
	failSetup(t, path, func() {})
	if _, err := os.Lstat(path); !errors.Is(err, fs.ErrNotExist) {
		t.Fatalf("own entry left behind: %v", err)
	}
	l, err := ListenUnix(path, uint32(os.Getuid()), 0)
	must(t, err)
	must(t, l.Close())
}

func TestListenUnixFailedSetupKeepsReplacement(t *testing.T) {
	for _, kind := range []string{"file", "socket", "symlink"} {
		t.Run(kind, func(t *testing.T) {
			dir := socketDir(t)
			path, saved := filepath.Join(dir, "s"), filepath.Join(dir, "original")
			var replacement fs.FileInfo
			failSetup(t, path, func() {
				must(t, os.Rename(path, saved))
				switch kind {
				case "file":
					must(t, os.WriteFile(path, []byte("replacement"), 0600))
				case "socket":
					other, err := net.ListenUnix("unix", &net.UnixAddr{Name: path, Net: "unix"})
					must(t, err)
					t.Cleanup(func() { _ = other.Close() })
				case "symlink":
					// Points at the socket this attempt bound: following it would match.
					must(t, os.Symlink(saved, path))
				}
				var err error
				replacement, err = os.Lstat(path)
				must(t, err)
			})
			st, err := os.Lstat(path)
			must(t, err)
			if !os.SameFile(replacement, st) {
				t.Fatal("replacement changed")
			}
		})
	}
}
