---
status: passed
critic_verdict: pass
requires_human_choice: false
subsystems: [spec_docs]
priority: medium
source: eshear/development-of-exceptions (9865ecb)
created: 2026-12-08
routed_at: "2026-12-08T05:55:27+00:00"
---

# Git-Tracked Cell Mail for Durable Cross-Repo Handoffs in Coglet

- **Reference implementation:** `eshear/development-of-exceptions` commit `9865ecb` (`stdlib/README.md`, `stdlib/cell_mail.py`, `mail/PROTOCOL.md`, `.agents/skills/cell-mail/SKILL.md`)
- **Target surface:** `mail/{inbox,outbox}/`, `tools/` or `scripts/` stdlib helper, `crates/coglet-hub/src/session_inbox.rs` (optional bridge)

## Problem / Motivation

Coglet coordinates continuously with sibling repositories — `babybear` (pod/desktop consumers), `daveey-hermes` / `hermes-control-plane` (orchestration and worker fleet), `repoptimizer` (continuous repo-loop automation), and research/spec repositories. Today, cross-repo work transfers rely on ad-hoc chat prompts, ephemeral GitHub issue comments, or agents reaching directly across sibling repository checkouts on disk. That creates three recurring failure modes:

1. **Cross-repo boundary violations:** Agents mutating sibling working trees bypass branch protection, dirty live checkouts, and break reproducibility when repos live on different hosts or cloud workers.
2. **Lost handoff provenance:** Ephemeral chat messages or untracked scratch notes disappear across session rotations, leaving no git-auditable record of *who* requested a schema change, *which* commit delivered it, or *what* disposition closed the loop.
3. **Heavyweight coupling:** Requiring a live HTTP broker or shared database just to hand off a spec, contract update, or bugfix request between two repos fails whenever one side is offline, air-gapped, or running in a detached CI/worktree sandbox.

## Reference Architecture (`stdlib/cell_mail.py`, `9865ecb`)

The Continuation Theory `stdlib` mailroom (`9865ecb`) solves cross-repo coordination with zero external dependencies and strict cell isolation:

- **Outbox-only cell isolation:** Every repository owns only its own `mail/inbox/` and `mail/outbox/` directories. Agents inside a repo **never** write into another repository's working tree; they enqueue outbound JSON envelopes into their own `mail/outbox/` and read inbound envelopes from their own `mail/inbox/`.
- **Zero-dependency CLI (`stdlib/cell_mail.py`):** Pure Python stdlib (`argparse`, `json`, `pathlib`, `uuid`, `datetime`, `subprocess`) implementing four subcommands:
  - `enqueue`: Writes a deterministic, canonical JSON envelope into `mail/outbox/<id>.json` with `--from`, `--to`, `--kind`, `--title`, `--body` / `--body-file`, `--thread-id`, `--verdict`, `--pointers-json`, `--upstream-branch`.
  - `inbox [--unread]`: Lists inbound envelopes in `mail/inbox/` sorted newest-first.
  - `outbox`: Lists queued outbound envelopes in `mail/outbox/`.
  - `mark-read <key> [--disposition <state>] [--note <text>]`: Marks an inbound envelope read by `id` or `thread_id`, recording `disposition`, `disposition_note`, and `updated_at` in git-tracked history.
- **Typed Envelope Contract (`mail/PROTOCOL.md`):** Six structured kinds cover all cross-repo traffic:
  - `handoff`: Cross-repo work transfer (e.g., spec -> implementation, upstream stdlib/schema change).
  - `request`: Concrete change request, bugfix, or approval ask.
  - `offer`: Capability, schema, or library update offered across a repo boundary.
  - `reply`: Structured response, acceptance/decline `verdict`, or completion pointer on an existing `thread_id`.
  - `suggestion` / `query`: Non-blocking idea share, operational warning, or structured state query expecting a `reply`.
- **Decoupled shipping daemon:** A separate shipping/routing pass (e.g., Sweeper / `repopt` / Hermes hub sync) reads `mail/outbox/` from each repo, routes envelopes to target repos' `mail/inbox/`, and commits delivery via normal Git PRs/pushes.

## Proposed Coglet Design

### 1. Repository-Local `mail/{inbox,outbox}/` Layout

Add git-tracked `mail/inbox/.gitkeep`, `mail/outbox/.gitkeep`, and `mail/PROTOCOL.md` to `softmax-universe/coglet`, paired with a zero-dependency `scripts/cell_mail.py` adapted from `stdlib/cell_mail.py` (`9865ecb`).

Canonical Softmax cell endpoints:
- `coglet` — Coglet runtime, Wasm engine, hub kernel, and protocol crates.
- `babybear` — BabyBear pods, desktop/iOS apps, and merge-train infrastructure.
- `hermes` — Hermes agent, gateway, and Aurora Control Plane (`daveey-hermes`, `daveey-hermes-control-plane`).
- `repopt` — Repoptimizer v2 loop specs, lenses, and cross-repo governance.
- `auto` — Unclassified outbound envelope routed by the hub shipping pass.

