---
status: idea
priority: medium
issue: 844
source: Aurora t_5c707dbcb2164d37; main 37d41176182b3c9f262d07644afb9c46926542ac
created: 2026-12-14
---

# Clean up Python UnixListener socket after failed setup

## Problem / Motivation

At main `37d41176182b3c9f262d07644afb9c46926542ac`,
`sdk/surface-python/coglet_surface/transport.py:114-124` binds a socket,
assigns `self.socket`, chmods its path, records its inode, and calls listen.
If chmod or listen raises after bind, the exception handler closes the
socket descriptor but does not remove its filesystem entry. Because
`__enter__` failed, Python does not call `__exit__`. The next startup at the
same path fails with `EADDRINUSE` even after the transient failure is gone.
This is a local startup-recovery defect, not a demonstrated authorization
bypass or a historical production outage.

Fresh disposable Linux probe: patch only transport's `os.chmod` to raise
`OSError('injected chmod failure')` during `UnixListener.__enter__`.
Observed output:

    first setup: injected chmod failure
    path remains after failed enter: True fd closed: -1
    retry: OSError 98 [Errno 98] Address already in use
    control setup after private cleanup: success

The control unlinked only the probe's own socket in its private temporary
directory, then used the unmodified listener successfully. No product source
was edited to reproduce this. Fault injection establishes the failure path;
it does not measure the frequency of real chmod/listen failures.

## Proposed Design

Required invariant: failed setup retires the socket entry created by that
attempt without deleting any preexisting or replacement entry. Descriptor
cleanup must still happen, and peer credential checks and private-directory
admission must remain unchanged. Preserve the original setup exception if
best-effort path cleanup also fails.

Suggested mechanism: track successful bind and the bound path's identity before
later fallible setup steps; use that identity to perform bounded conditional
cleanup on failed entry. Reuse normal-exit cleanup where appropriate, without
assuming `self.inode` exists when chmod fails. Do not blindly unlink by name.
Implementation must examine replacement/identity behavior before choosing the
smallest safe mechanism; this proposal is not a claim that inode checking alone
solves arbitrary concurrent namespace mutation.

Touch-set: `sdk/surface-python/coglet_surface/transport.py` and focused transport
tests only, in `python_sdk_sim`. One cohesive builder slice; no manifest,
workflow, frozen specification, ledger, decision, or package-export change.

## What Not to Take / Non-Goals

- No startup deletion of arbitrary stale sockets, automatic repair daemon,
  locking subsystem, or stronger multi-tenant threat model.
- No change to socket ownership/modes, symlink refusal, OS peer credentials,
  kill behavior, wire framing, queue bounds, or SQLite receipt semantics.
- Queue-capacity and ledger namespace probes from the scout are not promoted
  into this candidate: fail-closed overflow is not itself a contract violation,
  and path replacement is not evidence of an in-scope threat under trusted
  single-owner storage.

## Acceptance Criteria

- [ ] With an injected chmod failure after successful bind, entry raises the
  original error, closes its descriptor, removes only its own path, and a fresh
  listener at the same path succeeds once injection is removed.
- [ ] Repeat for a failure in listen after chmod/inode capture.
- [ ] A preexisting socket/file causes refusal and remains untouched.
- [ ] A deliberately substituted different entry during failed setup remains
  untouched; test cleanup errors without masking the setup error.
- [ ] Normal enter/accept/exit and wrong-peer-UID refusal remain covered.
- [ ] Run `python3 -m unittest discover -s sdk/surface-python/tests -v` AND
  `uv run --project sdk/surface-python pytest sdk/surface-python/tests -q`.
  The named unittest command currently executes only three unittest methods;
  it does not collect the pytest-function transport tests. Use a short private
  pytest base path on workers whose default temporary path exceeds AF_UNIX
  limits, without weakening production path checks.

## Deduplication / Evidence Scope

Read AGENTS.md, docs/plan.md, OPTIMIZE.md, and project/worker notes; searched all
`docs/ideas/` and `docs/specs/` statuses, including preserved negative outcomes.
No listener-failed-entry candidate found. Read the complete transport and ledger
modules plus transport/ledger/bounds/receipt-capacity tests. Checked all 38 open
PRs' file inventories and recent merged Python work, including #730 (receipt
bound), #819 (prepare mutation), #824 (decision helpers), and #838 (Go ServeFD
flag rollback); these do not repair Python UnixListener entry cleanup.

`repopt loops --view coglet --unified --json` reported complete active/history
collection (486 historical cards, 14 active rows). Related Python owners concern
prepare isolation, receipt bounds, and decision utilities, not this listener
path. Recheck main and active ownership before implementation; this is a scout
proposal, not implementation or approval.
