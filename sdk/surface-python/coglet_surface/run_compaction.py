"""Opt-in whole-run retention for caller-owned batch metadata; no transcript I/O.

Import directly from ``coglet_surface.run_compaction``. The returned index only
selects a suffix: this module never deletes, rewrites or summarizes anything.
"""

from collections.abc import Sequence
from dataclasses import dataclass
import sys
import unicodedata

MAX_BATCHES = 8192
MAX_ID_BYTES = 128
U32_MAX = (1 << 32) - 1
U64_MAX = (1 << 64) - 1
USIZE_MAX = sys.maxsize * 2 + 1


@dataclass(frozen=True)
class Batch:
    """One caller-owned batch's metadata, not its text or execution authority.

    ``seq`` is an opaque u64, not an ordering constraint. Input order determines
    recency; all batches belonging to one run must be contiguous.
    """

    run_id: str
    seq: int
    cost: int


def _uint(value: int, maximum: int, name: str, minimum: int = 0) -> None:
    # bool is not a Rust unsigned integer, even though Python makes it an int.
    if type(value) is not int:
        raise TypeError(f"{name} must be an integer")
    if not minimum <= value <= maximum:
        raise ValueError(f"{name} must be in {minimum}..{maximum}")


def _run_id(value: str) -> None:
    if not isinstance(value, str):
        raise TypeError("run_id must be a string")
    try:
        size = len(value.encode("utf-8"))
    except UnicodeEncodeError as exc:
        raise ValueError("run_id must be valid UTF-8") from exc
    # Rust char::is_control is Unicode General_Category=Cc (not Cf).
    if not 1 <= size <= MAX_ID_BYTES or any(
        unicodedata.category(char) == "Cc" for char in value
    ):
        raise ValueError("run_id must be 1..128 UTF-8 bytes without controls")


def select_cut(batches: Sequence[Batch], runs_kept: int, budget: int) -> int:
    """Return the first retained batch index, matching Rust diary::select_cut.

    Keep a contiguous suffix of at most ``runs_kept`` whole runs within ``budget``
    total cost, always retaining the newest run even if oversized. Do not skip
    an expensive older run to fit an even older one. Empty input returns zero.

    Validate the entire input, including the discarded prefix: at most 8192
    Batch values, bounded UTF-8 IDs, u64 seq/budget, u32 cost and positive native
    usize runs_kept. Interleaved IDs are rejected. Invalid types raise TypeError;
    invalid values raise ValueError. No caller inputs are modified or retained.
    """
    _uint(runs_kept, USIZE_MAX, "runs_kept", 1)
    _uint(budget, U64_MAX, "budget")
    if not isinstance(batches, Sequence) or isinstance(batches, (str, bytes)):
        raise TypeError("batches must be a sequence of Batch values")
    if len(batches) > MAX_BATCHES:
        raise ValueError("too many batches")
    starts: list[int] = []
    costs: list[int] = []
    seen: set[str] = set()
    previous: str | None = None
    for index, batch in enumerate(batches):
        if index >= MAX_BATCHES:
            raise ValueError("too many batches")
        if not isinstance(batch, Batch):
            raise TypeError("batches must contain Batch values")
        _run_id(batch.run_id)
        _uint(batch.seq, U64_MAX, "seq")
        _uint(batch.cost, U32_MAX, "cost")
        if batch.run_id != previous:
            if batch.run_id in seen:
                raise ValueError("interleaved run_id")
            seen.add(batch.run_id)
            starts.append(index)
            costs.append(0)
            previous = batch.run_id
        costs[-1] += batch.cost

    cut = 0
    kept = 0
    cost = 0
    for start, group in zip(reversed(starts), reversed(costs)):
        # At most MAX_BATCHES * U32_MAX < U64_MAX: neither group sums nor
        # accumulated cost can overflow Rust u64 under the validated bounds.
        if kept == runs_kept or (kept > 0 and cost + group > budget):
            break
        kept += 1
        cost += group
        cut = start
    return cut
