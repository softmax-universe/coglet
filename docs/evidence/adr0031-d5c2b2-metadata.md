# ADR-0031 D5c2b2 — protected metadata without Git execution

Original acceptance remains incomplete. PR235 stays DRAFT / DO NOT MERGE OR
DEPLOY. Source `67df2487f036f15371464ee20be69e660fca4e69`, initial name/attribute
slice `55581a60ebfecbe42b9664bbc728b9d07e88abef`, baseline
`dc387097247f7a5dd97d238bb4a5d845bca1b442`.

## Delivered boundary

The private bounded historical verifier now checks protected names and blob
contents in-process, and removes `legacy_metadata_fsck`, loose-object/repository
creation, their write/fsync helpers and the production Git executor. HFS ignored
characters and NTFS short forms are matched independently against ORIGINAL
components. Zero-prefix `~1234567` can mark BOTH metadata kinds. All stored trees,
including deleted ancestors, are visited. Protected metadata directories and
`.git` aliases fail. Marked blob OIDs are deduplicated independently for each
kind; referenced kind/existence checks precede indexing.

Attribute checks retain Git's actual size/line/NUL semantics, not an invented
attribute interpreter. Module checks use a bounded byte parser: every security
callback matters, including duplicates and callbacks before a syntax warning;
syntax failure itself terminates parsing without becoming a fatal error. Names,
URL credential/percent-decoding checks, command-valued update/path/url checks,
quoted/legacy sections, C-string callback boundaries, opaque byte values and
Linux signed-char Git2.43 memory-reader EOF behavior are retained. Includes are
never followed. Header scope is precomputed once rather than rescanned per key;
no recursive parsing, network, subprocess or filesystem is used by these checks.

Original signed bundle/statement/archive digest bytes, immutable history, pack
checksum/delta limits, path/mode/reachability policy, provenance, runtime original
root/intermediate/history-change authentication and authority are NOT rewritten.
The killable historical verifier PROCESS, inherited lease, CPU/address-space/
wall/cancellation/group custody remain. It still uses its existing binary name;
this is not a Git executable or new control-plane API. CPU thirds are not
expanded. Current BundleSink/patch receiving is untouched. Disk charging still
bounds bundle+lease+custody; obsolete loose-object reservations are removed
because those objects no longer exist on disk. The former disk-negative test now
uses 8192 bytes to exercise the still-real disk refusal, with 32768-byte healthy
controls for ordinary AND recognized metadata paths; it does not manufacture a
retired loose-repository allocation.

## Execution and independent review

[`adr0031-d5c2b2-metadata/final-gates/status.json`](adr0031-d5c2b2-metadata/final-gates/status.json)
binds source/host/exact argv/start/end/terminal exit/log hashes. One serial
supervisor ran all eight gates, with no source mutation during execution:

| Gate | Fresh result on 67df248 |
|---|---|
| FULL proto PACKAGE | 185 PASS / 0 FAIL / 1 ignored; 35 summaries, no filters; includes strict14, tar5, bundle25 |
| FULL runtime LIB default | 173 PASS, no failures/ignores/filters; retained bundle recovery executes actual helper |
| FULL runtime LIB native-engine, serial | 206 PASS, no failures/ignores/filters |
| Actual native `manage_tail_daemon`, serial | 2 PASS, no failures/ignores/filters; current patch/daemon death/tail/changed-Wasm regression |
| Strict affected all-target Clippy default + native | both exit0, no suppressions |
| fmt + diff | both exit0 |
| Original forbidden grep | exit1, zero bytes |
| Production Git dependency/executor source census | exit1, zero bytes; test-only Git oracles remain deliberately |
| Full nested locked/offline metadata | 6 closures / actual 20 tracked lockfiles; full resolve graphs, not --no-deps; original real Unforged sibling |

No runtime PACKAGE/workspace/final hosted CI claim is made by the LIB results.
One ordinary proto subprocess helper remains explicitly ignored by that package;
previous explicit helper evidence is retained, not relabelled as new execution.

Parent focused gates passed strict14 and signed-bundle6. The latter includes
original signed tar acceptance, module warning/error/URL/name controls in tip
AND parent-only trees, shared zero-prefix metadata, signed metadata immutability
and healthy no-repository readback. These do not claim historical daemon proof.

Separate-session `sa-0-7d95a112` approved exact55581 name/attribute scope after
4041 actual Git differential cases and 3 size boundaries. Implementation helper
`sa-0-3dc542d9` reported 13594 distinct actual-Git parser cases with zero FINAL
mismatches; initial four VT/FF whitespace mismatches were repaired before
integration. Its report is implementation evidence, NOT independent approval.
Parent retained its raw per-case results and verified counts.

Separate-session `sa-0-2588f9c0` **APPROVE** binds exact67df whole metadata delta
against dc387, NOT whole-card scope. It independently extracted exact sources,
compiled standalone Rust (no Cargo), and ran 10798 parser/metadata cases plus
198 strict object-graph cases against real Git2.43: 10996 total, zero mismatches;
six long-header/repeated-key probes passed. Raw bytes/diagnostics, scripts,
source-hash manifest and report are portable below. Its wrong-reference graph
mutations also changed oracle object identity: those are NOT claimed as isolated
valid-hash reference-type tests. Parent full Cargo/helper regressions above
remain distinct from that standalone review. One nonblocking stale test comment
was corrected after review; only comments/docs/evidence change from67df.

Failed first Clippy output (collapsible-if) and passing focused runs are preserved;
Clippy was repaired without waivers. Prior alias/ancestor RED evidence remains in
previous reports. Finite differential testing is not exhaustive proof for every
possible byte string, future Git or unsigned-char platform; historical validator
execution remains Linux-only and explicitly targets its deployed signed-char
Git2.43 semantics. Unsupported platforms still refuse helper launch.

## Portable evidence and remaining scope

[`adr0031-d5c2b2-metadata/`](adr0031-d5c2b2-metadata/) contains raw serial logs,
status, both scoped review reports/probes, implementation-helper probe/results,
full locked/offline metadata outputs (gzip), closures, exact census argv/exit and
SHA256SUMS.json. Large per-case JSONL is gzip-compressed without modifying bytes.
Scripts retain historical scratch paths: set up the documented checkout/private
oracle paths when reproducing; committed logs/results are the original evidence.

D's Git execution/dependency census and closure gates now pass; retained signed
historical data and the necessary resource-isolated byte verifier are not an
obsolete live Git control plane. Final-head E qualification is still required.
ONE NEXT gate: recover interpretation request52783's current disposition via
supported original-owner custody and close C2/retained UNKNOWN qualifications,
without claiming unsupported uninstall/keyrotation proof or inventing a waiver.
Then unchanged E: real paired-architecture transforms, unfiltered workspace,
complete serial default/native runtime packages, common reference+mock,
real-iroh deploy, current hosted CI diagnosis, independent exact-FINAL whole-card
review, actual conflict resolution if required, native merge queue and terminal
main ancestry. No merge/deploy/new source owner or downstream feature absorption.
