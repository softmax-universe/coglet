# Source file LOC ratchet

Required invariant: new hand-written production source files are at most 1,000
physical lines. Existing oversized files may shrink, never increase their recorded
ceiling. A file that reaches the default limit loses its exception permanently.

The always-run `docs` required CI job checks the entire tracked source tree on
pull requests, merge groups, and pushes to main. It does not use changed-path
skips. The checker needs only Python's standard library and Git.

## Scope

`scripts/ci/check_file_loc.py` lists the supported source extensions (Rust, Python,
Swift, Go, JavaScript/TypeScript, C/C++/Objective-C, shell, Ruby, Java/Kotlin, C#,
HTML/CSS, SQL, and WAT), plus any file starting with a shebang regardless of suffix.
New directories and script entry points are covered automatically;
new source languages must be added to the extension list. The check includes tooling, generators,
SDKs, mocks, and examples, not just application directories. Blank lines, comments,
and inline tests count; an unterminated final line counts as one line. CRLF and LF
produce the same counts. Source symlinks fail rather than following outside files.

Non-production `archive/`, `docs/`, and `spikes/` trees, test/fixture/snapshot
folders, conventionally named standalone tests, and dependency directories are
excluded. Lockfiles, manifests, images, and snapshots are not source extensions.
Checked-in generated outputs and the vendored Three.js bundle have explicit path
exclusions beside the extension list; arbitrary `generated` comments do not exempt
a file. Hand-written generator inputs and native bridges stay covered. Review any
scope/exclusion changes as policy changes, not as a way to satisfy a failing check.
The surface generator's per-domain outputs are excluded by the exact prefixes
`sdk/surface-swift/Sources/CogletTypes/Generated/`,
`crates/coglet-types/src/generated/`, and `sdk/surface-go/types/generated_`;
neighboring hand-written source files remain covered.

## Maintaining the baseline

`ci/file-loc-baseline.json` is a sorted JSON object mapping each oversized source
path to its exact current physical line count. It is not a budget for future
growth: when a file shrinks, its ceiling must shrink in the same PR. Remove entries
for deleted files and files now at or below 1,000 lines. Renames do not transfer
exceptions; a renamed file must fit the default limit.

Suggested mechanism after splitting or shrinking a file:

    python3 scripts/ci/check_file_loc.py --base origin/main --write-baseline
    python3 -m unittest discover -s scripts/ci -p test_check_file_loc.py -v
    git diff -- ci/file-loc-baseline.json

`--write-baseline` refreshes counts and then validates them; it cannot authorize
new exceptions or increased ceilings. A failed refresh can leave invalid edits in
the baseline for inspection; fix the source rather than committing those edits.
Stage new source files before local checks (`git add`); untracked scratch files
are ignored. The default comparison ref is `HEAD` for local working-tree checks.

CI supplies the immutable PR base, merge-group base, or previous push SHA using
`--base` and fetches full history. The checker compares baseline entries to that
commit, rejecting added exceptions, ceiling increases, duplicate paths, malformed
entries, stale ceilings, and unsorted baselines. Missing comparison revisions fail
closed. On initial introduction only, when the base commit has no baseline, it
computes the base source counts instead: only files already oversized at that
commit can receive exceptions, and none can exceed their base line count. Future
runs use the committed baseline, not this bootstrap fallback.