### 2. Envelope Schema & Git-Tracked Auditability

Each file `mail/{inbox,outbox}/msg-<UTC>-<short_hex>.json` is deterministic (`sort_keys=True`, 2-space indent, trailing newline) so Git diffs remain clean and merge-friendly:

```json
{
  "id": "msg-20261208T021500Z-a1b2c3",
  "thread_id": "thr-coglet-proto-v2",
  "from": "coglet",
  "to": "babybear",
  "kind": "offer",
  "title": "Offer coglet-proto v2 lease-fence schema",
  "body": "Summary of schema changes, migration notes, and verification commands.",
  "pointers": [
    {"repo": "softmax-universe/coglet", "commit": "<sha>", "path": "crates/coglet-proto/"}
  ],
  "upstream_branch": "",
  "verdict": "",
  "is_unread": true,
  "disposition": "",
  "disposition_note": "",
  "author_name": "...",
  "created_at": "2026-12-08T02:15:00Z",
  "updated_at": "2026-12-08T02:15:00Z"
}
```

### 3. Integration with `coglet-hub` & `repopt` Loops

- **Agent boundary rule:** Coglet worker sessions and `repopt` scouts/builders never mutate sibling repos directly; cross-repo dependencies (e.g., a `coglet-proto` wire change needed by `babybear` pods) are emitted as `offer` or `handoff` envelopes in `mail/outbox/` inside the same PR that lands the Coglet change.
- **Inbound triage:** `repopt` scouts check `scripts/cell_mail.py inbox --unread` at intake time, turning actionable `handoff` / `request` / `offer` envelopes into scoped `docs/ideas/` proposals or tracking cards, and calling `mark-read <id> --disposition accepted|deferred|rejected --note "<commit/PR>"` once landed.
- **Optional `session_inbox.rs` projection:** `crates/coglet-hub/src/session_inbox.rs` can optionally surface unread `mail/inbox/*.json` summaries read-only in operator views without making the mailbox depend on `coglet-hub` being online.

## Acceptance Criteria

- [ ] `mail/inbox/`, `mail/outbox/`, `mail/PROTOCOL.md`, and zero-dependency `scripts/cell_mail.py` are committed and tested with stdlib `unittest` (`enqueue`, `inbox --unread`, `outbox`, `mark-read`, deterministic JSON formatting).
- [ ] Envelope validation enforces canonical endpoint names, required `kind` (`handoff`, `request`, `offer`, `reply`, `suggestion`, `query`), and `thread_id` continuity on `reply`.
- [ ] Documented shipping contract specifies how a hub/sweeper router moves envelopes from `source/mail/outbox/` to `target/mail/inbox/` idempotently by envelope `id` without duplicate delivery.
- [ ] At least one end-to-end cross-repo handoff (`coglet` <-> `babybear` or `hermes`) is exercised via `enqueue` -> delivery -> `mark-read --disposition accepted`.

## Decision & Outcome

Cold Critic at Coglet `227167e86fd3d4ab6f85b05d766aa36d6ac81693`: **pass for now**, preserving the offline-handoff use case for reconsideration. Do not create a second dispatch/control plane or mutate sibling repositories.

- This repository already defines proposal intake, issue pairing, approval, task handoffs and dead-end preservation in `OPTIMIZE.md` sections 2-4; `.repopt/repo-loop.yaml` names the standing manager, GitHub issue intake and Aurora approval surface. Those durable issue/card/PR records are not equivalent to ephemeral chat. The candidate supplies no named handoff that these existing surfaces lost or could not represent.
- The proposed sender-local CLI does not by itself implement the shipping daemon, offline delivery, recipient authorization, acknowledgments or replay/conflict semantics. The acceptance criterion requires real cross-repo delivery, so a small enqueue helper cannot honestly count as the full feature. Canonical endpoint names and a new per-message Git delivery pipeline would require coordination with recipients not established here.
- Git-tracked message bodies create a new retention/disclosure surface. This proposal does not specify secret/payload admission or which actor may authorize writes to each destination. Outbox-only isolation is valuable, but does not authorize an agent or a shipper to push into another repository.

Required invariant: work remains within the owning repository; a cross-repo handoff must retain source revision, destination, decision and completion provenance without granting cross-tree write authority. This invariant does not require Git mail, a daemon or a live shared database.

Suggested mechanism for reconsideration: link one concrete failed/offline handoff and the existing issue/card mechanism's limitation; then define a recipient-owned, idempotent read-only import or another minimal transport, explicit destination authorization, acknowledgment and payload/redaction rules. Prove duplicate delivery and untrusted-envelope refusal using isolated fixture repositories before proposing live delivery. If existing durable issue/PR/card links suffice, use those instead.

Calibration: current `repopt base-rates` has 35 repo samples but no matched examples for this transport. The one-slice fallback is p50 18.3m/p90 795.9m with only zero recorded dollar values (unknown cost). Do not treat a CLI-only slice as an estimate for end-to-end cross-repo delivery or discount the fallback to obtain automatic approval.
