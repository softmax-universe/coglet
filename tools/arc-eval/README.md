# Recorded Arc parse evaluation

Standalone offline consumer of `coglet_fast_loop::arc::Program::parse` (including
its forgiving text lowering and strict kit compiler). No network, provider,
model invocation, program execution, or changes to the parser. Parse validity
is not runtime success: dynamic expression types are checked only where the
shipped compiler checks them, and goals/outcomes are not evaluated here.

From the repository root:

```sh
cargo test --locked --manifest-path tools/arc-eval/Cargo.toml
cargo run --locked --manifest-path tools/arc-eval/Cargo.toml -- \
  --kit tools/arc-eval/fixtures/kit.json \
  --input tools/arc-eval/fixtures/synthetic.jsonl
```

The supplied fixtures are synthetic plumbing tests, NOT real-model evidence.
This tool does not satisfy the two-small-model study by itself or close
[the source idea](../../docs/ideas/arc-plan-programs.md). Record real replies
separately with appropriate consent before evaluating them; the tool cannot
attest model identity, provenance, selection bias, or repair-prompt hygiene.

## Local input contract

Kit JSON is an object with a required `verbs` array. Each entry has required
`name`, integer `impact` (0..1000 thousandths), and `args` array. Each argument
has `name` and `type` (one of `String`, `Integer`, `Boolean`, `Object`, `Array`,
using the shipped `ArgType`). Arrays allow duplicate names to be detected instead
of silently overwritten. No implicit kit or default arguments are supplied.

The corpus is UTF-8 JSONL: one entire case per nonblank line, with required
`case_id`, `model`, `profile`, and `initial` strings, plus optional nullable
`repair` string. `initial` and `repair` hold the complete unmodified replies.
A case is unique by `(model, profile, case_id)`; the same task can occur in
multiple model/profile groups. Do not split attempts into separate rows or
include a second repair. Unknown or repeated JSON fields, duplicate cases,
non-string replies, repair arrays, blank lines, malformed JSON/UTF-8, and
out-of-budget data refuse the ENTIRE input with exit code 2 and empty stdout.
An optional final newline and CRLF are accepted. Plans rejected by the shipped
parser are ordinary evaluation failures, not input framing errors.

Budgets are fixed: 16 MiB corpus, 512 KiB encoded line, 4,096 cases, 128 KiB kit,
256 verbs, 64 arguments per verb, and `arc::MAX_BYTES` (currently 32 KiB) per
decoded reply, including think text. Kit names use 1..64 ASCII letters, digits,
`_ . : / -`. Case/model/profile labels use 1..128 ASCII letters, digits,
`_ . : / -`. A corpus and kit must be nonempty. Readers stop at limit + 1;
no report is emitted until all input has passed validation.

## Report and privacy

Stdout is deterministic JSON, sorted by model then profile, with no timestamps,
file paths, case IDs, replies, ASTs, or raw parser/serde diagnostics. Stderr
contains only fixed errors. Model/profile are intentionally public report
labels: use opaque nonprivate labels, never prompts, replies or personal data.
The report is aggregate-only; store input files under your own privacy policy.
It neither copies nor modifies inputs. No additional output files are written.

Each group reports counts and exact rational rates (numerator/denominator):

- `first_attempt_rate`: valid initial replies / ALL group cases.
- `at_most_one_repair_rate`: cases with a valid initial OR a valid recorded
  repair / ALL group cases. Missing repairs remain in the denominator.
- `repair_recorded`, `repair_valid`, `repaired_from_invalid`, and
  `failed_initial_without_repair` distinguish coverage from improvement.
  A repair after initial success is accepted but cannot inflate cumulative
  success; even a failed repair does not erase that initial success.

No groups are pooled. The synthetic fixture yields synthetic-a 1/3 then 2/3,
and synthetic-b 0/2 then 1/2. These are test expectations, not a model study.
