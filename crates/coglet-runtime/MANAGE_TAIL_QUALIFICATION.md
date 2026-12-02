# Neutral committed-log/tail qualification

Run the **same** Python raw-wire corpus against `reference` and `mock`:

```text
cargo build --offline --locked -j2 -p coglet-runtime --example manage_preinstall_peer
python3 crates/coglet-runtime/tools/manage-preinstall-conformance.py \
  --installed --tail --scratch <private-scratch-directory> --output <report.json>
```

`--tail` requires `--installed`. Counts are asserted programmatically with unique
names and identical reference/mock lists: default 18 each, installed 39 each,
installed plus tail 50 each. Reports retain running/failed/passed state and errors;
no skipped cases are accepted. Original patch/install receipt checks are unchanged.
Both peers' delegation grants include `manage.tail_log`; the Python install proof
is independently signed using OpenSSL with the same sorted method list.

## Actual boundary and limits

The bridge's `append_logs` and `read_paths` commands are **trusted-local test
controls**, not hub methods. They accept caller-provided bytes, not expected
replies. On reference, an explicitly synthetic `Engine` appends files using
`StepHost::guest_write`, through `RuntimeService::run_next` and its real committed
WAL/log-stream boundary. The target is started locally for that step and restored
to stopped afterwards. On mock, its independent `append_logs` implementation
commits file bytes and ordered JSONL entries to its actual SQLite store.

Handler restart retires the original handler/SQL/WAL and reopens those same files
on the same authenticated encrypted iroh connection. The trusted bridge reads the
retired original WAL's current trace identity before opening the handler, because
installed code cuts create successor traces. It retries **only** WAL lock
contention for at most three seconds while prior task destructors retire custody;
other recovery errors fail immediately. Producer event sequences advance from
actual committed record count to avoid reusing recovered source reservations.

This is **not native Wasm execution, daemon SIGKILL recovery, a real process
restart, independent program replay, or full router/native conformance**. Production
runtime/mock source, wire methods, authorization and timeout behavior are not
relaxed. Empty equality uses a 250 ms request timeout; data-bearing operations
use a finite 1000 ms timeout (a 250 ms multi-frame read after reopen expired after
one frame on this host). The client never sends FIN on a tail request and checks
EOF after each terminal reply.

## Requirement-to-test matrix

All names below execute on both implementations without role filtering or skips.

| Requirement | Named case |
|---|---|
| Empty highwater equality waits then returns the same cursor | `tail-empty-equality-waits-timeout` |
| Independently constructed compact sorted-key UTF-8 JSONL; write order, spaces/Unicode, binary append split at 32768 bytes with contiguous file offsets | `tail-committed-jsonl-order-unicode-binary-split` |
| Resume inside an entry; concatenate bounded contiguous raw wire chunks | `tail-partial-cursor-chunks` |
| Credits 7, 41, 65536 are cumulative, not additive | `tail-cumulative-credit` |
| Highwater exceeds cap, exactly 65536 bytes returned, chunks at most 32768 | `tail-stream-65536-cap` |
| Offset strictly above actual independently derived highwater rejected | `tail-above-highwater-invalid` |
| No initial credit produces no data and typed `deadline_exceeded` | `tail-no-credit-starvation-typed` |
| Original cursor and exact original bytes survive original handler/SQL/WAL reopen | `tail-original-bytes-cursor-handler-sql-wal-reopen` |
| New actual committed append continues stream and file offsets after reopen | `tail-new-append-after-reopen` |
| Explicit empty local read paths deny export | `tail-explicit-empty-export-deny` |
| Narrow stdout scope cannot export even a stdout suffix when history contains other paths | `tail-narrow-all-history-export-deny` |

Verified locally: offline locked example build; `--help`; default **18/18**, installed
**39/39**, installed plus tail **50/50**, all with **zero skips**. This is focused
qualification, not a workspace/native-engine release gate.
