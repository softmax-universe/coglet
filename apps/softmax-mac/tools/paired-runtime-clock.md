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

Current integration boundary: no native sampler calls this component yet.
It does not update `work_router.json`, run the daily-loop proof, or establish
Realtime, screen, overlay, Escape, or installed-app acceptance. Before enabling
a live fixture, wire actual origin/receiver sampling into the startup owner,
retain those receipts, and test invalidation and uncertainty handling at the
consumer boundary. Never reuse an entered/unknown live fixture to test this.

Focused offline tests:

    python3 -m unittest discover -s apps/softmax-mac/scripts/tests \
        -p test_paired_runtime_clock.py
