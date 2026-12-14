// Scout probe only: run from sdk/surface-go; no product-source edits.
package main

import (
 "encoding/json"
 "fmt"
 "os"
 "path/filepath"
 surface "github.com/softmax-universe/coglet/sdk/surface-go"
)

func must(err error) { if err != nil { panic(err) } }
func snapshot(path string) string {
 raw, err := os.ReadFile(path); must(err)
 var sealed struct { Data json.RawMessage }; must(json.Unmarshal(raw, &sealed))
 var d struct { Epoch uint64; Killed bool; Running bool }; must(json.Unmarshal(sealed.Data, &d))
 return fmt.Sprintf("epoch=%d killed=%t running=%t", d.Epoch, d.Killed, d.Running)
}
func main() {
 dir, err := os.MkdirTemp(os.Getenv("TMPDIR"), "go-closed-ledger-"); must(err); defer os.RemoveAll(dir)
 must(os.Chmod(dir, 0700))
 cfg := surface.Config{Identity: "surface:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", Ledger: filepath.Join(dir,"ledger"), Create: true, Clock: func() uint64 { return 100 }, Stop: func(){}}
 old, err := surface.New(cfg); must(err); must(old.Close())
 cfg.Create = false
 current, err := surface.New(cfg); must(err); defer current.Close()
 must(current.Kill("operator stop"))
 fmt.Println("current owns lock, after Kill:", snapshot(cfg.Ledger))
 _, err = old.Open("11111111111111111111111111111111")
 if err == nil { panic("closed Open unexpectedly succeeded") }
 fmt.Println("closed old.Open error:", err)
 fmt.Println("current still owns lock, after rejected old.Open:", snapshot(cfg.Ledger))
 fmt.Println("current in-memory epoch:", current.Epoch())
}
