# Lens: Lexical Rent (`coglet`)

Find coined words, acronyms and symbols that cost readers more than they save. Covers Markdown and LaTeX, not code.

1. Run the pinned tool from the repository root. If it cannot be installed, report that and stop. That is not a finding.
   `uvx --from "git+https://github.com/softmax-universe/lexrent@2476e4486c7252593deffb1a5cf98d6ae94283a2" lexrent scan . --json`
   This skips hidden folders, so also run `lexrent scan .repopt/notes --json` with the same `uvx` prefix.
2. Start with the files every session loads (`AGENTS.md`, `CLAUDE.md`, `.repopt/notes/`), then specs, then other docs. Skip vendored, generated and archived files.
3. Open the file and confirm each warning before proposing it. Warnings can be wrong. Report a repeated false alarm to `softmax-universe/lexrent` instead of rewording correct text. Use a made-up example there, never this repo's name or text.
4. If the repo has `docs/TERMINOLOGY.md`, also run `lexrent tree . --subdirs .` with that prefix. Without `--subdirs .` it reads only `docs/`. It lists shared terms that only one document uses and local terms that should be shared.

**Bar to propose:** At most two fixes per run. Each names the file, the term and what gets shorter or clearer. Keep every rule's meaning, and leave ADRs, identifiers and quoted text alone. Suggest a new glossary only when several documents already use the repo's own vocabulary.

This lens is advisory. It never blocks a merge, and it is not a reason to add a merge check.
