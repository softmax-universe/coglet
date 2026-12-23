# Skills Coglet

A coglet that stores, finds and maintains skills. It keeps no heap state and uses no database:
everything is canonical compact JSON in a path-addressed tree, so a host can keep the tree in
Git/CAOS, fork it with the coglet, and merge it.

## Crates

| Path | Package | Role |
|---|---|---|
| `sdk/skills` | `coglet-skills` | Model, engine, URI commands and the `SkillsCoglet` actor over a `SkillStore` |
| `coglets/skills/host` | `coglet-skills-host` | `CaosTreeStore`, `SnapshotSkillsView`, `prepare_factory_admit` |
| `coglets/skills` | `coglet-skills-guest` | ABI 1.0 `wasm32-wasip1` guest |

`scripts/check_structure.py` treats `coglet-skills` as guest code: it cannot reach `coglet-hub`
or `coglet-llm`.

## Storage layout

Paths are relative to the tree root (`/data/` inside the guest).

| Path | Content | Limit |
|---|---|---|
| `skills/<category>/<name>[/<sub>].json` | Skill record | 16 KiB |
| `local/<canonical>.json` | Local override, shadows the base record while live | 16 KiB |
| `stats/<path>.json` | Counters and health of one record | 1 KiB |
| `aliases/redirects.json` | Renames, path-compressed | 16 KiB |
| `packs/<pack_id>.json` | Skills installed by a pack | 256 KiB |
| `index/summary.json` | Tier 0 counts, at most 16 category names | 1 KiB |
| `index/categories.json` | Category list | 4 KiB |
| `index/categories/<cat>[.NNN].json` | Tier 1 catalog shards | 48 KiB each |
| `index/dep_graph.json` | Effective dependencies | 64 KiB |
| `index/telemetry.json` | Buffered hits, reads, misses, co-usage | 32 KiB |
| `index/meta.json` | Corpus revision, maintenance timer, reported proposals | 16 KiB |

After a Git merge or manual edit, `CaosTreeStore::rebuild_index` rederives the summary, category
and dependency indexes from the records.

Script source is not in the tree. `prepare_factory_admit` writes it to a content-addressed blob
and the record carries `code_sha256`.

## Reading

| Tier | Request | Returns |
|---|---|---|
| 0 | `Summary` | Counts per category |
| 1 | `Search` | Catalog entries, without `params_schema` |
| 2 | `Read` | The whole record and its stats |

A request to the coglet buffers telemetry in the tree. A local host can instead query
`SnapshotSkillsView` over a snapshot or directory, which writes nothing and returns a delta to
flush later with `RecordQueryBatch`.

## Health and maintenance

`RecordOutcome` moves a skill from `Healthy` to `Degraded` after 3 consecutive failures and to
`Quarantined` after 6, raising `skill_degraded` or `skill_quarantined` and emitting
`RepairSuggested`. Three consecutive successes recover one level. Quarantined skills are left out
of search and cannot be read.

A maintenance tick flushes buffered counters into `stats/` and emits `GapDetected` and
`ConsolidationProposed` (category bloat, duplicate overlap, co-used skills). Inside a
`CogletGroup` the tick arrives as `SkillsIn::MaintenanceTick`, because `SelfOptimizing` forwards
messages only.

## Hosting and cohorts

Under `ManagedCell`, the tree is the cell's `/data`, seeded with `ManagedCell::with_data`. An
`ActorException` discards the step's writes. Each step reports its net writes as
`SkillsOut::TreeDelta`; the host passes outputs to `CaosTreeStore::apply_opt_output`, which
applies `CohortTag::Lkg` deltas and ignores `CohortTag::Canary` ones. A canary forks the cell and
its `/data`, so neither the live cell nor the live tree sees its writes.

The Wasm guest takes commands from `/data/inbox.jsonl`, keeps its position in
`/data/skills-cursor.json`, writes `/data/skills-replies.json`, and layers `/data` over the
optional read-only `/code/skills-base/`.

## Limits of the current design

- While a group is in probation, `SelfOptimizing` tags its outputs `Lkg`, so those writes reach
  the live tree. A rollback does not revert them; the host must restore the tree from its history.
- Seeding happens when the cell is built. A tree edited afterwards is not reloaded into a running
  cell: `NotifyCorpusUpdated` only records the new revision.

## Qualification

```sh
cargo test --locked -p coglet-skills -p coglet-skills-host
coglets/skills/check.sh
```

`coglets/skills/host/tests/e2e_self_optimizing.rs` covers the hosted path from a CAOS tree to
canary isolation. `check.sh` qualifies the Wasm module, then checks byte parity on WAMR and
Wasmtime and against `SnapshotSkillsView`.
