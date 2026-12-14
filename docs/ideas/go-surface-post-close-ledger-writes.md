---
status: idea
priority: high
issue: 845
source: Aurora t_4de987e62f334375; sdk/surface-go lifecycle audit
created: 2026-12-14
---

# Fence Go Surface ledger writes after Close

## 0. Offer Brief

- Target & payoff: prevent a permanently closed Go Surface from overwriting a subsequent owner's durable kill latch and epoch. This is a lifecycle correctness bug, not a hostile multi-tenant scenario.
- Mechanism: reject post-Close operations without calling abort/save, and ensure the existing writer cannot save after releasing its ledger lock. One cohesive fix in `sdk/surface-go/surface.go` / `ledger.go` plus regression tests; no new custody subsystem.
- Scope: proposal only. No product implementation or implementation PR was created by the Scout.

## Problem / Reproduction

Inspected main `37d41176` (including merged ServeFD rollback #838). Public APIs reproduce a stale writer with a private 0700 disposable directory:

1. Create old Surface A and call `A.Close()` (releases the side lock).
2. Reopen the same ledger as B; call `B.Kill("operator stop")`.
3. While B still owns the lock, call `A.Open(validCorrelationID)`.
4. Open correctly returns an error, but its deferred error guard overwrites B's ledger with A's stale snapshot.

Run from `sdk/surface-go`:

    go run ../../.repopt/notes/go-closed-ledger-probe.go

Observed with Go 1.27.5/linux-amd64, exit 0:

    current owns lock, after Kill: epoch=1 killed=true running=false
    closed old.Open error: already open or closed permanently
    current still owns lock, after rejected old.Open: epoch=0 killed=false running=false
    current in-memory epoch: 1

The probe uses only exported SDK methods and reads the real persisted JSON snapshot. It never rewrites ledger data or changes product source; its directory is removed on exit. This proves durable latch/epoch rollback under another live owner's lock. It does not claim a live-device bypass or automatic re-execution. A subsequent B save can restore B's state; a crash before that save leaves the stale snapshot.

## Writer Path / Existing Lock

At the inspected main:

- `surface.go:1150-1159`: Close calls abort, sets closed and closes the ledger lock.
- `surface.go:348-354`: Open installs deferred guard before rejecting permanently closed state.
- `surface.go:244-265`: guard on any error calls abort, which calls save.
- `ledger.go:153-190`: save atomically renames the snapshot without verifying lock ownership/closed state.
- `ledger.go:192-196`: close drops the lock and sets its handle nil.

The existing Flock correctly admits only B at reopen. It cannot protect against A because A's save path no longer holds or checks that lock. Reuse the current lifecycle and lock ownership, not a new exclusion/drain protocol. Other guard-bearing APIs should be audited as part of this same fix; Open alone is the minimal reproduction.

## Required Invariant / Suggested Mechanism

Required invariant: once Close releases a Surface's ledger, that instance must never write the ledger again, invoke native Stop again through an error-cleanup path, or interfere with a reopened owner. Existing pre-Close failure cleanup and fail-closed persistence semantics must remain intact.

Suggested mechanism: skip error-abort cleanup for permanently closed Surfaces, and reject save attempts without the still-owned ledger handle. Keep Close's final abort/save before lock release. Avoid changing frozen wire/security/ABI contracts.

## Acceptance Criteria

- [ ] Regression uses private disposable directory and two real Surface instances as above; rejected `A.Open` preserves B's exact ledger bytes, epoch and killed latch while B owns the lock.
- [ ] Post-Close error paths do not call Stop again; Close remains idempotent and pre-Close errors still stop and persist correctly.
- [ ] Exercise other public error-guard entry points after Close, without altering active grants or introducing new locking machinery.
- [ ] `cd sdk/surface-go && go test ./...` passes, including existing kill/restart, duplicate-action, grant and deadline tests.

Scout baseline: named `go test ./...` passed on unmodified product source: surface 16.479s, cmd/conformance 0.019s, codec 0.006s, types 0.076s. The baseline has no test for this stale-handle sequence; the separate probe demonstrates it.

## Deduplication / Non-Goals

Searched all `docs/ideas/` and `docs/specs/` without status filtering, including passed/rejected/weak-evidence records, for Go SDK and post-Close/ledger terms; no matching candidate. Also checked Go-related open and merged PRs and all-state issue searches. Live lane read via `repopt loops --view coglet --json` identified existing Go owners: schema depth `t_4baf19a561ca4d33` (#842), ServeFD rollback `t_0d217b9973a84eca` (#838, merged), decision helpers `t_be8d12ac82ad486e` (#827), and this scout. No overlapping lifecycle owner appeared in that lane view.

Do not touch decision helpers, `codec/schema.go`, `transport_linux.go`, `transport_setup_linux_test.go`, generated schemas, manifests, CI workflows, or specs. No broader SDK redesign, live device testing, new security subsystem, or implementation authority is requested by this proposal.
