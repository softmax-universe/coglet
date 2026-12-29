# Cogent

![The Softmax logo as the router in the middle, joining teal devices (a robot dog with a purple face, a monitor running Blender, a laptop and a phone), two purple factories and two databases. An optimizer has orange pipes: one to the router, one into a database and one to a factory. The pipes to the laptop and the monitor glow and the two devices have a halo: that is where the cogent is present. The rest run on their own.](images/cogent.png)

A **cogent** is one logical agent. It has an **identity**, a **name** and an
**owner**, and it runs as a **collection of coglets** spread over many runtimes.
An **anatomy** specifies the members, their placement, allowed messages,
grants and management relationships. Start with a predefined anatomy. The
runtime runs each program in isolation. The host delivers addressed messages.
An optional router coglet chooses where to forward work.

See [the implementation plan](implementation-plan.md) for contract owners,
current limits and proposed acceptance tests. The illustrations show one
distributed design. Their hub boxes group separately deployable roles.

Hosted cold-path execution (replays, forks, factory gates) targets **CAOS
directly** without an Unforged layer ([docs/plan.md](../plan.md)). There is no
centre: memory, factories and databases are coglets just like Face or the
Blender coglet. The cogent is **present** on a few of them at a time, the ones
it is paying attention to, and the rest run on their own. This is the design,
split into pieces so they can be built in parallel.

Pages: [Coglets and runtime](coglets-and-runtime.md) ·
[App integration](app-integration.md) ·
[The Softmax app](softmax-app.md) ·
[Cognitive architecture](cognitive-architecture.md) ·
[Secrets and adapters](secrets.md) ·
[LLMs on coglets](llms.md)

![Example distributed deployment with local and hosted coglets](diagrams/cogent.svg)

## Implementation and verification map

This checkout map follows the subsystem names and fast checks in the
[loop manifest](../../.repopt/repo-loop.yaml); it is not a new architecture
contract. Commands run from the repository root and require each subsystem's
toolchain (Apple checks require macOS/Swift). Specs remain normative.

| Subsystem | Canonical docs / implementation roots | Fast check (from repository root) |
| --- | --- | --- |
| rust_runtime | [Runtime design](coglets-and-runtime.md) · [crates](../../crates/) | `python3 scripts/check_structure.py && cargo test --locked -p coglet-types -p coglet-fs -p coglet-runtime --lib` |
| wasm_guests | [Coglet design](coglets-and-runtime.md) · [guest SDK](../../sdk/guest-rust/) · [coglets](../../coglets/) | `python3 scripts/check_structure.py && cargo test --locked -p coglet-decision-core -p coglet-guest-rust -p coglet-fast-loop -p coglet-memory -p coglet-surface-rust` |
| conformance | [Plan](../plan.md) · [conformance](../../conformance/) · [codegen](../../codegen/) | `codegen/run --check && python3 scripts/ci/python-tests.py && python3 -m unittest discover -s conformance/tests -v` |
| python_sdk_sim | [App integration](app-integration.md) · [Python SDK](../../sdk/surface-python/) · [simulator](../../sim/) · [console](../../tools/console/) | `(cd sdk/surface-python && uv run --locked pytest -q) && (cd sim && uv run --locked pytest -q)` |
| go_sdk | [App integration](app-integration.md) · [Go SDK](../../sdk/surface-go/) | `(cd sdk/surface-go && go test ./...)` |
| apple_swift | [Softmax app design](softmax-app.md) · [Swift SDK](../../sdk/surface-swift/) · [Face](../../surfaces/face-mac/) · [Softmax app](../../apps/softmax-mac/) | `python3 -m unittest discover -s codegen -p test_swift.py -v && swift test --package-path sdk/surface-swift` |
| spec_docs | [Plan](../plan.md) · [normative specs](../../spec/) · [loop manifest](../../.repopt/repo-loop.yaml) | `python3 scripts/check_structure.py && python3 scripts/check-assets.py && (! command -v repopt >/dev/null 2>&1 \|\| repopt doctor . --quiz)` |
| skills | [Coglet design](coglets-and-runtime.md) · [skill packs](../../skills/) | `python3 -c 'import pathlib,subprocess,sys; files=sorted(str(p) for p in pathlib.Path("skills").rglob("*.test.*") if p.is_file()); sys.exit(subprocess.call(["node","--test",*files]) if files else 0)'` |

