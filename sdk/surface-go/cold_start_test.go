package surface

import (
	"context"
	"os"
	"os/exec"
	"path/filepath"
	"testing"
	"time"
)

func TestNewPreparesWireClassifierBeforeConnect(t *testing.T) {
	const key = "COGLET_COLD_CLASSIFIER_PROFILE"
	if profile := os.Getenv(key); profile != "" {
		if anySchema != nil {
			t.Fatal("cold subprocess already initialized classifier")
		}
		dir := t.TempDir()
		if err := os.Chmod(dir, 0700); err != nil {
			t.Fatal(err)
		}
		s, err := New(Config{Identity: testSurface, Coglets: []string{testCoglet}, Ledger: filepath.Join(dir, "ledger"), Create: true, ContractProfile: profile, Stop: func() {}})
		if err != nil {
			t.Fatal(err)
		}
		defer func() { must(t, s.Close()) }()
		if anySchema == nil {
			t.Fatal("New left frame-classifier compilation on the connected transport path")
		}
		prepared := anySchema
		hello, err := s.Open(testID)
		must(t, err)
		if privateFrame(hello) || authorityFrame(hello) {
			t.Fatal("hello classified as private or authority-bearing")
		}
		if anySchema != prepared {
			t.Fatal("transport classification replaced prepared schema")
		}
		return
	}
	for _, profile := range []string{ProfileSurface01, ProfileSurface02} {
		t.Run(profile, func(t *testing.T) {
			ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
			defer cancel()
			cmd := exec.CommandContext(ctx, os.Args[0], "-test.run=^TestNewPreparesWireClassifierBeforeConnect$")
			cmd.Env = append(os.Environ(), key+"="+profile)
			if out, err := cmd.CombinedOutput(); err != nil {
				t.Fatalf("cold constructor: %v\n%s", err, out)
			}
		})
	}
}
