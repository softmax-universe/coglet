# ADR0031 D3b2 — retire the whole historical runtime type pin

Source `d8118a838b108f4a5155f87da3552eeb2898d143`, fixture repairs
`a71d81cdf3968e2239a0040e31d93f793ed8167f` and final qualified source
`afb319b5d7b0f84bd30d2f11c64a49434cf1507c`. PR235 remains DRAFT;
no whole-card approval, required-CI clearance, merge or deployment.

## Applied source and custody

Runtime and the Unforged proof driver now depend on current coglet-types.
The whole coglet-types-hub0 crate and dual runtime alias were removed.
Retained ABI/database/build/status/request readers use a private explicit-root
historical schema closure, not a second public wire catalog. Original canonical
bytes, signature domains, request/scope identity, WAL hashes and recovery fences
remain historical. Fresh requests still pass current validation; retired manage
request validation additionally requires the private recovery scope. Historical
40-digit code identity and retained build records are not new patch admission.

This run independently extracted the schema from immutable predecessor
`1e972a7c2f4071af346ba5dc45da1ec6cb7f2f01`: all **84 reachable rules** equal
all 84 retained rules, with no extra, missing or changed node. Schema SHA256
`07e15e132676c92ba264998008d454a9dbed130980dab1333e683d1cfeb7df35` is also
pinned by the new runtime regression. The verifier and actual result are retained.

## Terminal execution on the exact source

Host hermes-worker-a3. Existing supervisor421922 was recovered without duplicate
Cargo execution and joined terminal exit0. Native package ran16:07:12–17:14:46Z;
all nine serial gates ended17:25:14Z. A fresh default package was then run and
joined separately, still on clean afb319b. RUST_TEST_THREADS=1, debug0,
incremental0; no source mutation or parallel heavy builds during qualification.

| Actual command/scope | Result |
|---|---|
| Full runtime PACKAGE `cargo test --locked -j2 -p coglet-runtime --features native-engine -- --test-threads=1` | **566PASS/0FAIL/4ignored**,46 outer summaries,exit0 |
| Full runtime PACKAGE default, same command without feature | **411PASS/0FAIL/3ignored**,45 outer summaries,exit0 |
| Both transform executables `cargo build --locked -j2 -p coglet-transform --bins` | exit0 BEFORE consumer package |
| Full proto+hub+CLI+mock packages | **391PASS/0FAIL/4ignored**,91 outer summaries,exit0 |
| Strict all-target Clippy proto/runtime/hub/CLI/mock; native runtime equivalent | exit0 EACH |
| Same neutral installed+tail corpus against reference AND mock | **50PASS EACH/0skipped**,exit0 |
| fmt/diff | exit0 EACH |
| Full locked/offline metadata, actual affected consumers | **6 closures PASS**,20 tracked lockfiles;no historical-types edge anywhere in resolved packages |

Counts are parsed from complete raw output, not mentally aggregated. Nested
subprocess summaries are deliberately separate: native3 children each1PASS/
39filtered; default1 child1PASS/21filtered. They are not added to outer counts.
Existing ignores remain visible; this is no claim of every ignored helper being
independently selected. The current corpus is finite50 each, not full router or
product rotation qualification. The consumer inventory includes real-iroh deploy
saga and actual CLI attach/daemon cases, not synthetic replacement success.
The factory research target completed naturally; its previous full-package
baseline already took2295.90s. High CPU alone was not a deadlock diagnosis.

`adr0031-d3b2-runtime/receipt.json` records exact serial commands, source,
UTC bounds and terminal exits; counts.json names every target and child summary.
Raw logs, common.json, closure verifier and fresh metadata receipts are portable.

## Retained failures and reviews

Earlier native-only database fixture editors decoded retained build provenance
with the current schema. a71 corrected editing-only helpers, preserving full
versioned Runtime import/admission validation. Its next complete native package
still failed executable_archive at the same kind of setup mismatch:353PASS/
1FAIL,exit101,retained as d3b2-package-native-repaired.log. afb corrected the
remaining archive editor and regeneration helper. The actual executable_archive
negative now reaches archive consistency and native replay-mismatch assertions;
the complete native package above passes. Failed logs were not erased or
aggregated into the successful run. Earlier failed offline/cache observations
are retained separately from fresh six locked/offline closures.

Earlier independent scoped review `sa-0-7bdc8953` approved exact afb's two-file
editor delta (reported static review, not whole-PR review). Historical slice
reviews remain scoped; this report does not infer final whole-card approval.

## Remaining original acceptance

D is NOT done: original all-crates forbidden grep remains156 matching lines,
including dormant archived-fetch harness execution, stale docs and historical
receipt/authority representation. Next remove only dead harness execution with
explicit archive custody; do not rewrite signed/WAL history or hide literals.
Historical receipt disclosure needs its own current-entitlement/archive-only
resolution, not a dead-code shortcut. C2's unsupported uninstall/keyrotation
interpretation, prior enrollment/pause/restart UNKNOWNs and Apple CI diagnosis
remain open. E still requires exact-final workspace/native/Clippy/conformance,
real paired-architecture transform artifacts, required hosted CI, independent
separate-session whole-card review, native merge queue and verified main ancestry.
Only GitGuardian success was observed on draft afb; that is NOT required-CI green.
No new owner, budget reset, acceptance exception, merge or deployment.
