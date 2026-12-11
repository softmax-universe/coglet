# Paired runtime clock calculation
`paired_runtime_clock.py` is trusted-supervisor startup arithmetic, not a sampler
or E2E proof. Never turn install-time constants, `runtime.time`, or WAL diagnostics
into live runtime observations.

Required invariant: origin and receiver deadlines refer to the same instant with
bounded uncertainty; discard mappings when either runtime instance changes.
Suggested mechanism: ONE supervisor brackets each actual native query using its
own monotonic clock. Sequential queries are valid; subtracting their raw logical
values is not. The tool subtracts logical-minus-supervisor intervals and returns
the midpoint and worst-case round-trip uncertainty. All units are microseconds.

    python3 apps/softmax-mac/tools/paired_runtime_clock.py \
        --max-uncertainty-us 50000 --max-span-us 1000000 < paired-samples.json

Input has exactly `origin` and `receiver`, each with exactly these fields:

    runtime_id: actual runtime/coglet identity
    instance: observed live instance identity
    logical_us: native logical clock sample
    before_us: supervisor monotonic timestamp before the query
    after_us: same supervisor monotonic timestamp after its response

The remote native timestamp is NOT a supervisor bracket. IDs are correlation,
not authentication. Authenticate the process using existing local/inherited or
SSH supervisor custody and verify both instances before use. No new credentials,
listener, service, or signing scheme is introduced.

The interval bounds observation latency only and assumes both clocks advance at
one microsecond per supervisor microsecond during the bounded startup span. It
is not an unlimited lease, drift estimate, or continuity proof across reboot,
helper restart, sleep, or deployment. Reserve additional deadline margin at least
as large as uncertainty; never add uncertainty to permission lifetime. Zero is
never an implicit offset. Overflow, invalid/ambiguous fields, wide brackets and
excessive collection span are refused.

Integration boundary: the arithmetic CLI remains standalone. Opted-in daily-loop
startup uses a separate conservative consumer:

- `runtime_clock_sample` on the EXISTING private readiness socket reads the
  already-open `RuntimeService` under its mutex, with no WAL open/write. Reply:
  runtime ID, native instance, retained anchor, live logical/continuous sample,
  challenge and daemon instance. Original gateway readiness remains independent.
- `query_runtime_clock.py --socket /canonical/private/ready.sock --target coglet:...`
  validates ownership/modes and closed challenge-bound metadata under one absolute
  timeout. Run as receiver owner over existing trusted SSH, not a new listener.
- Supply a caller-owned executable SSH wrapper emitting only metadata through
  `daily_loop_proof.py --peer-clock-command /absolute/wrapper --peer hub:...
  --receiver coglet:...` plus ordinary flags. There is no default host/shell string.
- The proof brackets queries with Darwin continuous time and pins receiver native
  and daemon instances across local restart. Every helper startup gets NEW origin
  inherited-channel and remote samples; receiver change stops rather than remaps.
- Test-hook-only consumption requires one matching configured peer, <=100ms query
  and <=2s startup age. The LOWER offset bound shortens transport deadlines, never
  extends them. Only generated config changes, not persisted `work_router.json`.
  Native request-bound Work admission/calibration remains mandatory.

These seams are NOT deployed or live-qualified. Complete hosted collection and
startup/restart qualification remains required. Silent proof lacks native
provider/screen/overlay/Escape owners and proves neither Realtime nor installed-app
acceptance. Do not deploy unfinished slices or reuse entered/unknown fixtures.
Wrappers must be regular caller-owned executables in caller-owned parents, neither
writable by others; ancestors are trusted operator infrastructure. The sampler
owns/reaps a fresh process group and bounds nonblocking output reads, including
stdout-retaining descendants. Metadata decoders reject duplicate JSON members.

    python3 -m unittest discover -s apps/softmax-mac/scripts/tests -p test_paired_runtime_clock.py
