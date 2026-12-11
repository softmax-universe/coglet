# Paired runtime clock calculation

`paired_runtime_clock.py` is the arithmetic component of a trusted-supervisor
startup calibration, not a runtime sampler or an E2E proof. It must not be used
to turn install-time constants, `runtime.time`, or a WAL diagnostic into a live
runtime observation.

Required invariant: origin and receiver deadlines refer to the same instant,
with bounded uncertainty, and a mapping is discarded when either runtime
instance changes. Suggested mechanism: a supervisor brackets each actual native
runtime clock query with its own monotonic clock. Sequential queries are valid;
subtracting their raw logical values is not. The tool subtracts the two
logical-minus-supervisor intervals and returns the midpoint and worst-case
round-trip uncertainty. Input units are microseconds everywhere.

Example invocation (input must contain actual live metadata, not these docs):

    python3 apps/softmax-mac/tools/paired_runtime_clock.py \
        --max-uncertainty-us 50000 --max-span-us 1000000 < paired-samples.json

The input object has exactly `origin` and `receiver`. Each has exactly:

    runtime_id: the actual runtime/coglet identity
    instance: the observed live instance identity
    logical_us: native logical clock sample
    before_us: supervisor monotonic timestamp before sending that query
    after_us: same supervisor monotonic timestamp after receiving its response

Both brackets must be taken by ONE supervisor. The remote clock's local native
timestamp is not a supervisor bracket. IDs and instance fields are retained for
operator correlation, not authenticated by this arithmetic tool. The caller
must authenticate the sampled process through its existing local/inherited or
SSH supervisor channel and verify that both instances remain unchanged before
using the result. No new credentials, listener, service, or signing scheme is
introduced here.

The returned interval bounds observation latency only. It assumes both runtime
clocks advance at one microsecond per supervisor microsecond during the bounded
startup span. It is not an unlimited lease, a drift estimate, or proof of clock
continuity across reboot, helper restart, host sleep, or a later deployment.
Callers must reserve an additional deadline margin at least as large as the
reported uncertainty rather than adding uncertainty to permission lifetime.
A zero uncertainty threshold permits only exact brackets; zero is never an
implicit offset. Overflow, ambiguous/invalid fields, overly wide brackets, and
an excessive collection span are refused.

Integration boundary: the arithmetic CLI above is still a standalone diagnostic.
The opted-in daily-loop startup now has a separate conservative consumer:

- `runtime_clock_sample` on the EXISTING private readiness socket reads the
  already-open `RuntimeService` under its existing mutex. It neither opens nor
  writes a WAL. The reply contains runtime ID, native instance, retained anchor,
  live logical/continuous sample, challenge and daemon instance. It does not
  assert gateway/provider readiness; the original readiness method is unchanged.
- `query_runtime_clock.py --socket /canonical/private/ready.sock --target coglet:...`
  checks endpoint ownership/modes and a closed challenge-bound reply under one
  absolute timeout. Run it under the receiver service's owner via the existing
  trusted SSH supervisor channel. No new listener/service is introduced.
- A caller-owned canonical executable SSH wrapper emits only that metadata.
  Pass its path to `daily_loop_proof.py --peer-clock-command /absolute/wrapper
  --peer hub:... --receiver coglet:...` alongside the ordinary required flags.
  No shell command string or default remote host is embedded in the proof.
- The proof brackets the wrapper with the Mini's Darwin continuous clock and
  pins the receiver native/daemon instances across the local helper restart.
  Each helper incarnation obtains a NEW origin inherited-channel sample and a
  NEW remote query. A changed receiver stops, rather than adopting a new one.
- The test-hook-only startup consumer requires one matching configured peer,
  <=100ms query bracket and <=2s startup age. It uses the LOWER offset bound,
  not the midpoint, so observation uncertainty can only shorten the outer
  receiver transport deadline, never extend it. It changes only generated
  per-launch config; persisted `work_router.json` is not rewritten. Native
  request-bound Work admission/calibration remains independent and mandatory.

These seams are NOT yet deployed or live-qualified. A wrapper's descendant
must not retain stdout; nonblocking bounded reads reject it rather than hang.
The complete live collection/consumer path still needs qualification against the
actual hosted socket, and native provider/screen/overlay/Escape owners remain
unavailable in the silent proof. None of this establishes Realtime, physical
screen/overlay, Escape or installed-app acceptance. Do not deploy an unfinished
slice or reuse an entered/unknown fixture to test it.

Focused offline tests:

    python3 -m unittest discover -s apps/softmax-mac/scripts/tests \
        -p test_paired_runtime_clock.py
The SSH wrapper must be a regular caller-owned executable in a caller-owned parent directory, neither writable by group/others. Ancestor directories are trusted operator infrastructure. The sampler owns a fresh process group and kills remaining children at query completion or timeout. Python metadata decoders reject duplicate JSON members.