Run `python3 scripts/check_architecture_spine.py` to enforce the 2,000-line
spine cap, one map row per manifest subsystem, existing local map targets and
matching fast-check text. It does not execute those commands or validate general
Markdown/anchors; the offline documentation check remains responsible for those.

## Adapter

An adapter is an interface that an app exposes: whatever **observations**,
**events** and **actions** the app's developer chooses to offer.

**What it does.** It is the boundary between an app and a cogent. It **reports**
what happens in the app, **carries out** what coglets ask for, and **decides
what is allowed**. Without it an agent would have unscoped control of the app. A
developer usually builds it as a mod, an add-on or an extension, and an app can
have more than one: for example one for its UI and one for a player.

**Example.** One app can offer several adapters, each a different scope of
control. A text editor might have three:

| Adapter | What it lets a coglet do | What it lets a coglet see |
|---|---|---|
| Document | Read and edit one granted document. | The contents and revision of that document. |
| Workspace | Organize files in the granted workspace. | The workspace index and file metadata. |
| UI | Make panels and other controls, and modify the user interface. | What the user does with them. |

![An editor offers three adapters. Each coglet uses more than one of them, and each adapter can serve more than one coglet.](diagrams/adapters.svg)

*Coglets and adapters are many-to-many. The editor assistant and the face both
use the UI and document adapters; the organizer uses the document and workspace
adapters; the document adapter serves all three.*

The relationship runs both ways: a coglet can be granted several adapters, and
an adapter can be granted to several coglets.

A coglet granted only the document adapter can edit that document and nothing more.
A coglet granted the workspace adapter can organize the granted files. The developer decides
which adapters exist, and each one is granted separately.

**Interfaces.**

```idl
Adapter
  capabilities()
      List the events, observations and actions it offers.
  grants()
      Say which coglet may use which of them. Only the adapter can grant.
  observe(Read) -> ReadReply
      Return a snapshot of something in the app.
  act(Act) -> Accept
      Do something in the app, or refuse. As narrow as "move the player" or as broad as
      "run this script", whichever the developer chose to offer.
```

**Messages.**

| It generates | It processes |
|---|---|
| Events: things that happened in the app | Actions from coglets |
| An accept or a refusal for each action, then one outcome | Read requests |
| Its capability list and its grants | |
| A notice when its off-switch is pulled | |

