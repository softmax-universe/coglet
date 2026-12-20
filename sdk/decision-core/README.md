# Decision core

Wire-free local fixed-point math shared by the Rust surface and guest SDKs.
The crate has no dependencies, host imports, serialization, provider access, or
side effects. It builds for native targets and `wasm32-wasip1`.

The SDK modules re-export their original APIs. `guest` and `surface` are
compatibility profiles, not interchangeable policies:

- Choice routing preserves each profile's error precedence and route enums.
- Guest Score selects a caller-owned value by ordinal; surface Score selects a
  label and reports its ordinal.
- Guest composite scores permit zero weights, retain exact u64 ratios and
  support explicit orientation and ambiguous ranking. Surface composite scores
  require positive bounded weights, use u128 and round half-up once.
- Guest weighted Scores quantize ordinals to millionths, support reversal and
  refuse ties. Surface weighted Scores retain exact ordinal fractions, apply a
  minimum score and retain the first tied candidate.
- Guest Box routing checks optional bindings and returns validated unsigned
  geometry. Surface Box routing rejects signed negative edges and borrows the
  original answer.

Shared validation, probability bounds, Noul certainty, name bounds, geometry and
ratio comparison live in one implementation; profile-specific behavior stays
explicit. Neither a successful selection nor high confidence grants authority.
