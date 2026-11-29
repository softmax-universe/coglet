# Independent scoped review: APPROVE

Reviewed exact head `55581a60ebfecbe42b9664bbc728b9d07e88abef` against base `dc387097247f7a5dd97d238bb4a5d845bca1b442`. This is only the historical protected-name/attribute replacement review, not whole-card approval or completion of D.

## Findings

No blocking findings, and no severity-ranked defect identified in the scoped delta.

- `metadata.rs:13-48`: HFS removal and NTFS matching operate separately on the original component. ASCII case handling and the complete HFS ignored-codepoint list agree with the independently exercised oracle corpus. NTFS recognizes ordinary prefixes with ~1..4 plus every permitted fallback prefix length 0..6, fixed total length eight, nonzero first digit, remaining decimal digits. Prefix lengths 0..3 common to both kinds correctly set BOTH flags.
- `strict.rs:21-85`: all stored trees are visited; git aliases and protected metadata directories reject before fallback. Attribute OIDs are accumulated in a BTreeSet, then checked once per distinct blob after typed-reference checks. No per-reference re-scan of a shared attribute blob is introduced.
- `metadata.rs:51-65`: line limit includes CR, LF separates lines, NUL ends content scanning but does not exempt total blob size. Limits agree with fresh Git probes including exactly 100 MiB.
- Existing `tree::entries` policy continues rejecting literal case-insensitive `.git`, `.gitattributes`, `.gitmodules`, `git~1`, separators/ADS, controls, trailing dots/spaces, and disallowed modes. Literal `git~1` is intentionally denied by this preexisting policy, not by the new HFS-only `Kind.git` field.
- The `validator.rs`, `tree.rs`, `pack.rs`, and `archive.rs` files have zero delta. Recognized modules still invoke unchanged `legacy_metadata_fsck` after policy checking. Original bundle handling, original loose-object bytes, archive digest verification, custody/lease, disk ledger, subprocess limits, and helper fences are not rewritten by this change.

## Fresh execution

No Cargo invocation and no repository writes. Extracted the EXACT pinned `metadata.rs` into this private scratch, compiled it with `rustc +1.100.0 --edition=2024` in a small standalone wrapper, and compared its actual outputs with `/usr/bin/git` 2.43.0 using isolated raw loose objects and real `git fsck --full --strict --no-reflogs --no-dangling` calls.

- `probe.py`: 1,343 unique names; 4,041 oracle cases; ZERO final mismatches. Each name receives an invalid-module payload and an overlong-attribute payload to reveal the independent Git classifications, plus a directory-mode probe. The remaining 12 cases cover attribute line/NUL/CRLF bounds.
- Corpus includes all HFS ignored codepoints at every insertion position in `.git`, `.gitmodules`, `.gitattributes`; nearby nonignored codepoints; insertion throughout NTFS aliases (which must NOT normalize into aliases); ordinary aliases/digits 0..9 in both cases; fallback prefix lengths 0..6; dual-kind zero-prefix/common-prefix aliases; wrong prefix, wrong length, zero-leading number, and nondigit controls.
- Attribute controls include 2047/2048 bytes, LF-separated 2047-byte lines, 2046+CRLF versus 2047+CRLF, 2047+CR, NUL before/at/after line boundary, and long data after NUL.
- `extra.py`: 3 additional real Git comparisons with all-NUL attribute payloads of 104857599, 104857600, and 104857601 bytes. Both actual Rust and Git accepted the first two and rejected the last (`gitattributesLarge`).

Evidence: `probe.py`, `extra.py`, exact extracted `metadata.rs`, standalone `runner.rs`/`runner`, `results.json`, and `large-results.json` in this directory. Git oracle objects are scratch-only. The first compile attempt outside the repo lacked a rustup default; specifying the repo's existing 1.100.0 toolchain resolved it without installation or config changes. A later optional Python `-c` source-line printing command was approval-blocked; it performed no action and does not affect successful probes.

## Limits

Standalone execution directly exercised the exact metadata implementation; integration/custody and shared-blob deduplication conclusions here are source review, not a fresh Cargo/integration execution. I did not rerun or claim the parent's strict12/bundle5 gates. Finite differential coverage is not an exhaustive enumeration of every Unicode string or numeric alias, but all algorithmic prefix-length branches and all ignored-codepoint positions above were exercised. No reliance on the prior research report.
