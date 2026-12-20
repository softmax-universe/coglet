# Recorded host Noul screening (opt-in)

`ScreenRecordedNoul(recorded, question, backendErr, threshold)` consumes the
existing JSON result bytes returned by `coglet_llm::decide::Journal.replay_bytes`.
It selects an exact named Noul and delegates to `ScreenNoul` with `Millionths`.
It does not accept provider float responses or change any existing default.

The host serializer is `crates/coglet-llm/src/decide.rs`, `result_json`:

```json
{"answers":{"interrupt":{"kind":"noul","noul":800000}},"usage":{"cost_microunits":0,"input_tokens":0}}
```

This is an existing host implementation format, not a new SDK wire/schema.
No request ID exists in the result. The caller must correlate the original
request with these bytes and independently check freshness, original question
kind, legality, safety and current grants before considering a downstream call.
Parsing does not authenticate that correlation, grant authority or spend money.

## Offline public example

Run the compiled external-package example (no host, credentials or inference):

```sh
cd sdk/surface-go
go test -run ExampleScreenRecordedNoul -v .
```

The example calls the public API directly with the bytes above and explicitly
branches on proceed, negative/skip and caller-owned fallback. It prints:

```text
proceed recommendation; recheck grants and legality
```

Raw P(true) is compared inclusively: `800000 >= 800000` proceeds, while `100000`
with that threshold is negative/skip, NOT a confident-false proceed. Uncertain,
malformed and backend-error outcomes leave fallback to the caller. Even a
proceed result executes nothing. Invalid thresholds take precedence over backend
errors, which take precedence over parsing, exactly as in `ScreenNoul`.

## Refusal and bounds

The decoder caps input at 1 MiB, 32 answers, 67 objects, depth 4 and 255 fields
per object. Decoded strings are capped at 1024 UTF-8 bytes; question names at
256 bytes. It checks UTF-8 and surrogate pairing, then reads JSON tokens with
`UseNumber`, detecting duplicate decoded field names (including escaped aliases)
before insertion. No conversion through floating point occurs: usage retains
u64 precision and probabilities are integers in 0..1,000,000. Booleans, floats,
exponents, strings-as-numbers, nulls, nonfinite values and overflow refuse.

Root/usage/answer fields are closed and required; trailing data, absent selected
questions, wrong selected kinds, backend errors and malformed siblings refuse.
Mixed host Noul/Choice/Score recordings are supported. Sibling distributions
must be bounded and sum exactly to one million; they are not validated against
an original request or used to route any candidate. There is no partial selected
answer exposed on refusal. Inputs are neither changed nor retained; callers
must not mutate them concurrently. No I/O, callbacks, model calls, retries,
effects, time or randomness occur.

Acceptance:

```sh
cd sdk/surface-go
go test -run RecordedNoul -v .
go test ./...
```

This slice does not close the broader typed-decisions idea #349.
