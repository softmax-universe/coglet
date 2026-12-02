# Standalone Git 2.43 gitmodules checker implementation

Status: implemented and differentially exercised; helper result for parent review, NOT independent integration approval. No repository edits or Cargo builds. All new files are inside this report's directory.

## Deliverable

`gitmodules.rs` exports `pub fn check(bytes: &[u8]) -> bool`. True is acceptance by default strict-fsck of a recognized .gitmodules BLOB; caller must independently establish protected-name recognition and blob object type. Production module is std-only, contains no unsafe, filesystem, subprocess or network operations. It never rewrites the input. Test harnesses alone invoke real Git.

Source port boundaries from the previously fetched Git v2.43.0 files:
- config.c: get_next_char, parse_value, get_value, get_base_var/get_extended_base_var, git_parse_source (786–1119), key chars (528–531), parse_config_key (3720–3753).
- fsck.c: check_submodule_url and transport/relative helpers (1051–1180), callback (1189–1231), warning-only parser invocation (1262–1268).
- submodule-config.c: check_submodule_name (206–229).
- credential.c: credential_from_url_1 (458–530).
- url.c: url_decode_mem/url_decode_internal (34–88).

Implementation details:
- Signed Linux char reads, including 0xff -> EOF, CRLF folding and synthetic LF; high bytes otherwise preserved as opaque bytes in values/subsections.
- Syntax failure stops parsing and accepts; previously emitted security callbacks return false immediately and cannot be overwritten by later duplicates or hidden by later syntax failure.
- No include expansion. All sections parsed, even unrelated ones. Historical dotted headers, case preservation in quoted subsection, escapes, comments, continuation, bare keys and same-line post-header keys are implemented.
- C-string NUL truncation applies at callback boundaries rather than to original blob/parser input. Header scope caches the last-dot split, including a fixed callback key when an embedded NUL hides the later real key. All successfully parsed keys (including unknown/bare keys) check submodule name.
- URL percent decoding is allocation-free LF detection with the exact first-colon skip and positive-%HH rule; credential splitting uses Git delimiters, not standards URL parsing.
- Linear time/space: each header scope is scanned once; it is not copied or rescanned for every small key. Values and keys are bounded by consumed input. Relative URL components use an iterative cursor. Total-reader INT_MAX warning cutoff is retained.

## Differential evidence

Commands (run in this directory):
```
rustc +1.100.0 --edition=2021 -O harness.rs -o harness
python3 probe.py
python3 counts.py
```

Compiler: rustc 1.100.0 (0ef1bc386 2026-11-09).
Native oracle: /usr/bin/git, git version 2.43.0.
Each oracle test writes exact blob/tree/commit loose objects inside a private bare repository, invokes `git fsck --full --strict --no-reflogs --no-dangling COMMIT`, and deletes those loose objects before the next case. Oracle tree uses recognized `gitmod~1`. GIT_* inherited environment is stripped; system/global config disabled; private HOME/XDG_CONFIG_HOME; LC_ALL=C. No object writes to parent repository.

Final results: **13,594 distinct byte inputs, zero mismatches**.
- 10,003 accepted; 3,591 rejected.
- 7,509 produced gitmodulesParse diagnostics (some also emitted a security error).
- 21 source-report regression inputs.
- 4,719 distinct header/key/value cross-products, including NUL and legacy syntax.
- 161 direct URL cases.
- 2,301 distinct all-byte context inputs (each byte 0..255 in nine contexts before deduplication).
- 6,392 distinct deterministic grammar mutations (seed 243).
- Final whole-run duration: 87.83 seconds.

`results.jsonl` contains every input as hex plus Rust acceptance, native acceptance, and native diagnostics; `summary.json`, `counts.json`, and empty `mismatches.json` provide machine-readable summaries. `probe.py` and `harness.rs` reproduce the run.

### Mismatch found and fixed

Initial run had four mismatches, all vertical-tab/form-feed whitespace assumptions. Git sane_ctype does NOT classify 0x0b or 0x0c as whitespace. They remain opaque in values (so prefixing !evil hides the leading command marker), and they cause a parse warning at top level. `space()` now matches HT/LF/CR/SP only. The full final corpus rerun above is mismatch-free. This corrects an overly broad reading of “whitespace” in the earlier research report.

## Boundedness adversarial execution

```
rustc +1.100.0 --edition=2021 -O bounds.rs -o bounds
./bounds
```

Every case ran five checker calls with assertions:
- 100KB header reused by 100K tiny keys: 300,015 bytes, 5,165 us total.
- Same header reused by 1M tiny keys: 2,100,015 bytes, 38,753 us total.
- Same header reused by 4M tiny keys: 8,100,015 bytes, 154,439 us total.
- 8MB value followed by dangerous update: rejected, 93,875 us total.
- One million leading ./ components after ../ followed by /evil: rejected, 56,397 us total.

These exercise potential repeated-section quadratic behavior, large value storage, and component-loop recursion risks. This is operational evidence plus source reasoning, not a formal resource proof.

## Limitations / parent qualification still required

No unresolved differential mismatch is known. This is a finite corpus, not exhaustive equivalence proof. Inputs exceeding INT_MAX were not allocated or tested. The intended target is specifically deployed Linux signed-char Git 2.43; this does not claim equivalence with unsigned-char builds or newer Git. Integration into metadata classification/object visitation/error categories and end-to-end signed archive immutability remain the parent's work and were not changed here.

Production module SHA-256: `7d9580f31bf844ab743f7758968fb2d78371fcaa27c84ee043d1914f8582670d`.
