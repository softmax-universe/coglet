# Coglet types

What each type is and how the pieces fit: the crate documentation in
[`src/lib.rs`](src/lib.rs). [`coglets/group`](../../coglets/group) and
[`coglets/optimizer`](../../coglets/optimizer) are the two composites as coglets.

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

## Files next to the Wasm

A composite reads these under `/code/`:

- `contract.json`: the type it speaks, such as `{"contract": "worker", "version": 1}`.
- `group.json` or `optimizer.json`: its settings, described in
  [`src/group.rs`](src/group.rs) and [`src/optimizer.rs`](src/optimizer.rs).

The runtime tests run these coglets under `coglets/group/manifest.json` and the
engine limits Cogora uses.
