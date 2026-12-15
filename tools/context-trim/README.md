# context-trim

Standalone, offline rendering and expansion of lossless cold-tail prompt artifacts.
This is a consumer of `coglet-common` folding and hashing, not another folder,
provider format, prompt-cache policy, runtime integration, or tokenizer benchmark.
It implements only the recorded-output slice of [the ContextGuru idea](../../docs/ideas/context-guru-cache-aware-compaction-and-tool-deferral.md).

## Run

```sh
cargo test --locked --manifest-path tools/context-trim/Cargo.toml
cargo run --locked --manifest-path tools/context-trim/Cargo.toml -- render \
  --input recording.bin --output prompt.bin --scope session-42
cargo run --locked --manifest-path tools/context-trim/Cargo.toml -- expand \
  --input prompt.bin --output restored.bin --scope session-42
cmp recording.bin restored.bin
```

Both commands require an explicit scope. The caller must authorize every byte of
that single scope for the intended reader before constructing the recording.
Scope is a caller-supplied partition label, not authentication, a grant, or a
privacy classifier. Do not combine scopes in one recording. No provider/model,
network, live journal, or credential access is performed. This tool cannot infer
warmness or normalize a provider transcript safely on the caller's behalf.

Input is never edited. Output must be a new path; existing files, symlinks and
input aliases are refused. Unix output is mode 0600, written and synced in a
same-directory private temporary file, then atomically linked without replacing
anything. Ordinary failures remove the temporary file; process death can leave a
private `.context-trim-*` temporary file. Publication requires filesystem hard
links; unsupported filesystems fail rather than fall back to non-atomic writes.
The parent directory must be caller-controlled. Directory-entry crash durability
is not promised. Non-Unix private publication is unsupported.

## Normalized recording v1 (byte framing)

The caller records the exact desired bytes once. ASCII framing is canonical:
unsigned decimal with no sign or leading zeroes except `0`, single spaces, LF
line endings. All payloads are opaque bytes (including NUL, non-UTF8 and LF).
No separator is inserted after a payload; the next frame starts immediately.
The header is:

```text
context-recording-v1
scope session-42
warm-bytes 14
messages 2
```

Immediately after the final header LF come exactly `warm-bytes` opaque bytes.
That is the explicit warm-prefix byte boundary: this entire prefix is copied
verbatim and is never parsed, matched, hashed as a folded tail, or an anchor.
Then exactly `messages` cold frames follow, in order:

```text
other BYTE_LEN\nBYTES
tool METADATA_BYTE_LEN OUTPUT_BYTE_LEN\nMETADATAOUTPUT
```

Here `\n` denotes one LF, not the two literal characters. Each metadata field
must retain everything other than the output (tool name, call/run identity,
status, provider fields, etc.), in its original byte encoding. `other` retains
any non-tool message. Message order and multiplicity are meaningful; equal
outputs with different metadata still retain their separate frames. No trailing
bytes are accepted. Scope grammar is 1–128 ASCII letters/digits or `._-`.
Exact reconstruction covers the entire normalized recording, including its
header and opaque warm prefix, not an upstream provider journal which was never
supplied. Noncanonical framing is refused instead of reserialized silently.

For example, a zero-prefix recording with two outputs is the concatenation:

```text
context-recording-v1\nscope session-42\nwarm-bytes 0\nmessages 2\ntool 1 3\naabctool 1 3\nbabc
```

## Artifact v1 and inverse resolution

A smaller result begins with `context-trim-v1`, the same scope/warm/count fields,
then `original-bytes N`, `original-sha256 HEX`, `folded-sha256 HEX`, and one
literal reference-resolution instructions line embedded by the renderer. The
opaque warm prefix follows the instructions LF, followed by cold frames. Inline
`other` and `tool` frames have the recording encoding. Folded output frames are:

```text
reference METADATA_BYTE_LEN MESSAGE_INDEX BYTE_LEN\nMETADATA
```

Indices are zero-based within the cold tail, including `other` frames. Resolve
against exactly the first `BYTE_LEN` bytes of the indexed *inline tool output*,
never that message's metadata. Forward references to longer cumulative snapshots
are allowed; reference chains, warm anchors and out-of-range slices are refused.
The reference retains its own metadata and its original position. Thus earlier
partial outputs reconstruct exactly, not as the later complete snapshot.
`expand` parses all frames before resolving, so it needs neither the original
recording nor an external output store. Common hashes pin the exact original
recording and canonical folded representation; these are integrity checks, not
signatures or authorization. Modified bytes/pins are not trusted input authority.

Common folding chooses the longest exact-prefix output, earliest index on ties.
Changed/non-prefix outputs and empty outputs remain inline. The complete
candidate's byte count includes references, metadata, headers, pins, instructions
and the warm prefix. If it is not strictly smaller than the input, `render`
publishes the original recording verbatim, with zero reported savings. `expand`
also accepts and validates this no-op recording format. Reports go to stderr,
contain only byte counts, and never imply token/cost savings.

## Finite budgets

Each command accepts at most 4 MiB of input. The normalized recording permits
at most 64 cold messages, 64 KiB per metadata/other field, 16 KiB per tool output,
and 1 MiB of total cold frames including framing. The warm prefix shares the
4 MiB file cap. Expansion also enforces these reconstructed limits, original
length and both hashes before publication. The fixed count and output cap bound
the common quadratic folder (at most 64 × 64 comparisons of 16 KiB per pass);
canonical folded hashing invokes that same folder for a second bounded pass.
All validation/rendering finishes before private output creation. Failure never
publishes a partial destination; it does not truncate or mutate the input.

The six acceptance tests live in `tests/roundtrip.rs`, alongside scope/alias and
malformed-reference tests. No shared Cargo manifest, CLI, CI, frozen wire/security
boundary or provider adapter is changed by this standalone tool.
