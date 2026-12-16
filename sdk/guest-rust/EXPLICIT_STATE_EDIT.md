# Offline explicit-state editor

`explicit_state_edit` constructs/reproduces the existing guest SDK's canonical
4096-byte explicit-state slot outside a running guest. It calls
`ExplicitState::from_canonical`, `set`, `remove`, `canonical` and, optionally,
`inject`; it does not implement another state format or CBOR codec.

From the repository root:

```sh
cargo run --locked -p coglet-guest-rust --example explicit_state_edit -- SLOT.cbor EDITS.jsonl [REQUEST.cbor]
```

All paths are caller-owned inputs, opened read-only. The example never opens
`/data/explicit_state.cbor`, writes a file, creates a Host/Context, dispatches a
request, or contacts a provider. It grants no runtime authority. Choose a fresh
output path if redirecting stdout: shell redirection can truncate an input before
the program starts. There is intentionally no output-path/overwrite option.

## Input and output

SLOT.cbor is exactly one canonical profile CBOR text-keyed map, including `a0`
for an empty slot. Noncanonical, oversized, non-map and non-profile data refuse;
the editor never repairs or truncates it. Integers retain the profile's full
`i64::MIN..=u64::MAX` range; floats, byte strings, tags, duplicate/non-text map
keys and indefinite encodings are not accepted. See
[the deterministic profile](../../spec/conventions.md).

EDITS.jsonl contains zero to 64 operations, one JSON object per nonblank line:

```json
{"op":"set","key":"count","value_cbor_hex":"1bffffffffffffffff"}
{"op":"set","key":"ready","value_cbor_hex":"f5"}
{"op":"remove","key":"obsolete"}
```

A set value is the hex encoding of one canonical profile CBOR value, not a JSON
number or an implicit string conversion. This preserves unsigned integers and
all profile type distinctions. Hex accepts either case; output uses lowercase.
Unknown operation fields refuse. Blank lines are ignored. Removing an absent
key succeeds. Each intermediate state must fit the slot; a later remove cannot
rescue an earlier oversized set. All edits and preview validation finish before
any stdout. Failure exits nonzero with one fixed, payload-free stderr diagnostic
(no paths, keys, values, parser text or request contents).

REQUEST.cbor, when supplied, is an explicitly supplied canonical typed
`LlmRequest` (`LlmRequest::to_cbor()` / `from_cbor()`). Preview only accepts the
SDK's supported text `prompt` or text `system` + `user` inputs. `inject` appends
the exact canonical state hex to the user/prompt text, preserving the system
UTF-8 bytes and other request fields. It is only a preview, not provider admission
or evidence of a live call.

Success emits one JSON line with `slot_cbor_hex` and, only when requested,
`preview_cbor_hex`. Decode those fields to recover the exact canonical slot and
canonical typed preview request. No lossy JSON rendering of CBOR values is used.

## Resource ceilings

- Slot reads at most 4097 bytes; accepts at most 4096.
- Edits read at most 65537 bytes; accept at most 65536, at most 64 operations.
  The complete byte bound applies before JSON parsing/string allocation; JSON's
  default recursion limit remains enabled. Keys are 1..=128 UTF-8 bytes.
- Each set value hex is at most 8192 bytes (4096 decoded bytes). The existing
  profile decoder enforces depth 64, finite lengths, canonical encoding and
  profile types before the state API validates the enclosing map depth/size.
- Request reads at most 16385 bytes; accepts at most 16384. Existing typed CBOR
  validation applies. Every request string is bounded by this input ceiling;
  injection adds at most 8192 hex characters plus fixed delimiters.
- Output is serialized into a 65536-byte capped buffer before stdout. No
  unbounded stream, operation list or recursively expanded output is allocated.

## Local reproducible fixture

This fixture generator uses only Python's standard library, with no network,
clocks, credentials or runtime. Run in a fresh caller-owned directory, not over
existing files (exclusive creation is intentional):

```sh
mkdir explicit-state-fixture
python3 - <<'PY'
from pathlib import Path
p = Path('explicit-state-fixture')
with (p / 'slot.cbor').open('xb') as f:
    f.write(bytes.fromhex('a0'))
with (p / 'edits.jsonl').open('x') as f:
    f.write('{"op":"set","key":"count","value_cbor_hex":"1bffffffffffffffff"}\n')
    f.write('{"op":"set","key":"ready","value_cbor_hex":"f5"}\n')
PY
cargo run --locked -p coglet-guest-rust --example explicit_state_edit -- explicit-state-fixture/slot.cbor explicit-state-fixture/edits.jsonl
```

Expected stdout:

```json
{"slot_cbor_hex":"a265636f756e741bffffffffffffffff657265616479f5"}
```

Verification (includes real subprocess invocations):

```sh
cargo test --locked -p coglet-guest-rust --test explicit_state_edit_cli --test explicit_state
```

Named subprocess cases: `canonical_slot_roundtrip`,
`edits_reproduce_existing_state_api`, `exact_cap_succeeds_over_cap_refuses`,
`malformed_final_edit_emits_no_partial_output`,
`preview_preserves_system_and_contains_exact_canonical_hex`, and
`inputs_remain_unchanged`. Additional cases exercise operation/read/depth bounds
and non-profile refusals. This tool covers offline slot editing/preview only,
not the broader journal-query or live persistence ideas.
