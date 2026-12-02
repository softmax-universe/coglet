# ADR-0031 D5c2b1 — strict retained-object integrity

Original acceptance remains open. PR235 stays DRAFT / DO NOT MERGE OR DEPLOY.
This is bounded D5c2b progress, **not** complete fsck/Git retirement or final E.

## Qualified source and behavior

Source `e23d404dd8af7d9143f75b7f2b1be463527922b0` (initial implementation
`b283c7e74a7c559de2e80b6108204220be1b5058`), base
`bca0efc789dd17c25a00c340f325180ab26a9e96`.

The private integrity pass examines every bounded pack object before policy or
export: commit identities/header order/date limits/NUL, directory-aware tree
order and nonadjacent duplicate names, null/missing/wrong-type references, and
component byte length in every tree. Pack checksum/delta/object identity checks,
unchanged tree/path/reachability policy, original signed tar digest, provenance
and runtime signed-root/intermediate/history-change fences remain separate gates.
No original bundle, statement, signature, receipt, SQL/WAL or frozen input is
rewritten. Ordinary tree names require no loose repository or Git subprocess.

**Conditional original fsck remains.** Any tilde or HFS-ignored formatting
character in any stored tree selects the exact original loose-object/fsck path.
This deliberately broad dispatch is not a replacement metadata-alias parser.
Git's harmless module/attribute aliases are legal, while dangerous contents can
be refused; blanket alias denial narrows historical acceptance. The fallback
preserves original disk precharge/fsync, scrubbed Git invocation and inherited
lease. Helper CPU/address-space/wall/cancellation/process-group custody remains;
CPU thirds are not enlarged. Current BundleSink/patch receiving is untouched.

## Findings reproduced and repaired

1. Independent architecture probe `sa-0-880aa798` found the initial blanket
   protected-alias ban rejected harmless `gitmod~1`, while missing zero-prefix
   NTFS `~1234567` accepted dangerous module contents. Actual helper integration
   RED reproduced BOTH (2 FAIL) before the fallback repair; raw
   `d5c2b-focused-red.log` is retained. GREEN includes benign aliases,
   malicious aliases, HFS `.git`, disk pressure and absence of an ordinary-path
   loose repository. `gi7d29~1` is an attribute alias, not a malicious module
   alias; the corrected module negative uses `gi7eba~1`. Initial mistaken test
   run and its correction are retained, not called a product pass.
2. Independent exact-b283 review `sa-0-37b9695e` REQUEST_CHANGES found a deleted
   ancestor's 4097-byte ordinary component bypassed strict fsck when the tip was
   clean. Parent executed `cargo test --locked -j2 -p coglet-proto --test
   bundle_validator d5c2b_historical_name_limit_checks_ancestor_not_only_tip --
   --exact`: exit101, `ancestor name 4097: Ok(())`, 0 PASS/1 FAIL, while the
   same genuine Git oracle denied it. This is an observed terminal-output
   excerpt, not a retained complete raw log. The 4096-byte ancestor control
   already passed. Fixed e23 enforces each component byte ceiling on ALL trees;
   exact test then passed1/0/0, and is included in the full fixed package below.
3. Initial strict Clippy rejected `collapsible_if`; fixed without lint waivers.
   Failed first gate run, including its passing test results, remains under
   `before-review-fix/`; it is not final-source qualification.

A first exact-head review dispatch (`sa-0-b3f8c952`) failed with provider HTTP402
before execution; no review occurred. Dynamic eligible retry produced the actual
finding above. Fresh separate-session `sa-0-a8e19e62` **APPROVE** binds exact e23
full scoped diff against bca: static review plus seven independently executed
Git2.43 raw-object probes (ASCII/UTF-8 ancestor4096/4097 and alias controls).
It did NOT run Cargo and is NOT whole-card approval.

## Fixed-source serial qualification

[`adr0031-d5c2b-integrity/fixed/status.json`](adr0031-d5c2b-integrity/fixed/status.json)
records exact argv, host, start/end, exit, raw-log hashes and parsed summaries.
Every final gate exit0; all logs were re-hashed when collected.

| Gate | Observed result |
|---|---|
| FULL proto package | **178 PASS / 0 FAIL / 1 ignored**, 35 summaries, zero filters; includes strict9, tar5 and all bundle23 |
| FULL runtime library default | **173 PASS**, zero fail/ignore/filter, including original-bundle recovery4 |
| FULL runtime library native-engine, serial | **206 PASS**, zero fail/ignore/filter, including original-bundle recovery4 |
| Native `manage_tail_daemon`, serial | **2 PASS**, zero fail/ignore/filter; actual daemon death/current patch/tail/changed-Wasm regression, not a new historical daemon proof |
| Strict affected all-target Clippy default/native | PASS, no suppressions |
| fmt / diff | PASS |
| Original forbidden grep | exit1 / zero bytes |
| Broader production-helper census | **NONEMPTY**, 879 raw bytes retained; D remains open |

Initial focused tests, failures and exact-restoration comparisons are retained in
[`adr0031-d5c2b-integrity/`](adr0031-d5c2b-integrity/), with 27 file hashes.
`run_gates.py` records the actual workspace-relative supervisor; it is evidence
of the invocation, not a standalone runner from the committed evidence directory.
No manifests or lockfiles changed; previous six nested closures are retained,
not freshly executed or claimed as post-retirement proof.

## One next gate

D5c2b2 must replace the **remaining protected metadata integrity semantics**
with equivalently qualified bounded checks before deleting conditional fsck,
loose objects, Git executor/wrapper/dependency edges. Preserve healthy aliases,
malicious module/attribute checks, parse warning versus error severity and all
signed/archive/history custody. Genuine Git is a test oracle only after this
remaining production fallback is retired; do not just rename/move it or ban
aliases. Reuse current strict-core/tar/FS tests, not rebuild their setup.

Then actual nested metadata closures/censuses, C2 interpretation52783, retained
UNKNOWN/current hosted failure diagnosis and original E workspace/default+native
PACKAGE/paired-architecture artifacts/exact hosted CI/independent whole-card
review/native merge queue/main ancestry remain OPEN. No new owner, merge or
deployment; no acceptance exception.
