# coglet-seat

Runs Coglets as the players of an in-process game. Each player is a `Seat`: one
package, one seed and one private `/data`. The game calls `step` with the events
of a tick and gets back the actions the Coglet staged.

A step follows the Coglet ABI: a fresh instance, the same imports and the same
result codes, and either all of its effects or none. What differs from
`coglet-runtime` is what happens around the step.

| | `coglet-runtime` | `coglet-seat` |
| --- | --- | --- |
| Engine | WAMR | Wasmtime |
| `/data` | durable, journalled | in memory, gone with the seat |
| Actions | dispatched and awaited | returned to the game |
| `llm` requests | sent | returned to the game, which may answer with an event |
| `timer` | supported | denied (code 2), the game's events are the clock |
| `/logs` | kept as files | returned after each step, empty at the start of the next |

Any number of packages can be loaded. Seats share compiled code when package and
limits are equal, and nothing else, so different seats can step on different
threads at once. `step_all` does that for the seats of one tick.

## Limits

The game sets one `Config` for all its Coglets. `compute` is Wasmtime fuel and is
the limit that decides: it stops a guest at the same instruction every time. Import
calls are charged for what they do: 5,000 units each, 100 for each byte of a record
passed to the host, and 8 for each byte of a file that a write copies. A write
copies the whole file.
`wall_time_us` only protects the game from a step that is slow in some other way.
Set it well above the time ordinary steps take. A manifest can lower the memory limit
but cannot raise any limit, and its compute budget is ignored because it counts
WAMR instructions.

Compute does not bound time well. Loads that miss every cache take a hundred times
as long as additions that cost as much, so 12 million units can be 1 ms or over
100 ms. `Seat::time_used` is the processor time of the latest step. A game that must
keep pace should give each seat an allowance of it over many steps. It varies between
runs, so a game that replays matches must record what it decided from it.

Compiling cannot be interrupted, so `Package::load` refuses code that would take
long: more than about 150 million units, counted from the size and locals of its
functions, loops nested more than 50 deep, or function types of more than 32
parameters or more than one result. The worst modules found under those limits
took 7 seconds and 1 GB, but this is an estimate and not a bound. Load packages
before the game starts. If they come from strangers, first load each one in a
separate process with its own time and memory limits, and refuse those that
fail.

A step that traps or exceeds a limit changes nothing, and the seat continues with
the next step.

## From other languages

Build the shared library and use `include/coglet_seat.h`:

```sh
cargo build --release -p coglet-seat --lib
```

Python has a binding and a host loop for model requests and actions in the
[Python SDK](../../sdk/surface-python/README.md#seats-coglets-as-players). To
answer model requests with budgets and recordings, see
[`coglet-llm`](../coglet-llm/README.md#hosts-in-other-languages).

## Guests

To wait for something to happen, a guest stages an action that the game offers
for that, and the game answers it only when there is something new. The action's
`deadline`, on the game's clock, is the longest the guest wants to wait, so set it
well beyond that of an ordinary action. The Python host loop does the holding
with
[`Until`](../../sdk/surface-python/README.md#waiting-for-a-change).

Rust guests that run many times a second should use `#[coglet(raw)]` and
`coglet_guest_rust::cbor`, which read events in place.

## Packaging

`Package::load` takes the `step.wasm` and `manifest.json` of a package. Write
one with `coglet-package`, which builds without the runtime, WAMR or Wasmtime:

```sh
cargo run --release --locked -p coglet-package -- \
  --wasm guest.wasm --manifest manifest.json \
  --source-tree "$SOURCE_TREE" --recipe build-recipe.txt \
  --policy sandbox-policy.txt --output package
```

The flags and the output are those of
[`coglet build`](../../README.md#build--run--replay): NaN results are
canonicalized and `provenance.cbor` records the inputs. It checks the ABI,
imports and memory maximum that all engines require, but does not load the module
in one. `coglet build` also loads it in WAMR. `Package::load` remains the check
for a seat.

A Rust build tool can call `coglet_package::build` with `coglet_package::admit`
instead.
