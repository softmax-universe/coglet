# Coglet types

What each type is and how the pieces fit: the crate documentation in
[`src/lib.rs`](src/lib.rs). [`coglets/group`](../../coglets/group) and
[`coglets/optimizer`](../../coglets/optimizer) are the two composites as coglets.

## Shared user inbox

Declare `{"contract":"inbox","version":1}` to speak the versioned
[user-inbox contract](../../spec/user-inbox.md). `contract::Inbox` carries
`inbox.ask` / `inbox.answer`; `InboxQuery` covers put/get/list/remove and live
get/set rules. `inbox::conformance::check` is reusable against an implementation's
normal dispatcher. Empty rules retain default behavior; existing leaf contracts
are unchanged. This is an SDK API, not a deployed inbox service.

## Build a package

From the workspace root, with the `wasm32-wasip1` target installed. Set `name` to
`group` or `optimizer`:

```sh
cargo build --locked -p coglet-cli
name=group
export CARGO_TARGET_DIR=target/guests
export CARGO_PROFILE_RELEASE_OPT_LEVEL=s CARGO_PROFILE_RELEASE_LTO=true
export CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 CARGO_PROFILE_RELEASE_STRIP=true
target/debug/coglet build --cargo-manifest coglets/$name/Cargo.toml \
  --target wasm32-wasip1 \
  --wasm $CARGO_TARGET_DIR/wasm32-wasip1/release/coglet_$name.wasm \
  --manifest coglets/$name/manifest.json \
  --source-tree "$SOURCE_TREE" --recipe build-recipe.txt \
  --policy sandbox-policy.txt --output $name-package
```

The profile settings matter: an engine takes a module of at most a quarter of its
runtime bytes, 2 MiB on Cogora, and a plain release build is
larger. `coglet build` itself accepts up to 4 MiB, so it does not catch this.

`$name-package` then holds `step.wasm`, ready for a host, and `manifest.json`.
The [workspace README](../../README.md) explains `--source-tree`, `--recipe` and
`--policy`. A host that names the coglet itself replaces the manifest's `id`.

## Keep a large state in several files

[`run`](src/step.rs) rewrites the whole state in `/data/state.json` on every wake. A coglet
with many jobs can implement `Split` and call `run_split` instead:

```rust
impl Split for Desk {
    /// Stays in the state file, so it names the files and no more.
    type Index = BTreeSet<u64>;
    fn splits(&self) -> bool {
        self.config.split
    }
    fn save(&self, state: &State, files: &mut Files) -> Result<BTreeSet<u64>, HostError> {
        for (id, job) in &state.jobs {
            let bytes = serde_json::to_vec(job).map_err(|e| HostError::Encoding(e.to_string()))?;
            files.put(&format!("jobs/{id}.json"), &bytes)?; // Skips a job that did not change.
        }
        Ok(state.jobs.keys().copied().collect())
    }
    // `load` reads the files the index names, and fails if one is missing.
}
```

- The files live under `/data/state/` and commit together with the state file and the
  effects. A wake that fails leaves all of them as they were.
- A state saved whole is read as it is, and the first save that splits writes all of it.
  That wake writes as much as one wake did before.
- Remove the files of what is gone with `files.remove`. Nothing lists the files on disk,
  but at the start of `save`, `files.names()` lists those `load` read. Files left over
  from while `splits` was off are not among them.
- Every wake still reads all that `load` reads. Only writing gets smaller.
- The state file also holds what is on its way out, such as messages that wait to be sent
  again. Its size follows those and the index, not the files.
- Code that uses `run` cannot read a split state: every wake of it fails and changes
  nothing. Code built before `Split` existed does the same, unless `State` is an
  `Option`: then it starts empty.
- So roll out code that calls `run_split` with `splits` off first, and only then turn
  `splits` on. To go back, turn it off again: that code reads a split state and saves it
  whole on its next wake. Go no further back until every coglet has had that wake.

## Show how it is doing

A coglet that implements `Coglet::panel` decides what its details show:

```rust
fn panel(&self, state: &State, _now: u64) -> Option<Panel> {
    let open = state.jobs.len();
    let level = if open > 80 { Level::Warn } else { Level::Ok };
    Some(Panel::new()
        .metrics("Jobs", [Metric::new("open", open).label("Open").max(100.0).level(level)])
        .facts("Set to", [("Lane", self.config.lane.as_str())]))
}
```

It is asked after every wake, and the answer is committed with the state as
`/data/panel.json`. A guest without this crate can write that file itself. Everybody
who may read the coglet sees the panel, so keep secrets out of it. The builders are
in [`src/panel.rs`](src/panel.rs).

