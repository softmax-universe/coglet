# Caller-owned think hygiene

This opt-in offline helper implements only the slow-path hygiene portion of
[Arc plan programs](../../docs/ideas/arc-plan-programs.md). It does not complete
that proposal, parse plans, call providers, dispatch tools, grant authority, or
change any wire protocol. Import `coglet_surface.think_hygiene` directly.

## Caller contract

Create `Think(work_budget)` once for a genuinely new think. Retain it across all
model, tool, and repair turns. Use `charge_thinking(units)` for caller-supplied
work. Budget units are deterministic accounting units, not measured tokens,
time, or spend. No operation refunds work or resets history. Only explicitly
constructing a new `Think` starts a new budget, history, and reply-stop state.
Do not create a new think merely to retry a refusal.

Call `admit_tool(name, args)` BEFORE executing the tool. Admission reserves that
canonical call even if downstream dispatch raises or returns an unknown outcome.
A duplicate raises `Refused` with `reason == "duplicate_tool"`; never dispatch a
refused call. Other reasons are `invalid_call`, `limit`, `budget`, and `stopped`.
Every refusal leaves used work, history, and stop state unchanged. Public state
properties are read-only; this ordinary Python helper is not an adversarial
security boundary. Serialize use and do not mutate inputs concurrently.

`recall(results)` accepts a finite list/tuple, charges once per item plus one,
and returns a frozen `Recall` wrapper. Empty recall has `found_nothing == True`
and `message == "Recall found nothing."`; forward that explicit message rather
than silently omitting recall. Result objects remain caller-owned.

For streaming replies, accumulate the ENTIRE text and call `check_reply` on
that text, not just the last chunk. Keep all chunks private until the final
check succeeds. Three contiguous exact runs of 1..32 UTF-8 bytes anywhere yield
`ReplyDecision.STOP`. Stop is a successful terminal decision that consumes scan
work and latches: all subsequent operations refuse with `stopped`. Discard the
reply on STOP or refusal. A long repeated paragraph alone is not a short run.
Nothing truncates, normalizes, or automatically publishes replies.

## JSON and numeric profile

Arguments accept only exact built-in `None`, `bool`, `str`, `int`, `list`, and
`dict` with string keys. Subclasses, tuples, arbitrary objects, surrogate strings,
and non-string keys refuse. Objects sort recursively by string key; array order,
Unicode spelling, string bytes, booleans, nulls, and integers remain distinct.
The key is compact UTF-8 JSON `[tool_name, arguments]`, not concatenated fields.
Input mutations after admission cannot change the retained key.

Integers are exact in `[-2**63, 2**64-1]`, including values above `2**53`.
Floats are deliberately unsupported, including integral floats, signed float
zero, infinities and NaN; neither float rounding nor decimal conversion occurs.
`Decimal` is also unsupported. Integer `-0` and `0` are the same value.

Prefer `admit_tool_json(name, arguments_json)` when starting from raw JSON. It
rejects duplicate object keys at every level and all decimal/exponent numeric
tokens (including `1.0`, `1e0`, `-0.0`) before conversion. Out-of-range integers
refuse without arbitrary-precision conversion. Do not use a permissive upstream
JSON decoder to collapse ambiguous keys or round numbers: decoded inputs cannot
retain evidence already destroyed by the caller. Whitespace and escape spelling
do not distinguish otherwise identical JSON calls. Raw JSON has its own 4096-byte
input cap, even if canonical output would be smaller.

## Finite limits and work charges

- Canonical call: at most 4096 UTF-8 bytes including tuple framing and escaping;
  tool name must be nonempty. Admission costs canonical byte length plus one.
- Retained calls: at most 64 and 32768 total canonical bytes; never evicted.
- Argument traversal: at most 512 value nodes including containers, root depth
  zero and maximum depth 16. Object keys count toward bytes, not value nodes.
  Cycles refuse at the depth bound. String length is checked before encoding;
  validation and escaping allocations are bounded. Raw JSON nesting is checked
  before decoding, independently of Python's recursion limit.
- Recall: at most 512 items (no traversal of caller-owned result payloads).
- Reply: at most 4096 UTF-8 bytes, no truncation. Each check costs
  `reply_utf8_bytes * 32 * 3 + 1`, reserving the bounded scan before scanning.
- Budget and work charges: exact nonnegative built-in integers at most `2**64-1`.

## Executable caller and tests

From `sdk/surface-python`:

```sh
uv run --frozen pytest
PYTHONPATH=. uv run --frozen python examples/think_hygiene.py
```

The example gates a local dispatch sink and holds streaming output. It asserts
that a reordered duplicate has zero additional effects and the stopped reply is
withheld, printing `duplicate_effects=0 admitted_effects=1 stopped_reply_withheld=true`.
No network or provider is used. Tests cover admission before dispatch failure,
refusal atomicity, numeric precision, UTF-8 boundaries, capacities, explicit empty
recall, cross-chunk repetition, stop latching, and explicit new-think isolation.
