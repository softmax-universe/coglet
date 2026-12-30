# Skills

[avatar-maker](avatar-maker/CALLABLE.md) supplies callable local MCP authoring
tools with private alternatives, conversational data edits and separate explicit
selection/undo. Its [offline guide](avatar-maker/README.md) remains available.
A trusted host registers the server explicitly; adding it grants no permissions.

## Editable strategy skill packs

Node.js 22+, pure ESM, zero external npm dependencies. Each pack contains local,
editable strategies, a fenced runner, deterministic `skill-recall.mjs`, offline
tests and its own integration contract:

| Pack | Scope |
| --- | --- |
| [browser](browser/README.md) | Signed-in Chromium: extract, fill safely, compare and isolate sensitive commits. |
| [macos-mcp](macos-mcp/README.md) | Host-pinned MCP/SaaS reads and confirmed writes; pinned scripting and supervised macOS fallback. |
| [babybear](babybear/README.md) | Owner-scoped companion actions, private results and exact-draft approvals. |
| [mindustry](mindustry/README.md) | Single-world/seat game strategies, planning memory and correlated native feedback. |

The Minecraft pack now lives in [CraftMax](https://github.com/softmax-universe/craftmax/tree/main/skills/cogent).

Shared model: `(obs, mem) => act` — fresh observations and advisory strategy memory
produce bounded actions. Concrete APIs differ (some return `{act, mem}`, some
use generators or step executors); read the pack's README before embedding.
Memory, tool results and recalled phrases never confer authority.

`skill-recall.mjs` selects a local strategy using deterministic phrase rules,
not an LLM or dynamic code loading. Phrase syntax and structured parameters are
pack-specific. Runners validate capabilities, arguments and receipts; the trusted
host owns identity, permissions, secrets, consent and actual execution. Offline
simulators do not prove live adapter/device qualification.

From the repository root, no install or network is needed:

```sh
# All four packs, or replace * with one pack name:
node --test skills/*/tests/*.test.mjs
python3 scripts/check_structure.py
python3 scripts/check-assets.py
```
