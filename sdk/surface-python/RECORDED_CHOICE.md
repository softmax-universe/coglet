# Recorded host Choice routing

This opt-in local adapter reads caller-supplied result JSON in the current
host/mock recording format from `crates/coglet-llm/src/decide.rs`. It is not a
registered `decide.ask` wire capability, a guest SDK, a provider client, or a
recording provenance verifier. No package-root registration is needed.

```python
from coglet_surface.decision import Escalation, LegalMenu
from coglet_surface.recorded_choice import select_recorded_choice

wait = {"action": "wait"}
move = {"action": "move", "direction": "north"}
menu = LegalMenu([("wait", wait), ("move", move)])
recording = b'''{"answers":{"next":{"kind":"choice","choice":"wait",
"probabilities":{"wait":900000,"move":100000},"confidence":900000}},
"usage":{"input_tokens":23,"cost_microunits":4}}'''
result = select_recorded_choice(menu, recording, question="next", threshold=800000)
if not isinstance(result, Escalation):
    assert result.candidate is wait
```

The caller must explicitly name the question (case-sensitive, nonempty, at most
256 UTF-8 bytes); there is no first-answer fallback. Invalid question or threshold
configuration raises `ValueError` (omitting the required keyword raises
`TypeError`). Invalid recordings return `Escalation(INVALID_ANSWER)`.

Only plain `bytes` (UTF-8) and `str` JSON are accepted, not predecoded mappings,
files, URLs, or custom containers. Limits apply to the entire document, including
unselected answers: 1,048,576 UTF-8 bytes, 64 nested containers (root counts as
one), and 4,096 total objects/arrays. Byte and structural checks precede JSON
decoding and selection. Duplicate decoded keys at every level, invalid UTF-8,
non-JSON numeric constants, trailing data, and malformed JSON refuse.

The root must contain exactly `answers` and `usage`. There must be 1–32 named
answers with valid question names. Usage must contain exactly `input_tokens`
and `cost_microunits`, each an unsigned 64-bit JSON integer (not a boolean).
These numbers are not trusted spend evidence. Only the selected answer is
semantically decoded; other answers can be Noul, Score, or opaque bounded data.
The selected answer must contain exactly `kind`, `choice`, `probabilities`, and
`confidence`, with `kind` equal to `choice`.

`LegalMenu.select` validates the decoded `ChoiceAnswer` and handles the full
label distribution, exact integer millionths (not floats, strings or booleans),
probability sum, selected label, and confidence threshold. Its refusal reasons
and inclusive threshold behavior are unchanged. A successful result refers to
the exact original caller-owned candidate, without copying or executing it;
callable candidates are never invoked. There are no callbacks, retries or I/O.

The caller still owns recording authenticity, request/result association,
freshness, candidate legality, privacy, independent approvals, grants, and any
eventual effect. Reported confidence is not a calibration or safety guarantee.
Existing local decision helpers and their opt-in behavior are unchanged.

Verification:

```sh
PYTHONPATH=sdk/surface-python python3 -m pytest -q sdk/surface-python/tests/test_recorded_choice.py sdk/surface-python/tests/test_decision.py
```