**Capability-granted boundary.** Inside a runtime, an adapter is exposed
through the runtime's adapter protocol and capability grants. A coglet granted
it sees the tools and events it offers, stages actions at step commit, and
receives each outcome in a subsequent input. Secrets stay in the adapter.
Detail: [Secrets and adapters](secrets.md#adapters-as-mounts).

Detail: [App integration](app-integration.md#adapter).

## Coglet

A coglet is a **policy**, a **memory**, an **event loop** and **capabilities**.
It handles events, and it has a **manage port** for receiving patches and
streaming logs to its manager.

**What it does.** It does one job: being the face, driving one app, running the
factory. It waits for events, and for each one decides what to do using its
policy and its memory. It is a generalization of a game policy script: a
tree of files where a policy is one file, and `handle(event)` for many kinds of
event where a policy has only `step()`.

The policy is whatever decides what the coglet does: **symbolic code**, **LLM
prompts** and **skills**, or any mix of them. A patch can change any of it. The code part can be
in any language its runtime supports.

A coglet can use several adapters at once, and several coglets can use the same
one. On a robot, both the face and the controller use the camera.

**Isolated identity and filesystem.** Each coglet has its own identity key,
grants, and private virtual filesystem (`/code`, `/data`, `/logs`), with state
hashed as a SHA-256 Git tree ID ([ADR-0035](../adr/0035-state-hash-git-tree-id.md))
and updated between steps via signed `manage.patch` files
([ADR-0031](../adr/0031-manage-port-and-filesystem-patches.md)). It sees nothing
of other coglets' files unless explicitly granted. **Skills arrive by patch**: a
new skill is a signed patch applied to `/code/skills/` between steps. (The
earlier proposal to store coglets as Unforged Git refs was dropped on
2026-12-01; see [docs/plan.md](../plan.md).)

![A coglet in the middle, with the apps it uses through adapters on the left, the capabilities its runtime provides below, and its manager on the right, sending patches and receiving logs.](diagrams/coglet.svg)

*The coglet in the middle. Apps and hardware, reached through adapters, on the
left. What the runtime provides below. Its manager on the right, with patches
coming in and logs going out.*

**Capabilities.** A capability is anything a coglet is allowed to use. Some come
from **adapters** and some from the **runtime** itself. A coglet names the ones it
wants when it registers, and can use only those.

**Interfaces.**

```idl
Coglet
  -- front end

  register(Manifest)
      Declare the capabilities it wants: events to subscribe to, actions it needs.
  handle(event)
      Process an event, or a small batch of them.

  -- manage port, to its manager

  patch(change)
      Receive a patch to its policy: code, prompts or skills. This is how it learns.
  tail_log()
      Stream its log to its manager.
```

**Messages.**

| It generates | It processes |
|---|---|
| Actions on an adapter | Events from the adapters it subscribed to |
| Messages to other coglets | Messages from other coglets |
| Requests to a model | Replies from a model |
| Timers, and log lines for its manager | Timer wakes, the outcome of each action it asked for, and patches from its manager |

Detail: [Anatomy of a coglet](coglets-and-runtime.md#anatomy-of-a-coglet).

### Kinds of coglet

Coglets fall into **four canonical types** plus **three relational patterns**
(aligned with the [Softmax Coglets & Cogents architecture primer](https://github.com/softmax-universe/cogarch)
at [cogs.nexus.softmax.com](https://cogs.nexus.softmax.com/)). Concrete
implementations specialize these types; a kind fixes the messages a coglet
provides and calls, and a patch can swap one implementation for another.

| Canonical type | Role | Concrete specializations in this design |
|---|---|---|
| [Router](#router) | Filters or fans out incoming work to allowed destinations. | An attending router can hold presence. |
| **Interface** | Transcodes between an external **Adapter** (or another protocol/namespace) and coglet messages. *(An [Adapter](#adapter) itself is not a coglet: it is the trusted host boundary that holds secrets, enforces grants, and owns the kill switch.)* | [Face](#face) (`FaceCoglet`), **App coglet**, **Controller** (hardware actuator/sensor driver). |
| [Factory](cognitive-architecture.md#factorycoglet) | Compiles descriptions/tickets into usable artifacts and candidate `/code` patches; replies to caller rather than forwarding. | `FactoryCoglet` (code & skill builds). |
| [Memory](cognitive-architecture.md#memorycoglet) / **Database** | **Memory** provides dereference & lookup (key, path, hash, tag, or embedding retrieval — no query compiler); **Database** compiles and executes declarative queries (SQL/OLAP/joins). Both reply to caller rather than forwarding. | `MemoryCoglet` (hub context & lookup memory); structured SQL/record `Database` stores (`spec/capabilities/database.md`). |

**Relational patterns** describe how coglets wire together:

- **Optimizer** — watches a target coglet's logs/state (`tail_log`, `read_state`) and updates it through its manage port (`patch`). An anatomy can include two speeds of optimizer: a fast **Journalist** (updates hub memory and routing context from routed traffic) and a slow **Code Optimizer** (files `Factory` tickets and applies signed `/code` patches).
- **Reporter (Mirror)** — observes a coglet or hub through explicitly granted read-only state/log views (never ambient filesystem access) and produces summaries or diagnostics.
- **Ownership** — a manager or owner inspects and patches an owned coglet's policy/state through its manage port, subject to per-operation grants.

## Runtime

A runtime supports running a set of coglets. It hosts each coglet's isolated
filesystem and journal (`coglet-fs` + durable WAL on devices; `coglet-hub`
SQLite + SHA-256 CAS on routers; direct **CAOS** workers for hosted cold-path
replays, forks, and factory gates), and manages **routing events**, **executing
the coglet code**, and **providing and managing capabilities**.

**What it does.** It loads each coglet and runs its event loop. It **delivers events** to the coglets that subscribed to them, and **carries
what a coglet asks for** to the right place: an adapter, another coglet, a
model. It also serves each
coglet's manage port, so the coglet's own code never has to. It registers each
adapter it connects to for the coglets granted to use it, and it can be
connected to several adapters at once.

**Any app can host a runtime**, by embedding it or by running `cogletd` beside
it: a game, Blender, a browser, a phone app, or the [Softmax app](softmax-app.md),
which is one host among many. A runtime can also run on a server or on Softmax
infrastructure.

![Two runtimes joined by their routers. Each hosts isolated coglet filesystems and journals, connects adapters for granted coglets, and has pluggable execution engines and capabilities it provides, such as a database, a key-value store and random numbers. Messages pass between coglets inside a runtime and between runtimes through their routers.](diagrams/runtime.svg)

*Two runtimes whose routers peer. Each hosts its coglets' isolated filesystems
and connects adapters for granted coglets. Each coglet has the colour of the
engine it runs on, and the arrows down show which of the runtime's capabilities
it uses.*

**Execution engines.** A runtime may have several execution engines, one for
each language a policy's code can be written in: for example BASIC, WASM,
JavaScript, Java and Python. Engines are pluggable, so two runtimes need not
offer the same set. A coglet's policy picks the engine; everything else about
the coglet stays the same.

An LLM is not an engine. It is a capability: a policy that relies on prompts
and skills runs on one of these engines and calls the LLM capability.

**Capabilities.** A runtime also provides capabilities of its own to the
coglets it runs: for example a database, a key-value store, a random number
generator, an LLM and a GPU. Like engines, these can differ from one runtime to the
next.

**Routing.** See [delivery and addressing](coglets-and-runtime.md#messages-between-coglets).
The host checks each hop, including sends by a router coglet.

**Interfaces.**

```idl
Runtime
  run(coglet)
      Load a coglet with its isolated filesystem and run its event loop.
  stop(coglet)
  connect(adapter)
      Open a link to an adapter, learn its capabilities and grants, and expose
      it to granted coglets.
  join(cogent)
      Bind the configured members and permitted routes (design operation).
```

**Messages.**

| It generates | It processes |
|---|---|
| Timer wakes | Everything passing between its coglets and its adapters |
| A rejection after dispatch | Local messages addressed to configured members |
| Health reports | Authorized management requests |

Detail: [Coglets and runtime](coglets-and-runtime.md#runtime).

**Rules.**

- Coglets never connect to each other directly; the runtime and its router carry
  every message.
- Staged actions report outcomes asynchronously. Local ABI calls can return within a step.
- An adapter has the final say over its own app or hardware.
- Latency-sensitive work, such as voice, stays on the local runtime.

## Router

A **router coglet** is an ordinary program with a policy for choosing recipients.
For example, A can send one observation to R. R can filter it and emit separate
messages to X and Y. Each send can succeed or fail independently. If A already
knows X, it can address X without involving R. No guest opens a peer socket.

The anatomy assigns R an owner and lifetime. Adding a subscriber grants no
right to patch R. Removing X leaves R and Y in place until the operator
changes the anatomy. R can have its own optimizer. See the
[attention example](cognitive-architecture.md#routercoglet).

## Hub

The **host router** or **hub** carries traffic and enforces authority. The
[router protocol](../../spec/hub-protocol.md) uses `hub.*` for this role.
The [event router](../TERMINOLOGY.md#event-router) dispatches runtime events.
Neither requires a policy guest to run. The native service in
[`coglet-hub`](../../crates/coglet-hub/) has no guest manage port.

Older diagrams call the whole collection of delivery, attention and optimization
a hub. Read “hub’s router” as the host for transport and as the attending
coglet for policy. An optimizer needs separate authority to request an update.
The runtime validates and applies it.

## Face

Face is the coglet the user deals with. It **listens to gestures and voice** and
**records the screen**, with the user's permission and within its adapter's
grants, so it knows what the user is doing and pointing at.

It can **drive an app a little**, for small and obvious things, but mostly it
**asks the right coglet** to act: it sends a `UserIntent` to the app coglet for
the app in question, through host delivery, and tells the user what happened.

Detail: [FaceCoglet](cognitive-architecture.md#facecoglet).

## Cogent

A cogent has an owner and an identity. Its public address acts as a front door
to a configured group. In the local namespace the group address selects a
route. It need not name an extra guest. Naming a member conveys no authority.
Private children remain behind their owner. Global names and placement across
peers are design goals. The [local contract](../../spec/cogent-namespace.md)
defines what resolves now.

For example, a device may run Face and app controllers while a hosted runtime
runs memory and a factory. This arrangement requires a supported transport
between the two.

Not everything it connects to is a device the user owns. Games hosted in the
Softmax Universe, such as Paintbot, GOTA and PudgeWars, have adapters too, and
the cogent runs coglets for them in the same way.

All of these are equally part of the cogent. A coglet runs where it makes
sense: on the device, where the microphone or the app is and latency matters,
or on a hosted runtime, where there is compute and storage. Changing placement requires a compatible host, grants and state transfer.

### Presence

The cogent is **present** on a few coglets at a time. Presence is attention:
what a present coglet sends to the cogent reaches a router as it happens,
and the cogent answers within that coglet's latency budget. Usually that is
Face on the device the user is using and the app coglet for the app they are
working in.

Every other coglet runs **autonomously**, on its own policy and memory. What it
sends the cogent on its own initiative is held and delivered in a **check-in**
every few minutes; answers to the cogent's own calls are never held. The cogent
manages it now and then through its manage port: reading its status and logs,
and patching it. A coglet that needs the cogent sooner asks for attention, and
the router decides.

Presence changes no grant and starts or stops nothing. It only says where the
cogent is looking.

```idl
Router
  presence.get() -> Presence
  presence.set(PresenceChange) -> Presence
      Granted by default to the attending router and to the owner.
  presence.request(PresenceRequest)
      Any coglet, usually an absent one, asks for attention.
  presence.changed(Presence)
      Tells subscribers, and every coglet that entered or left presence.
  presence.check_in(CheckIn)
      Delivers what an absent coglet held for the cogent, at the cadence the router set.
```

Detail and rules: [ADR-0036](../adr/0036-distributed-cogent-and-presence.md);
the attention is a router since [ADR-0040](../adr/0040-hubs-and-coglets-on-unforged.md).

## A request, end to end

"Make me a torus", said by a user who has only Blender installed, when the
Blender coglet does not yet know how.

![A spoken request goes from Face to the Blender coglet, which asks for help; Face files a feature request, the factory builds a patch, and the cogent applies it.](diagrams/turn.svg)

*The first two steps are the whole flow when the app coglet already knows
what to do. The rest is how it learns. Face and the Blender coglet are present;
the router, optimizer, memory and factory are wherever they run.*

1. The user holds push-to-talk and speaks. Face gets the voice event, the
   transcript and what is on screen, decides the request is for Blender (or
   asks), sends the Blender coglet a `UserIntent` and says "On it."
2. The Blender coglet looks in its skill library. If it knows how, it acts
   through the Blender adapter and reports `done`.
3. If it does not, it reports `needs_help`. Face tells the user, asks for an
   explanation or a demonstration, and captures the answer and its context.
4. Face sends a `FeatureRequest` to the attending router.
5. The router checks memory for whether the cogent already knows how, finds
   nothing, and hands the request to the configured **optimizer**, which files a
   ticket (`ticket.submit`) with the factory.
6. The factory writes the new skill, tests it against a local Blender
   simulator, and returns the patch in its ticket result to the optimizer.
7. The **optimizer** applies the patch to the Blender coglet (`patch` on its
   manage port, enforced by the host): a signed `manage.patch` applied to
   `/code/skills/` between steps, which is how skills arrive. The router sends a
   `FeatureUpdate` to Face, which tells the user it can now draw tori.

**Ownership (decided 2026-12-01):** The **optimizer** files tickets with the
factory and applies (or rolls back) the resulting patches through the manage
port. The **router** stays focused on real-time fast-loop routing, presence and forwarding requests.
