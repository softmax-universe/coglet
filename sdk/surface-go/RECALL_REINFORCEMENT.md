# Caller-owned recall reinforcement

`InitializeRecallReinforcement` and `TouchRecall` are opt-in, offline Go SDK
helpers for already-authorized caller data. They grant no authority and do no
I/O, persistence, wall-clock reads, provider calls or automatic prompt injection.
This is a bounded part of [the recall idea](../../docs/ideas/memory-recall-and-forgetting.md),
not acceptance of its reader/group, embedding, rendering, sweeping or unbidden
recall features.

## Select first, explicitly count use separately

```go
initial := []surface.RecallInitialRecord{{
    ID: "meeting", Text: "owner review", Kind: surface.RecallEpisode,
    WeightPermille: 1000,
}}
snapshot, err := surface.InitializeRecallReinforcement(initial, 0)
if err != nil { return err }
records := make([]surface.RecallRecord, len(snapshot.Records))
for i, r := range snapshot.Records { records[i] = r.Record }
hits, err := surface.SelectRecall(records, surface.RecallQuery{
    Text: "review", Limit: 1, ForgetfulnessPermille: 1000, Seed: 42,
}, 0)
if err != nil { return err }
// Decide which hits actually contributed. Merely selecting is not use.
usedIDs := make([]string, len(hits))
for i, hit := range hits { usedIDs[i] = hit.ID }
next, err := surface.TouchRecall(*snapshot, usedIDs, 10*surface.RecallDayMS, 1000)
if err != nil { return err }
// Commit next as one value using the caller's existing storage/transaction policy.
// snapshot remains unchanged. SelectRecall never counts a use.
_ = next
```

The executable `ExampleTouchRecall` shows an episode growing from 86,400,000 to
673,862,544 milliseconds at day ten; its pre-touch chance is 546,711 ppm.

## Values, arithmetic and refusal

- Episodes start at one memory-day; facts at four. Weight is 1..100000 permille
  (1000 = 1x). Initial stability is integer `days*86400000*weight/1000`, clamped
  to `[1, MaxRecallStabilityMS]`. The supported weight range does not itself reach
  the ten-year ceiling; repeated touches can. Initialization sets created/last-use
  times to the supplied logical time and use count to zero.
- Chance and elapsed-time scaling reuse `RecallChancePPM` and selection's exact
  integer time math. Forgetfulness 1000 = 1x, zero = never fade, maximum 1000000.
  Scaled elapsed time saturates at uint64 maximum. Growth is
  `floor(stability*(1000000+15*(1000000-chance))/1000000)`, capped at 3650 days.
  Pinned records have chance 1000000, so do not grow, but their explicit uses
  still update last-use time and saturate the uint32 use count.
- Retain the whole returned snapshot, including `ClockMS`. Touch requires
  `now >= ClockMS >= every LastUsedMS >= CreatedMS`, including untouched and
  pinned rows. Empty touches advance the clock; same-time touches are legal and
  count as separate explicit uses. There is no global state to detect a discarded
  snapshot, concurrent lost updates or an out-of-order call made against old state.
- Each batch has at most 2048 records and 2048 touch IDs. Duplicate record IDs,
  duplicate/unknown touch IDs, invalid UTF-8/control/oversized identities, invalid
  text/tags/weight/kind, time regression and stability outside `[1, ceiling]` are
  refused with a nil result. All rows are validated even with no touch IDs. This
  reinforced-state contract is intentionally stricter than `SelectRecall`, which
  accepts zero and arbitrary uint64 stability as mathematical inputs.
- Input slices and nested tags are never mutated; returned tags are independent,
  including untouched rows. The caller must avoid concurrent mutation during a
  call. Record order is retained; touch-ID order has no effect. Failure yields no
  partial result. Successful snapshots contain only exported value fields and
  replay after standard `encoding/json` marshal/unmarshal, without an adapter.
  JSON is a caller storage representation, not a new wire protocol; exact uint64
  values require integer-preserving decoders outside Go.

Run the six `TestRecallReinforcement*` acceptance tests and example with
`go test ./... -run 'TestRecallReinforcement|ExampleTouchRecall' -v`, and the full
SDK with `go test ./...`, from `sdk/surface-go`.
