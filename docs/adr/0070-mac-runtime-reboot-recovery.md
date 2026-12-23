# ADR-0070: Recover the Mac app runtime after a reboot

- Status: Accepted; real-Mac reboot qualification separate
- Date: 2026-12-23
- Authors: Coglet contributors
- Related PR: #1506
- Supersedes / superseded by: amends ADR-0039 decision 5 for the Mac app helper only

## Context

Retained deadlines and the 24-hour action retention window in the
[adapter protocol](../../spec/surface-protocol.md) are instants on a runtime
clock anchored to one kernel boot. After a reboot the elapsed time is unknown.
[ADR-0039](0039-ios-process-runtime-clock.md) kept the macOS and Linux rule that
a changed boot identity refuses.

The Mac app opens the same WAL on every launch, so one reboot stops its runtime
permanently. **Restart runtime** opens that WAL the same way and refuses too.

## Decision

On supervised app startup only, holding exclusive WAL custody and before any
listener or guest runs, `softmax-runtime` handles a changed boot identity by
expiring retained authority instead of estimating downtime:

1. Compute the latest instant at which any retained state could be live: action
   deadlines, dispatch retention and guest reads, and at least 24 hours past the
   last committed time. Opening the WAL has already revoked private event leases
   and heard barriers. Timers up to 30 days out count too; a later one carries no
   authority and stays pending.
2. Append one WAL frame whose new anchor maps the new boot to that instant plus
   the time since boot. Overflow refuses. The same frame resets each surface's
   last event clock, because adapter clocks also restart with the boot. Source
   sequences stay, so an old event still cannot be replayed.
3. Run the existing retirement step. It stops retransmission of unresolved
   dispatches and keeps their intent, envelope, receipts and unknown outcome.

Managed, contained-browser and mail-routing runtimes and unresolved guest
attempts still refuse, without a write. Opening the WAL already stops ordinary
browser work for good, so it does not block recovery. iOS, the hub policy clock, `cogletd` and the library
default (`ClockMode::Device`) are unchanged. No wire, ABI or schema change.

## Alternatives

- **Wall clock (`ClockMode::WallAnchored`):** a clock set back would revive
  expired authority, as ADR-0039 says. Anchors without a wall sample also still
  refuse, so it cannot recover existing Mac state.
- **Fresh or deleted WAL:** loses the coglet's state and the evidence of
  uncertain effects. ADR-0039 forbids it.
- **Recover only on Restart runtime:** the same operation behind a click after
  every reboot.
- **Keep refusing:** the runtime stays down after each reboot.

## Consequences

Expiry safety holds: runtime time may run ahead of real time, never behind it
for any retained deadline. The costs are:

- Timers due within the jump fire at the first launch after a reboot, even if
  they were not due yet.
- A guest action with a deadline near the end of the clock range still refuses.
- An outcome the surface recorded but had not delivered stays unknown to the
  runtime. A real late receipt is still accepted.
- `retention_retired_at` after a reboot is a conservative bound, not proof that
  24 real hours passed.
- After a power loss or crash, the app's own surface ledger is also unclean. It
  still needs one **Restart runtime** click, as after any crash. That click now
  works after a reboot. A normal reboot closes the ledger and needs no click.
- The first launch of a release with this change appends to a WAL that an
  earlier reboot had blocked.

## Verification

- `reboot_expires_retained_authority_and_preserves_history`
- `reboot_horizon_covers_timers_and_refuses_unsafe_state_without_writes`
- `reboot_accepts_app_frames_with_a_restarted_adapter_clock`
- `startup_recovers_wal_from_an_earlier_boot_only_for_the_app`
- Existing `default_mode_still_refuses_reboot_and_keeps_anchor_bytes`

These simulate the boot change. They are not evidence from a rebooted Mac.

## Approval

The owner chose automatic recovery at launch on 2026-12-23, over recovery on
Restart runtime, the wall clock and continued refusal. The independent review is
recorded on PR #1506.
