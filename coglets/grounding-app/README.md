# Grounding reference App

The App side of [ADR-0059](../../docs/adr/0059-grounding-answer-path.md) option A
as an ABI 1.0 Wasm guest. It is a reference for qualification, not a product App.

## Build and test

```sh
cargo test --locked -p coglet-runtime --features native-engine --test grounding_answer
```

The test builds the guest for `wasm32-wasip1` with a 16 MiB memory limit,
canonicalizes its float operators, and runs the answer scenarios against it and
against a native App.

## Install contract

- [`manifest.json`](manifest.json), with the
  [`grounding` catalog](../face/catalogs/grounding.catalog.v1.json) pinned by the
  runtime, and grants for `grounding.answer` (the surface) and `grounding.report`.
- `/data/slot.json` in the initial files:
  `{"surface", "request", "slot"}`, where `surface` is the only source the App
  accepts and `slot` is the slot Face was asked to show. The guest writes `null`
  once it resolves.

## Limits

The pending slot is seeded at installation. The guest does not raise the question
itself, its report's mission and intent are fixed, and nothing here delivers the
report to Face.
