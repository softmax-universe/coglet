# Exact-head independent scoped review

- Verdict: **APPROVE**, scoped to protected-metadata/fsck replacement versus `dc387097247f7a5dd97d238bb4a5d845bca1b442`.
- Head: `67df2487f036f15371464ee20be69e660fca4e69`.
- No blocking findings. No repository modifications, Cargo invocation, CI approval, merge, or broader whole-card approval.

## Independent execution

`extract.py` recovered modules.rs, metadata.rs, strict.rs and tree.rs directly using `git show` at the full head. Source SHA256s are in manifest.json. Rust harnesses were compiled with standalone `rustc +1.100.0`, entirely in this private scratch directory. Oracle was actual `/usr/bin/git`, version 2.43.0, in new bare repositories with isolated global/system configuration and original fsck flags.

- review_probe.py: **10,798 distinct cases**, zero acceptance mismatches; 5,512 Git accepts and 5,286 rejects. Groups: raw NUL-bearing section scopes 1,120; contextual insertion/EOF/case/opaque bytes 1,561; credential/URL delimiter/percent-decoding combinations 4,840; independently seeded random mutations 2,948; aliases/near-misses/modes 269; attributes bounds/NUL/CRLF 60.
- strict_probe.py: **198 object-graph cases**, zero acceptance mismatches; 135 Git accepts and 63 rejects. Executed exact extracted strict.rs against exact tree.rs entries/commit prefix, using a minimal object container and hex decoding shim (no pack decoding/policy/archive replacement). Includes tip/ancestor/unreachable stored trees, shared blob OIDs across metadata kinds, metadata directories, missing and wrongly typed references. Wrong-kind reference mutations additionally contain object-hash inconsistencies in the Git oracle, so they are not claimed as isolated valid-hash type-check tests.
- Combined differential execution: **10,996 cases, zero mismatches**. Full individual Git diagnostics and bytes retained in results.jsonl; graph results in strict_results.jsonl.
- complexity_probe.py: six standalone exact-parser cases, all assertions pass: 100k/200k/400k-character retained section paired with 100k/200k/400k keys; accepted benign input and rejected appended dangerous callback at each size. End-to-end subprocess/hex timing approximately 4.6–4.7 ms / 7.9–8.5 ms / 14.8–15.8 ms, consistent with source-level linear scanning; not a formal resource proof.

## Source review

Read full base/head production diff and changed tests; recovered base legacy loose-object/fsck/Git setup directly from Git history rather than relying on helper reports. Compared parser/metadata behavior with provided Git 2.43 C config.c, fsck.c, credential.c and url.c. Syntax errors remain warnings/accepted unless an earlier callback emitted a security error. Raw NUL scopes and signed-char 0xff EOF behavior are preserved. Scope classification is performed once per section; repeated keys do not repeatedly scan long section names. Metadata object marking is per OID and per kind across every stored tree; reference checking precedes blob indexing. Original tree policy remains reused, not relaxed. Git subprocess/loose-repo code removal does not alter helper launch, inherited lease, killability/resource setup or signed archive verification path in this diff.

Nonblocking cleanup: strict_tests.rs still has a comment saying modules are delegated to the original fsck path; that comment is stale after this head. No acceptance/security consequence.

## Limits and verification

No Cargo build or full helper execution performed here, per task instruction; parent's serial Cargo/helper/CI gates remain necessary and unclaimed. Existing helper self-reports were not used as independent passing evidence. End-of-review HEAD matched the reviewed full SHA, `git status --short` was empty, and reviewed production files matched the exact head.