A `Group` and an `Optimizer` have a panel already: members and guarded
coglets up, open requests, failures of the last hour, a table of all they look after with
names and paths, and the trial that runs. In the table a member that was replaced starts
again with no failures. The panel says that something failed and not why, since a reason
may quote a request. It is as old as the last wake, in a quiet group up to
`idle_heartbeat_us`.

## Say what it expects, and learn from the surprise

A coglet that guesses, such as what a job will cost or how somebody will answer,
writes the guess down before it can know, as a `Forecast` with a chance for every
outcome:

```rust
let expects = Forecast::new("answers@3", "ask 17", cx.now, weights)?;
// later, once it is known:
let bits = state.tally.settle(&expects, "yes");
```

`bits` is the surprise: near 0 for what was certain, 1 for a coin toss, and nothing if the
forecast didn't have that outcome, which counts in `Tally::missed`. `Tally::skill` says
whether the coglet knows more than somebody who only counts the outcomes, and
`Tally::drift` whether it is surprised more than it should be. Use surprise to decide
where to look. Don't pay anybody for it, see [`src/forecast.rs`](src/forecast.rs).

## Raise what a coglet cannot deal with

A coglet that gets stuck does not ask a person. It sends `exception.raised` to its
supervisor, the coglet that manages it, keeps the job open and goes on when
`exception.handled` comes. The bodies are `Raised` and `Handling` in
[`src/contract.rs`](src/contract.rs).

- Repeat it with the same `id` until the answer comes, and send `exception.withdrawn`
  if the cause is gone. Closing the job ends its exceptions, too. An `id` stands for one
  question: take a new one for the next, also for another job.
- A Group asks its policy (`Policy::handle`) about each exception a member raises about a job,
  and answers now or later, or raises it further. `Simple` answers `retry` after the
  pauses in `retries_us`, such as `{"outage": [300000000, 900000000]}` for two tries
  after 5 and 15 minutes. Tries that a member got count for each job and kind. With a `retry_at` it waits at
  least until then, but raises one that is more than a day away. `permission` and `access`
  always go up. Without `retries_us` everything does.
- What the policy does not answer goes to `raise_to`,
  with the job under the name its own caller gave it, and that caller in `caller`
  unless the job came from `raise_to`. It repeats that about every ten minutes, so whoever
  gets it may forget one that has not come for an hour.
  Before a new question's first send, Group saves the supervisor's host-attested
  incarnation ID and the authorized route. It uses existing member/guard evidence
  when available, otherwise the existing `health.ping`/`health.pong` contract at
  `raise_to`; peers using `step::run` already answer it. A peer that does not answer
  health probes leaves the question pending, not sent without a binding. Answers
  correlate by the saved ID even after a move, not by path coincidence. Member
  admission likewise uses persisted host-attested IDs and follows their new paths.
  The additive saved `binding` defaults to absent; old `sent` tuples are unchanged.
  Previously sent records without that historical binding stay pending and log
  `legacy_binding_missing`, including after replay. There is no caller-supplied
  identity migration API. Older code can read the state, but rewriting it with
  that version loses the additive binding; upgrading again safely leaves those
  questions pending rather than inventing their earlier identity.
- A Group also raises a member that it gave up and a guarded coglet that it cannot
  bring back. `retry` has it try again, `give_up` leaves that coglet alone until it gets
  other code or somebody starts it.
- A Group whose members go back to older code is well and raises nothing. It tells
  `reports_to`, whoever chose that code, with `group.not_kept`, and says so again when it
  gets another `group.json` with the same code. It says nothing if another member has
  proved that code. An optimizer above it takes that as a failure of the code it gave the
  group and goes back, step by step past all code with that fault, at most to the oldest of
  the eight it remembers.
- A job whose member waits for an answer takes no place of that member and does not run
  out of time. If another member takes the job over and asks the very same, it gets the
  answer to the first question, and to nothing else.
- An error as the result means that nobody decided, such as `unavailable` if there is
  no `raise_to`. Then the job has to end by itself, or ask again later.

## Files next to the Wasm

A composite reads these under `/code/`:

- `contract.json`: the type it speaks, such as `{"contract": "worker", "version": 1}`.
- `group.json` or `optimizer.json`: its settings, described in
  [`src/group.rs`](src/group.rs) and [`src/optimizer.rs`](src/optimizer.rs).

The runtime tests run these coglets under `coglets/group/manifest.json` and the
engine limits Cogora uses.
