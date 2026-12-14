---
status: in-progress
priority: medium
source: coglet pass-context test-file growth audit
created: 2026-12-14
---

# Split growing test harnesses

## Problem / Motivation

Five runtime and promotion test files grew to 1,382–1,662 lines, mixing shared
fixtures with unrelated behavior groups.

## Proposed Design

Keep each existing harness namespace and include behavior-specific source files
beneath it. Share fixture setup without changing test names, feature gates,
assertions, or registration counts. Includes deliberately avoid nested Rust
modules, preserving exact qualification filters and sibling fixture access.

## What Not to Take / Non-Goals

No production changes, protocol changes, new test binaries, or qualification
waivers. Mechanical movement is larger than the ordinary 1,500-line PR budget;
fixture logic changes remain small and independently inspectable.

## Acceptance Criteria

Before/after `cargo test -- --list` output is identical for runtime library,
runtime integration, and hub promotion harnesses. Run the affected named tests,
`python3 scripts/check_structure.py`, and the Rust subsystem fast check. Total
source plus idea-document LOC must decrease; no assertion is weakened.
