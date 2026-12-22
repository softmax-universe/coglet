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
the limit that decides: it stops a guest at the same instruction every time. Each
import call costs 5,000 units.
`wall_time_us` only protects the game from a step that is slow in some other way.
Set it well above the time `compute` allows. A manifest can lower the memory limit
but cannot raise any limit, and its compute budget is ignored because it counts
WAMR instructions.

A step that traps or exceeds a limit changes nothing, and the seat continues with
the next step.

## From other languages

Build the shared library and use `include/coglet_seat.h`:

```sh
cargo build --release -p coglet-seat --lib
```

## Guests

Rust guests that run many times a second should use `#[coglet(raw)]` and
`coglet_guest_rust::cbor`, which read events in place.
