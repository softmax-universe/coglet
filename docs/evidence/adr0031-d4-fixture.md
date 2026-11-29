# ADR0031 D4 — remove dormant archived export fixture execution

Qualified source `804270d2980ea323f1cb634ba59ae006cd12dec2`, parent evidence
head `be0c741ca646d356b227a1a42e3d6b785eac2543`. PR235 remains DRAFT.
This closes one D implementation slice, not D or whole-card acceptance.

## Removal and preserved boundaries

Removed the unsupported fetch family from the receiver fixture's observation
method selector, raw bidirectional transfer dispatch, connection field and
transfer-only quarantine-baseline oracle; removed its Python positive metadata
oracle and four executable registry advertisements. The fixture allowlist,
runner CASES and early supported-case refusal already excluded all four cases
BEFORE this change. Current operations still use authenticated Session::request;
current read/status scope+nondisclosure, native step-zero, original-WAL reopen
and no-effect oracles are unchanged. Production runtime/receiver source is untouched.

Frozen conformance inputs, archived list, snapshot bytes and existing snapshot
self-consistency/archived input guards are unchanged against be0c741. The archive
is NOT passed current coverage, and no tail equivalent was invented. Historical
receipt readers, grant semantics, signed artifacts and SQL/WAL history are not
part of this deletion. Original all-crates forbidden grep is still NONEMPTY:
**154 lines**, down from156. No literal splitting or encoded-name workaround.

New `current_receiver_subset_excludes_archived_export_execution` checks absence
from the executable registry and current cases, plus the removed structural
hooks. It is explicitly a structural retirement guard, not semantic wire proof
or a general detector for differently written implementations.

## Executed verification

On worker-a3, no simultaneous builds or source mutation during full qualification:

- RED new guard:0PASS/1FAIL/3filtered,exit101; failed because fetch-actor-isolation
  was still advertised. Raw d4-retirement-red.log retained.
- Full receiver_harness_inputs target:4PASS/0FAIL/0ignored/0filtered,exit0.
  Original snapshot and four archived input guards remain within this target.
- Python receiver oracle unit helpers:6PASS,exit0.
- `python3 crates/coglet-runtime/run_receiver_conformance.py` on clean804270d:
  **21PASS/0FAIL/0skipped**, **147 evidence mutants rejected**,exit0.
  This builds actual native-engine release peers and runs the unchanged frozen
  current alias corpus over encrypted iroh, actual step-zero guest and original
  reopened WAL oracles. All21 JUnit testcase nodes independently parsed with no
  failure/error/skipped node. Not full router conformance or product rotation.
- Strict runtime all-target Clippy default AND native-engine:exit0 EACH.
- `cargo fmt --all -- --check`, `git diff --check`:exit0.

Portable raw logs, JUnit, independently parsed summary/hashes and compressed
49MiB original receiver evidence tree are in `adr0031-d4-fixture/`. verify.py
rechecks counts and unchanged archive inputs. The archive is about8MiB compressed.

Separate-session reviewer `sa-0-599aaf25` independently reviewed exact804270d
against be0c741 and returned **APPROVE**, no blocking findings. It ran no Cargo:
source/diff review only. Parent execution above supplies the actual tests.
This is NOT independent whole-PR approval. Earlier afb default411/native566/
consumer391/common50each results remain attributed to afb, not transferred to804.

## Remaining original scope

NEXT D5: retire remaining historical/control representations and stale manage
terminology while preserving immutable history, recovery authentication and
current authority. Historical receipt disclosure is a separate scoped semantic
question, not dead harness code. Current archive guards still contain a retired
method literal: preserve their checks through any explicit archive-side custody
move; do not delete coverage or hide the string to satisfy grep. C2's unsupported
uninstall/keyrotation interpretation and prior UNKNOWN/Apple CI issues stay open.
E still needs final unfiltered workspace/native package, full current corpus,
real paired-architecture artifacts, exact-head required hosted checks, separate
whole-card review, native merge queue and verified main ancestry. No new owner,
acceptance waiver, budget change, merge or deployment.
