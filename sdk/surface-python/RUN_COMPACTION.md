# Caller-owned whole-run retention

Opt in via a direct import; package-root exports and existing defaults are
unchanged. `select_cut` is a pure metadata selector, not a compactor. It performs
no I/O, storage, provider calls, summarization, transcript rewriting or live
integration. Caller-provided IDs, sequence numbers and costs confer no authority.
This leaf implements only the selection part of idea #328, not the broader diary
or narrator design.

```python
from coglet_surface.run_compaction import Batch, select_cut

# Oldest first. Multiple batches of the same run must be contiguous.
batches = [
    Batch(run_id="old", seq=0, cost=5),
    Batch(run_id="old", seq=1, cost=7),
    Batch(run_id="new", seq=2, cost=20),
    Batch(run_id="new", seq=3, cost=10),
]
cut = select_cut(batches, runs_kept=2, budget=25)
assert cut == 2
assert batches[cut:] == batches[2:]  # newest run stays whole despite cost 30
# The caller decides what to do with its own transcript; nothing is rewritten.
```

## Contract

- Return the first retained batch index. The retained tail is a contiguous suffix
  of whole runs, newest first, with at most `runs_kept` runs. Stop at the first
  older run whose inclusion would exceed the total cost budget; do not skip it
  and try even older runs. Equality to either limit is allowed.
- Always retain the newest run whole, even at budget zero or when oversized.
  Zero-cost older runs still cannot join an already oversized newest run.
- Empty input returns `0`, but policy arguments are still validated. `cut == 0`
  means nothing is selected for removal. Nonempty input never returns its length.
- Accept a sequence of `Batch(run_id, seq, cost)` metadata values; no text field
  is stored. Inputs are not mutated or retained. `Batch` values are frozen.
- Validate all batches, including the discarded prefix. At most 8192 batches;
  IDs are nonempty, at most 128 UTF-8 bytes, and contain no Unicode `Cc` control
  characters. Surrogates are invalid; format characters are not controls. IDs
  use exact string identity, with no normalization. A run cannot reappear after
  another run begins.
- `seq` is an opaque unsigned 64-bit value. Duplicate, descending or gapped
  sequence numbers are valid: recency comes only from input order.
- `cost` is unsigned 32-bit; `budget` is unsigned 64-bit. `runs_kept` is positive
  and fits the interpreter platform's native unsigned pointer width (Rust
  `usize`). Booleans, floats and coercible strings are not integers here.
  Invalid types raise `TypeError`; invalid domains/limits raise `ValueError`.
  Validation occurs at selection, not at `Batch` construction.
- These are the domains and retention semantics of Rust
  `sdk/memory/src/diary.rs::select_cut`. Under the validated bounds, total cost is
  at most `8192 * (2**32 - 1)`, below `u64::MAX`, so Rust's saturating addition
  and Python's exact addition agree. No sequence-order constraints are added.

## Offline verification

From the repository root:

```sh
uv run --project sdk/surface-python --locked pytest sdk/surface-python/tests/test_run_compaction.py -q
```

The parity test compiles the actual pure selector and identifier validator from
Rust's source using `rustc`, then compares deterministic boundary and randomized
cases. It requires the repository source tree and skips if `rustc` is absent;
all other Python acceptance tests run without Rust. Existing Python CI discovers
this file as part of the SDK suite, and installs Rust for the parity comparison.
