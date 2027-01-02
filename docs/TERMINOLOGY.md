# Terminology

One place for the words the design pages and specs share. Each entry is a short
reminder; the linked page is the full definition and wins if the two differ.
Use these words in new prose. A word that only one document needs is defined in
that document, not here.

Existing identifiers keep their older words, and the rename that
[ADR-0020](adr/0020-vocabulary.md) planned for them is dropped or deferred (see the
[plan](plan.md)). Use the prose words in new APIs too.

| In identifiers | In prose |
|---|---|
| `surface` | adapter |
| `hub` (as in `hub.*`, `coglet-hub`) | host router (delivery) |
| `device` (as a protocol peer) | runtime |

## Parts

### cogent

One logical agent, with an identity, a name and an owner, that runs as a
collection of coglets over many runtimes. See the
[cogent design](cogent-design/README.md#cogent).

### coglet

A policy, a memory, an event loop and capabilities. It does one job. See
[Coglet](cogent-design/README.md#coglet).

### runtime

What hosts a set of coglets: it runs their code, delivers events and provides
capabilities. See [Runtime](cogent-design/README.md#runtime). As a protocol
peer, say runtime; "device" means the physical machine.

### adapter

The interface an app or a piece of hardware exposes. It decides what coglets may
do there. See [Adapter](cogent-design/README.md#adapter).

### router

In the protocols, the host router enforces delivery. A **router coglet**
chooses recipients as application policy. See [Router](cogent-design/README.md#router).

### event router

The runtime's own dispatcher, which orders and delivers events. It is not the
router. See [ADR-0020](adr/0020-vocabulary.md#stage-1-words-this-adrs-pr).

### hub

The host delivery and control service. Older diagrams group the service,
router coglet and optimizers under one label. See [Hub](cogent-design/README.md#hub).

### optimizer

A coglet that watches another coglet's logs and state and updates it through its
manage port. See [Kinds of coglet](cogent-design/README.md#kinds-of-coglet).

## Interfaces

### manage port

How a coglet's manager patches, inspects and pauses it. It replaces "debug port"
and "back channel". See
[ADR-0031](adr/0031-manage-port-and-filesystem-patches.md#1-one-name-manage).

### message

A call from one coglet to another. It replaces "service call". See
[ADR-0020](adr/0020-vocabulary.md#decision).

### capability

Anything a coglet is allowed to use, from an adapter or from the runtime. See
[Coglet](cogent-design/README.md#coglet).

### manifest

What a coglet declares when it registers: the events it subscribes to, the
capabilities it needs, what it must own alone, and its budgets. See
[Registering: the manifest](cogent-design/coglets-and-runtime.md#registering-the-manifest).

### presence

Which few coglets the cogent is paying attention to right now. It changes no
grant and starts or stops nothing. See
[Presence](cogent-design/README.md#presence).
