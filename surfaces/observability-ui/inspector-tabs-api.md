# Host inspector tabs

Pass an optional `inspectorTabs` array to `createObservabilityUI(container, options)`.
Omitting it (or passing `[]`) keeps the existing Overview, Patches and Memories
inspector unchanged. Tabs extend that inspector, not a second panel. Built-ins
remain first and use their existing availability rules.

```js
const ui = createObservabilityUI(container, {
  inspectorTabs: [{
    key: 'details',
    label: 'Host details',
    available: ({ nodes }) => nodes.length === 1,
    async render({ nodes, scope, signal, onCleanup }) {
      const subscription = subscribeToDetails(nodes[0].address);
      onCleanup(() => subscription.close());
      const details = await readDetails(scope, nodes[0].address, { signal });
      return [{ type: 'kv', title: 'Details', items: [['State', details.state]] }];
    },
  }],
});
```

`subscribeToDetails` and `readDetails` above are host-owned functions, not exports.
No host-specific service, credentials or data access belongs in this component.

## Definitions and context

The array is copied at construction. Each entry requires a stable unique `key`,
a nonblank string `label`, and a `render` function. Keys match
`[a-z][a-z0-9_-]*`; `overview`, `patches` and `memories` are reserved. Invalid
entries and collisions throw `TypeError` before panel DOM is mounted. To replace
definitions, destroy and recreate the UI; mutating the original array has no effect.

Optional synchronous `available(context)` must return `true` to offer the tab.
Without it, any nonempty selection is allowed, including multiple nodes. Throwing
or returning anything else hides the tab. Availability is checked on every panel
update, including a same-selection update. It must be side-effect free.

Both functions receive `{ model, nodes, scope, selectionKey }`: the normalized
model, the selected normalized nodes (missing IDs excluded), model scope and an
opaque selection identity. The context and node array are frozen; model and node
objects are borrowed read-only, not cloned. Do not mutate them.

`render` additionally receives an `AbortSignal` and `onCleanup(fn)`. It runs lazily
when selected and returns an array (or promise of an array) of the existing safe
`kv`, `pills`, `table`, `sparkline`, `metrics` or `action` descriptors described in
[README](README.md). DOM nodes, HTML and URLs are not rendering APIs. Labels and
descriptor data are rendered as text, never HTML. Single-node symbolic actions use
the existing `onViewAction(address, id)` callback; multi-selection actions are
disabled because they have no single target.

## Lifetime, failure and focus

Content is kept across redraws of the same model object and selection. Switching
away, losing availability, replacing the model object (even with equivalent data),
changing selection or scope, clearing/resetting the UI, calling `dropAnswers`, or
destroying it aborts the signal and invokes registered cleanup functions once.
Register each resource's cleanup as soon as it is created. Late registrations run
immediately after retirement. Cleanup errors are isolated. Hosts should honor the
signal, but a late result or failure is refused even when they do not.

Pending content says `Loading…`; rejected, thrown or non-array results say
`Host tab failed`, without exposing error details. Switching away and back retries.
The shared renderer ignores malformed individual descriptors as before.

Tabs retain roving tabindex, selected state and Left/Right (wrapping), Home and End
navigation over available tabs. A vanished selected tab returns to Overview. Focus
inside the removed tab falls back to Overview's tab, or to the inspector heading
when no alternate tabs remain; focus elsewhere is not stolen.
