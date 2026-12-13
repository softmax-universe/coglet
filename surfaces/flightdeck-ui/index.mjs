import {MEMORY_TABS, LAYERS, list, object, label, ms, health, taskStatus, busPayload, HistoryRing, latencySummary, memoryRows} from './model.mjs';
export {HistoryRing, latencySummary, busPayload, taskStatus} from './model.mjs';

let serial = 0;
// Mount once; update with read-only projections. Apps own transport and authorization.
export function createFlightdeck(root, options = {}) {
  const doc = root.ownerDocument, win = doc.defaultView;
  const prefix = `flightdeck-${++serial}`, namespace = options.storageKey ?? 'flightdeck';
  let storage;
  try { storage = options.storage ?? win.localStorage; } catch { /* sandbox/private mode */ }
  const load = (key, fallback) => {
    try { const value = storage?.getItem(`${namespace}.${key}`); return value == null ? fallback : JSON.parse(value); }
    catch { return fallback; }
  };
  const save = (key, value) => { try { storage?.setItem(`${namespace}.${key}`, JSON.stringify(value)); } catch { /* optional */ } };
  const make = (tag, text, cls) => {
    const node = doc.createElement(tag);
    if (text != null) node.textContent = String(text);
    if (cls) node.className = cls;
    return node;
  };
  const svg = (tag, attrs = {}) => {
    const node = doc.createElementNS('http://www.w3.org/2000/svg', tag);
    for (const [key, value] of Object.entries(attrs)) node.setAttribute(key, String(value));
    return node;
  };
  const icon = kind => {
    const node = svg('svg', {viewBox: '0 0 24 24', width: 16, height: 16, 'aria-hidden': 'true', class: `fd-icon fd-${kind}`});
    node.append(svg('path', {d: kind === 'copy' ? 'M9 9h11v12H9z M5 15H3V3h12v2' : 'M16 16l5 5 M18 10a8 8 0 1 1-16 0 8 8 0 0 1 16 0',
      fill: 'none', stroke: 'currentColor', 'stroke-width': 1.6}));
    return node;
  };
  const button = (text, action, cls) => {
    const node = make('button', text, cls); node.type = 'button'; node.addEventListener('click', action); return node;
  };
  const copy = value => {
    const node = button(null, async () => {
      try {
        await (options.clipboard ?? win.navigator.clipboard).writeText(JSON.stringify(value ?? null, null, 2));
        node.setAttribute('aria-label', 'Copied');
      } catch { node.setAttribute('aria-label', 'Copy unavailable'); }
    }, 'fd-copy');
    node.title = 'Copy JSON'; node.setAttribute('aria-label', 'Copy JSON'); node.append(icon('copy')); return node;
  };
  function structured(value, depth = 0) {
    if (typeof value === 'string' && /^\s*[\[{]/.test(value)) { try { value = JSON.parse(value); } catch { /* prose */ } }
    if (value == null || typeof value !== 'object') return make('span', label(value), 'fd-prose');
    if (depth > 12) return make('span', 'Nested value (use Copy JSON)');
    const node = make(Array.isArray(value) ? 'ol' : 'dl', null, 'fd-fields');
    for (const [key, item] of Object.entries(value)) {
      if (item == null) continue;
      if (!Array.isArray(value)) node.append(make('dt', key.replaceAll('_', ' ')));
      const cell = make(Array.isArray(value) ? 'li' : 'dd'); cell.append(structured(item, depth + 1)); node.append(cell);
    }
    if (!node.children.length) node.append(make('span', 'No entries', 'fd-empty'));
    return node;
  }
  const history = new HistoryRing(), timings = new HistoryRing();
  let state = {}, selected = null, destroyed = false;
  const shell = make('div', null, 'flightdeck'), panels = new Map();
  root.append(shell);
  function panel(id, title) {
    const section = make('section', null, 'fd-panel'); section.dataset.panel = id;
    const body = make('div', null, 'fd-body'); body.id = `${prefix}-${id}`;
    const toggle = button(title, () => { setOpen(body.hidden); save(`panel.${id}`, !body.hidden); }, 'fd-disclosure');
    toggle.setAttribute('aria-controls', body.id);
    const setOpen = open => { body.hidden = !open; toggle.setAttribute('aria-expanded', String(open)); };
    setOpen(load(`panel.${id}`, true) === true);
    section.append(toggle, body); shell.append(section); panels.set(id, body); return body;
  }
  const bus = panel('bus', 'Coglets & Bus');
  const topology = make('div', null, 'fd-topology'), inspector = make('div', null, 'fd-coglet-inspector'), events = make('div', null, 'fd-events');
  bus.append(topology, inspector, events);
  const memory = panel('memory', 'Memory');
  const searchTools = make('div', null, 'fd-search-tools'), searchBox = make('div');
  const query = make('input'); query.type = 'search'; query.setAttribute('aria-label', 'Search memory');
  searchBox.id = `${prefix}-search`; searchBox.hidden = true; searchBox.append(query);
  const search = button(null, () => { searchBox.hidden = !searchBox.hidden; search.setAttribute('aria-expanded', String(!searchBox.hidden)); if (!searchBox.hidden) query.focus(); });
  search.setAttribute('aria-label', 'Search memory'); search.setAttribute('aria-controls', searchBox.id); search.setAttribute('aria-expanded', 'false'); search.append(icon('search'));
  searchTools.append(search, searchBox);
  const tabs = make('div', null, 'fd-tabs'); tabs.setAttribute('role', 'tablist'); tabs.setAttribute('aria-label', 'Memory');
  const panes = new Map(), tabButtons = new Map();
  let activeTab = load('memory.tab', 'Timeline'); if (!MEMORY_TABS.includes(activeTab)) activeTab = 'Timeline';
  function showTab(tab) {
    activeTab = tab; save('memory.tab', tab);
    for (const name of MEMORY_TABS) {
      panes.get(name).hidden = name !== tab; tabButtons.get(name).setAttribute('aria-selected', String(name === tab));
      tabButtons.get(name).tabIndex = name === tab ? 0 : -1;
    }
  }
  memory.append(searchTools, tabs);
  for (const [i, name] of MEMORY_TABS.entries()) {
    const tab = button(name, () => showTab(name)); tab.id = `${prefix}-tab-${name}`; tab.setAttribute('role', 'tab');
    const pane = make('div', null, 'fd-memory-pane'); pane.id = `${prefix}-memory-${name}`; pane.setAttribute('role', 'tabpanel');
    pane.setAttribute('aria-labelledby', tab.id); tab.setAttribute('aria-controls', pane.id);
    tab.addEventListener('keydown', event => {
      const next = event.key === 'ArrowRight' ? (i + 1) % 5 : event.key === 'ArrowLeft' ? (i + 4) % 5 : event.key === 'Home' ? 0 : event.key === 'End' ? 4 : null;
      if (next == null) return; event.preventDefault(); showTab(MEMORY_TABS[next]); tabButtons.get(MEMORY_TABS[next]).focus();
    });
    panes.set(name, pane); tabButtons.set(name, tab); tabs.append(tab); memory.append(pane);
  }
  showTab(activeTab);
  const slow = panel('slow', 'Slow Prompt'), fast = panel('fast', 'Fast Concierge');
  const work = panel('work', 'Work'), factory = panel('factory', 'Factory'), chat = panel('chat', 'Chat');
  const footer = make('footer', null, 'fd-latency'); footer.setAttribute('aria-label', 'Rolling turn latency'); shell.append(footer);

  // Reconcile stable identities, not positions: inserting a skill must not move focus.
  function repaint(target, paint) {
    const focus = doc.activeElement?.closest?.('[data-focus-key]')?.dataset.focusKey;
    const focusedHere = target.contains(doc.activeElement), scroll = [target.scrollTop, target.scrollLeft];
    const open = new Map([...target.querySelectorAll('details[data-key]')].map(node => [node.dataset.key, node.open]));
    paint();
    for (const node of target.querySelectorAll('details[data-key]')) if (open.has(node.dataset.key)) node.open = open.get(node.dataset.key);
    if (focusedHere) [...target.querySelectorAll('[data-focus-key]')].find(node => node.dataset.focusKey === focus)?.focus({preventScroll: true});
    [target.scrollTop, target.scrollLeft] = scroll;
  }
  function detail(title, value, key, original = value) {
    const row = make('details'); row.dataset.key = key; row.open = false;
    const summary = make('summary', title); summary.dataset.focusKey = `summary:${key}`;
    const copyButton = copy(original); copyButton.dataset.focusKey = `copy:${key}`;
    row.append(summary, copyButton, structured(value)); return row;
  }
  function spark(series, name) {
    const chart = svg('svg', {viewBox: '0 0 100 20', width: 100, height: 20, role: 'img', 'aria-label': name, class: 'fd-spark'});
    const values = list(series).slice(-32), peak = Math.max(1, ...values.map(item => Number(item.ms) || 0));
    values.forEach((item, i) => chart.append(svg('line', {x1: 2 + i * 96 / Math.max(1, values.length - 1), x2: 2 + i * 96 / Math.max(1, values.length - 1),
      y1: 19, y2: 18 - 16 * (Number(item.ms) || 0) / peak, class: item.error ? 'fd-error' : 'fd-healthy'})));
    return chart;
  }
  function renderBus() {
    const coglets = list(state.coglets), rows = list(state.events);
    if (!coglets.some(item => (item.id ?? item.name) === selected)) selected = null;
    repaint(topology, () => {
      const chart = svg('svg', {viewBox: `0 0 420 ${Math.max(70, Math.ceil(coglets.length / 3) * 64 + 20)}`, role: 'group', 'aria-label': 'FSF coglet topology'});
      const coords = new Map(coglets.map((item, i) => [item.id ?? item.name, [72 + i % 3 * 138, 30 + Math.floor(i / 3) * 64]]));
      for (const edge of list(state.edges)) {
        const a = coords.get(edge.from), b = coords.get(edge.to); if (!a || !b) continue;
        chart.append(svg('line', {x1: a[0], y1: a[1], x2: b[0], y2: b[1], class: 'fd-edge'}));
      }
      coglets.forEach(item => {
        const id = item.id ?? item.name, [x, y] = coords.get(id);
        const node = svg('g', {role: 'button', tabindex: 0, 'aria-label': `${item.name ?? id}: ${item.health ?? item.status ?? 'unknown'}`,
          'aria-pressed': String(id === selected), 'data-health': health(item), 'data-focus-key': `coglet:${id}`, class: 'fd-node'});
        const title = svg('title'); title.textContent = item.name ?? id;
        const text = svg('text', {x: x - 47, y: y + 4}); text.textContent = String(item.name ?? id).slice(0, 18);
        node.append(title, svg('rect', {x: x - 65, y: y - 15, width: 130, height: 30, rx: 5}), svg('circle', {cx: x - 56, cy: y, r: 3}), text);
        const select = () => { selected = id === selected ? null : id; renderBus(); };
        node.addEventListener('click', select); node.addEventListener('keydown', event => { if (['Enter', ' '].includes(event.key)) { event.preventDefault(); select(); } }); chart.append(node);
      });
      topology.replaceChildren(chart);
      if (!coglets.length) topology.append(make('p', 'No coglets reported', 'fd-empty'));
    });
    repaint(inspector, () => {
      inspector.replaceChildren(); const item = coglets.find(row => (row.id ?? row.name) === selected); if (!item) return;
      const internal = object(item.internal), line = make('div', null, 'fd-coglet-line'); line.dataset.health = health(item);
      line.append(make('strong', item.name ?? item.id), make('span', item.health ?? item.status ?? 'unknown'), make('span', `${item.calls ?? 0} calls`),
        make('span', `${item.errors ?? 0} errors`), make('span', `p95 ${ms(item.p95_ms)}`), spark(item.inbox ?? internal.inbox, 'Inbox latency'), spark(item.outbox ?? internal.outbox, 'Outbox latency'), copy(item));
      inspector.append(line, detail('All fields', item, `coglet:${selected}`));
    });
    repaint(events, () => events.replaceChildren(...rows.slice(-100).reverse().map((entry, i) =>
      // Copy preserves the original SSE envelope even though display is unwrapped.
      detail(entry.type ?? entry.kind ?? 'Event', busPayload(entry), `event:${entry.id ?? i}`, entry))));
  }
  function filterMemory() {
    const text = query.value.trim().toLocaleLowerCase();
    for (const pane of panes.values()) for (const row of pane.querySelectorAll('[data-memory-entry]')) row.hidden = !!text && !row.textContent.toLocaleLowerCase().includes(text);
  }
  query.addEventListener('input', filterMemory);
  function renderMemory() {
    for (const [name, pane] of panes) repaint(pane, () => {
      const rows = memoryRows(state.memory, name); pane.replaceChildren();
      if (name === 'Profile') pane.append(make('h3', 'Requests & outcomes'));
      if (!rows?.length) pane.append(make('p', rows == null ? 'Memory unavailable' : 'No entries yet', 'fd-empty'));
      for (const row of rows ?? []) {
        const node = detail(`${row.group ? row.group + ' · ' : ''}${row.title}`, row.value, `memory:${name}:${row.key}`);
        node.dataset.memoryEntry = 'true'; if (name === 'Skills') node.classList.add('fd-skill'); pane.append(node);
      }
    });
    filterMemory();
  }
  function renderPrompt(target, prompt, kind) {
    repaint(target, () => {
      const layers = list(prompt?.layers); target.replaceChildren();
      for (const id of LAYERS) {
        const layer = layers.find(item => item.id === id);
        const row = detail(`${id} · ${layer?.title ?? 'Not observed'}`, layer?.available === false ? {reason: layer.reason ?? 'Unavailable'} : layer ?? {available: false}, `${kind}:${id}`);
        target.append(row);
      }
    });
  }
  function renderTasks(target, tasks, kind) {
    repaint(target, () => {
      target.replaceChildren();
      for (const task of list(tasks)) {
        const status = taskStatus(task), row = detail(`${task.title ?? task.id} · ${status.text}`, task, `${kind}:${task.id ?? task.title}`);
        row.dataset.status = status.text; row.dataset.tone = status.tone; target.append(row);
      }
      if (!target.children.length) target.append(make('p', 'No work reported', 'fd-empty'));
    });
  }
  function update(snapshot = {}) {
    if (destroyed) throw new Error('Flightdeck is destroyed');
    // The host must change scope when owner/helper authority changes, not just the display name.
    if ('scope' in snapshot && snapshot.scope !== state.scope) { history.clear(); timings.clear(); selected = null; state = {}; }
    state = {...state, ...snapshot}; history.append(snapshot.messages); timings.append(snapshot.latency);
    renderBus(); renderMemory(); renderPrompt(slow, state.slow, 'slow'); renderPrompt(fast, state.fast, 'fast');
    renderTasks(work, state.work, 'work'); renderTasks(factory, state.factory, 'factory');
    repaint(chat, () => chat.replaceChildren(...history.snapshot().map((message, i) => {
      const row = make('article', null, 'fd-message'); row.dataset.messageId = message.id ?? i;
      row.append(make('b', message.role ?? 'message'), make('p', message.text ?? message.content ?? ''), copy(message)); return row;
    })));
    const timing = latencySummary(timings.snapshot());
    footer.textContent = `Ack ${ms(timing.ack)} / Reply ${ms(timing.reply)} / p50–p95 ${ms(timing.p50)}–${ms(timing.p95)} · ${timing.count} replies`;
  }
  update();
  return {update, history: () => history.snapshot(), destroy() { shell.remove(); history.clear(); timings.clear(); state = {}; destroyed = true; }};
}
