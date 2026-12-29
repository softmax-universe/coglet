/** Optional data-only inspector tabs. No service or data access belongs here. */
import { el, renderDescriptors } from './descriptors.mjs';

export function createHostTabs(definitions = []) {
  if (!Array.isArray(definitions)) throw new TypeError('inspectorTabs must be an array');
  const keys = new Set(['overview', 'patches', 'memories']);
  const entries = definitions.map(def => {
    if (!def || typeof def.key !== 'string' || !/^[a-z][a-z0-9_-]*$/.test(def.key)
      || keys.has(def.key) || typeof def.label !== 'string' || !def.label.trim()
      || typeof def.render !== 'function' || (def.available !== undefined && typeof def.available !== 'function')) {
      throw new TypeError('Invalid or duplicate inspector tab');
    }
    keys.add(def.key);
    return { ...def };
  });
  let active = null, context = null, destroyed = false;
  function stop() {
    const old = active;
    active = null;
    if (!old) return;
    old.controller.abort();
    old.box.replaceChildren();
    for (const cleanup of old.cleanups) { try { cleanup(); } catch { /* Cleanup cannot break the inspector. */ } }
    old.cleanups.clear();
  }
  function offer(model, nodes, selectionKey) {
    if (destroyed) return [];
    if (!context || context.model !== model || context.selectionKey !== selectionKey) stop();
    context = Object.freeze({ model, nodes: Object.freeze([...nodes]), scope: model?.scope, selectionKey });
    const offered = entries.filter(def => {
      if (!nodes.length) return false;
      try { return !def.available || def.available(context) === true; } catch { return false; }
    });
    if (active && !offered.some(def => def.key === active.key)) stop();
    return offered;
  }
  function show(key, options) {
    const def = entries.find(d => d.key === key);
    if (!def || destroyed) { stop(); return null; }
    if (active?.key === key) return active.box;
    stop();
    const run = { key, box: el('div', { class: 'host-inspector-tab', role: 'tabpanel' }), controller: new AbortController(), cleanups: new Set() };
    active = run;
    run.box.textContent = 'Loading…';
    const current = () => active === run && !destroyed;
    const onCleanup = cleanup => {
      if (typeof cleanup !== 'function') throw new TypeError('Cleanup must be a function');
      if (current()) run.cleanups.add(cleanup);
      else { try { cleanup(); } catch { /* A late registration is disposed immediately. */ } }
    };
    const fail = () => { if (current()) run.box.textContent = 'Host tab failed'; };
    try {
      Promise.resolve(def.render(Object.freeze({ ...context, signal: run.controller.signal, onCleanup })))
        .then(sections => {
          if (!current()) return;
          if (!Array.isArray(sections)) throw new TypeError('Host tab must return descriptors');
          run.box.replaceChildren(renderDescriptors(sections, context.nodes.length === 1 ? context.nodes[0] : { address: '', id: '' }, context.nodes.length === 1 ? options : { ...options, onViewAction: undefined }));
        }).catch(fail);
    } catch { fail(); }
    return run.box;
  }
  return { entries, offer, show, stop, destroy() { destroyed = true; stop(); context = null; } };
}
