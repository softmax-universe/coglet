/**
 * Floating side panel & Find dialog:
 * - Minimized-by-default <details> I/O Contract & Schemas (IN / RESP / ALARM)
 * - Standard Metrics (Sparklines <-> hover-crosshair Graph across 5m|1h|6h|24h)
 * - Filterable Events (All|Signals|Exceptions|Patches) & Logs (WARN only + text)
 * Zero innerHTML for data — DOM nodes + textContent only.
 */

import { TIME_RANGES, aggregateTelemetry, normalizeMemories, fmtRate, safeHexColor, failedBelow } from './model.mjs';
import { COLUMNS, NO_ROLE, bytes, clock, short } from './rows.mjs';

const SVG_NS = 'http://www.w3.org/2000/svg';
const el = (tag, attrs = {}, text) => {
  const n = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (k === 'class') n.className = v;
    else n.setAttribute(k, String(v));
  }
  if (text !== undefined) n.textContent = text;
  return n;
};
const sEl = (tag, attrs = {}, text) => {
  const n = document.createElementNS(SVG_NS, tag);
  for (const [k, v] of Object.entries(attrs)) n.setAttribute(k, String(v));
  if (text !== undefined) n.textContent = text;
  return n;
};

// The class draws the state, aria-pressed tells it to screen readers.
export const setPressed = (b, on) => { b.classList.toggle('active', on); b.setAttribute('aria-pressed', String(on)); };
function buttonEl({ pressed, ...attrs }, text, onClick) {
  const b = el('button', { type: 'button', ...attrs }, text);
  if (pressed !== undefined) setPressed(b, pressed);
  b.addEventListener('click', onClick);
  return b;
}
/** A section that starts with its heading, and what stands beside it. */
function headed(title, beside = [], cls = '') {
  const sec = el('section', { class: `sp-section${cls}` }), head = el('div', { class: 'sp-section-head' });
  head.append(el('h3', {}, title), ...beside);
  sec.append(head);
  return sec;
}
/** A headed list; each row is the elements in it. */
function listSection(title, rows, cls) {
  const sec = headed(title, [], cls), list = el('div', { class: 'peer-list' });
  for (const parts of rows) {
    const row = el('div', { class: 'peer-row' });
    row.append(...parts);
    list.append(row);
  }
  sec.append(list);
  return sec;
}

const WAYS = { to: 'To peer', from: 'From peer', both: 'To and from peer' };
/**
 * The wires with one end in the selection, by the node at the other end. Each peer has one entry for each
 * stream and label, which says whether the selection sends to the peer on it, receives from it, or both.
 */
function peerWires(model, selectedIds) {
  const peers = new Map();
  for (const e of model.edges) {
    const sends = selectedIds.has(e.source);
    if (sends === selectedIds.has(e.target)) continue;
    const id = sends ? e.target : e.source;
    if (!peers.has(id)) peers.set(id, new Map());
    const wires = peers.get(id), key = JSON.stringify([e.stream, e.label]);
    if (!wires.has(key)) wires.set(key, { stream: e.stream, label: e.label, to: false, from: false });
    wires.get(key)[sends ? 'to' : 'from'] = true;
  }
  return peers;
}
function wireLines(wires) {
  const box = el('div', { class: 'peer-wires' });
  for (const w of wires.values()) {
    const way = WAYS[w.to && w.from ? 'both' : w.to ? 'to' : 'from'];
    box.append(el('div', {}, [way, w.stream, w.label].filter(Boolean).join(' · ')));
  }
  return box;
}

// Host functions may produce data, never DOM. Unknown / malformed descriptors are ignored.
export function viewDescriptors(options, node, slot) {
  try {
    const views = options.cogletViews;
    if (!views || !Object.hasOwn(views, node.cogletType)) return [];
    const producer = views[node.cogletType]?.[slot];
    const descriptors = typeof producer === 'function' ? producer(node) : producer;
    return Array.isArray(descriptors) ? descriptors : [];
  } catch { return []; }
}
// Pending dispatch belongs to the UI options instance, not a transient rendered button.
const pendingByHost = new WeakMap();
function hostPending(options, key, button) {
  const entry = pendingByHost.get(options)?.get(key);
  if (entry) { entry.add(button); button.disabled = true; }
  return !!entry;
}
async function dispatchHost(options, key, button, invoke) {
  if (hostPending(options, key, button)) return;
  let pending = pendingByHost.get(options);
  if (!pending) { pending = new Map(); pendingByHost.set(options, pending); }
  const buttons = new Set([button]);
  pending.set(key, buttons); button.disabled = true;
  try { await invoke(); }
  finally {
    pending.delete(key);
    for (const b of buttons) b.disabled = false;
  }
}
const dispatchKey = (kind, node, id = '') => JSON.stringify([kind, node.address, id]);
const scalar = v => typeof v === 'string' || typeof v === 'number' || typeof v === 'boolean' ? String(v) : '';
const SCALED = ['ms', '%', 'B'];
const RANGE_MINUTES = { '5m': 5, '1h': 60, '6h': 360, '24h': 1440 };
const within = (node, root) => {
  while (node && node !== root) node = node.parentNode;
  return !!root && node === root;
};
/** 1234567 -> 1,234,567 and 0.123456 -> 0.1235; text stays as it is. */
function shownValue(value, unit) {
  if (typeof value !== 'number') return scalar(value) ? [scalar(value), unit].filter(Boolean).join(' ') : '—';
  if (!Number.isFinite(value)) return '—';
  if (SCALED.includes(unit)) return fmtRate(value, unit);
  const text = value.toLocaleString('en-US', Number.isInteger(value) || Math.abs(value) >= 1000
    ? { maximumFractionDigits: 0 } : { maximumSignificantDigits: 4 });
  return unit ? `${text} ${unit}` : text;
}
const LEVELS = { warn: 'warning', bad: 'bad' };
function metricCard(m) {
  const level = typeof m.level === 'string' && Object.hasOwn(LEVELS, m.level) ? m.level : 'ok';
  const card = el('div', { class: 'cv-metric', 'data-level': level });
  const top = el('div', { class: 'cv-top' });
  top.append(el('span', {}, scalar(m.label) || scalar(m.name)));
  // The colour alone would not tell everybody.
  if (level !== 'ok') top.append(el('span', { class: 'cv-level' }, LEVELS[level]));
  const unit = scalar(m.unit), limited = Number.isFinite(m.value) && Number.isFinite(m.max) && m.max > 0;
  // `3 of 8 jobs`, but `1.0 MiB of 2.0 GiB`.
  const fixed = SCALED.includes(unit) ? unit : '';
  card.append(top, el('span', { class: 'cv-value' }, limited
    ? `${shownValue(m.value, fixed)} of ${shownValue(m.max, unit)}` : shownValue(m.value, unit)));
  if (limited) {
    const bar = el('div', { class: 'cv-bar' }), fill = el('div');
    fill.style.width = `${Math.min(100, Math.max(0, (100 * m.value) / m.max))}%`;
    bar.append(fill);
    card.append(bar);
  }
  const trend = (Array.isArray(m.trend) ? m.trend.slice(-1000) : []).map(v => ({ v: Number.isFinite(v) ? v : null }));
  if (trend.filter(p => p.v !== null).length > 1) card.append(sparklineSvg(trend, 'currentColor'));
  if (scalar(m.note)) card.append(el('span', { class: 'cv-note' }, scalar(m.note)));
  return card;
}
export function renderDescriptors(descriptors, node, options = {}) {
  const wrap = el('div', { class: 'coglet-view' });
  for (const d of descriptors) {
    if (!d || Object.getPrototypeOf(d) !== Object.prototype
      || !['kv', 'pills', 'table', 'sparkline', 'metrics', 'action'].includes(d.type)) continue;
    const section = el('section', { class: 'sp-section declarative-view', 'data-view-type': d.type });
    const title = scalar(d.title), source = scalar(d.source);
    if (title || source) {
      const head = el('div', { class: 'sp-section-head' });
      if (title) head.append(el('h3', {}, title));
      if (source) head.append(el('span', { class: 'cv-source' }, source));
      section.append(head);
    }
    if (d.type === 'metrics') {
      const grid = el('div', { class: 'cv-metrics' });
      for (const m of Array.isArray(d.items) ? d.items : []) if (m && typeof m === 'object') grid.append(metricCard(m));
      section.append(grid);
    } else if (d.type === 'kv') {
      const dl = el('dl');
      for (const pair of Array.isArray(d.items) ? d.items : []) {
        if (!Array.isArray(pair)) continue;
        dl.append(el('dt', {}, scalar(pair[0])), el('dd', {}, scalar(pair[1])));
      }
      section.append(dl);
    } else if (d.type === 'pills') {
      for (const item of Array.isArray(d.items) ? d.items : []) section.append(el('span', { class: 'multi-pill' }, scalar(item)));
    } else if (d.type === 'table') {
      const table = el('table'), head = el('tr');
      for (const col of Array.isArray(d.columns) ? d.columns : []) head.append(el('th', { scope: 'col' }, scalar(col)));
      const thead = el('thead'); thead.append(head); table.append(thead);
      const tbody = el('tbody');
      for (const row of Array.isArray(d.rows) ? d.rows : []) {
        if (!Array.isArray(row)) continue;
        const tr = el('tr');
        for (const cell of row) tr.append(el('td', {}, scalar(cell)));
        tbody.append(tr);
      }
      table.append(tbody); section.append(table);
    } else if (d.type === 'sparkline') {
      const pts = (Array.isArray(d.values) ? d.values : []).map(v => ({ v: Number.isFinite(v) ? v : null }));
      section.append(sparklineSvg(pts, safeHexColor(d.color)));
    } else {
      const button = el('button', { type: 'button', 'data-focus': `action:${d.id}` }, scalar(d.label) || 'Action');
      // Actions are symbolic host dispatches; no function or URL from the descriptor runs.
      const enabled = typeof options.onViewAction === 'function' && typeof d.id === 'string';
      button.disabled = !enabled;
      const status = el('span', { role: 'status' });
      const key = dispatchKey('action', node, d.id);
      if (enabled) hostPending(options, key, button);
      button.addEventListener('click', () => enabled && dispatchHost(options, key, button, async () => {
        try { await options.onViewAction(node.address, d.id); status.textContent = 'Action completed'; }
        catch { status.textContent = 'Action failed'; }
      }));
      section.append(button, status);
    }
    wrap.append(section);
  }
  return wrap;
}

const costOf = COLUMNS.find(c => c.key === 'spent').show;
const hasMetricCards = views => views.some(d => d && Object.getPrototypeOf(d) === Object.prototype && d.type === 'metrics'
  && Array.isArray(d.items) && d.items.some(m => m && typeof m === 'object'));

/**
 * What a node's `stats` say, as [label, text], for a host that shows its numbers in no other way. A field
 * that is missing has no line. Totals and what is so now, as reported: no rates.
 */
function reportedNumbers(node, views) {
  const s = node.stats;
  if (!s || node.telemetry.metrics.length || hasMetricCards(views)) return [];
  const out = [];
  const add = (label, v, show = short) => { if (v !== null && v !== undefined && v !== '') out.push([label, show(v)]); };
  add('Waiting events', s.waiting);
  add('Steps', s.steps);
  add('Failed steps', s.failed);
  add('Messages sent', s.sent);
  // Without steps it is the processor time of a program; see the table of fields in the README.
  add(s.steps !== null ? 'Time in steps' : s.cpuSeconds === null ? 'Processor time' : 'Busy time', s.busySeconds, clock);
  add('Processor time', s.cpuSeconds, clock);
  add('Tokens in', s.tokensIn);
  add('Tokens out', s.tokensOut);
  add('Tokens per minute', s.tokensPerMin);
  // As in the table: `+` or `?` where calls told no price.
  add('Estimated cost ($)', s.costUsd ?? (s.unpriced > 0 ? 0 : null), v => costOf(v, { unpricedEver: s.unpriced }));
  add('Calls without a price', s.unpriced);
  add('Memory in use', s.rssBytes, bytes);
  add('PID', s.pid, String);
  add('Owner', s.owner, String);
  add('Code', s.code, v => v.slice(0, 8));
  return out;
}

/**
 * The lines of each selected node, or none if no node has any, or if there are metrics, which stand for all.
 * Nodes are not added up: a number stays with the node that reported it.
 */
function numberLists(nodes, views) {
  if (nodes.some(n => n.telemetry.metrics.length)) return [];
  const lists = nodes.map(n => reportedNumbers(n, views));
  if (!lists.some(lines => lines.length)) return [];
  return lists.map(lines => (lines.length ? lines : [['Numbers', 'none reported']]));
}

/** Puts the lines into the list. Lines that stay keep their elements, so selected text outlasts an update. */
function writeNumbers(dl, lines) {
  const old = [...dl.children];
  if (old.length === 2 * lines.length && lines.every(([label], i) => old[2 * i].textContent === label)) {
    lines.forEach(([, v], i) => { if (old[2 * i + 1].textContent !== v) old[2 * i + 1].textContent = v; });
  } else dl.replaceChildren(...lines.flatMap(([label, v]) => [el('dt', {}, label), el('dd', {}, v)]));
}

/**
 * An edge that is dragged to resize something: also with the arrow keys, and a double click takes the first
 * size back. The size is the CSS variable `name` on the root, in px, so that it outlasts a panel drawn again.
 * @param {object} o `name`, `label`, `initial`, `min`, `max` (a function), `axis` ('x' or 'y') and
 *   `grows` (1 if it gets larger to the right or down, -1 if to the left or up); `size` tells the size on
 *   the page where that can be less, as with a list of few lines
 */
export function resizeEdge(rootEl, { name, label, initial, min, max, axis, grows, size = null }) {
  const key = `coglet-console${name}`;
  const edge = el('div', { class: `obs-edge obs-edge-${axis}`, role: 'separator', tabindex: '0', 'aria-label': label,
    'aria-orientation': axis === 'x' ? 'vertical' : 'horizontal', title: `${label}: drag, or double-click for the first size` });
  const most = () => Math.max(min, Math.round(max()));
  const wanted = () => parseFloat(rootEl.style.getPropertyValue?.(name)) || initial;
  const now = () => Math.min(most(), wanted());
  const shown = () => size?.() || now();
  const tell = (px = shown()) => { edge.setAttribute('aria-valuemin', String(min)); edge.setAttribute('aria-valuemax', String(most())); edge.setAttribute('aria-valuenow', String(px)); };
  const set = (px) => { rootEl.style.setProperty?.(name, `${Math.round(Math.max(min, Math.min(most(), px)))}px`); tell(); };
  const keep = () => { try { localStorage.setItem(key, String(wanted())); } catch { /* the page may keep nothing */ } };
  const reset = () => {
    rootEl.style.removeProperty?.(name); tell();
    try { localStorage.removeItem(key); } catch { /* nothing was kept */ }
  };
  if (!rootEl.style.getPropertyValue?.(name)) {
    let kept = NaN;
    try { kept = parseFloat(localStorage.getItem(key)); } catch { /* the page may keep nothing */ }
    // A small window shows less of it; the size itself is for the next large one.
    if (kept >= min) rootEl.style.setProperty?.(name, `${kept}px`);
  }
  edge.addEventListener('pointerdown', (e) => {
    if (e.button !== 0) return;
    e.preventDefault(); e.stopPropagation();
    edge.focus({ preventScroll: true });
    const at = ev => (axis === 'x' ? ev.clientX : ev.clientY), from = at(e), start = shown();
    let moved = false;
    // On the window, because an update may draw the panel again meanwhile.
    const move = (ev) => {
      if (ev.pointerId !== e.pointerId) return;
      if (ev.buttons === 0 || !rootEl.isConnected) { end(ev); return; }
      if (!moved && Math.abs(at(ev) - from) < 3) return;
      moved = true;
      set(start + (at(ev) - from) * grows);
    };
    const end = (ev) => {
      if (ev.pointerId !== e.pointerId) return;
      window.removeEventListener('pointermove', move);
      window.removeEventListener('pointerup', end);
      window.removeEventListener('pointercancel', end);
      rootEl.classList.remove('resizing-x', 'resizing-y');
      if (moved && rootEl.isConnected) keep();
    };
    window.addEventListener('pointermove', move);
    window.addEventListener('pointerup', end);
    window.addEventListener('pointercancel', end);
    rootEl.classList.add(`resizing-${axis}`);
  });
  edge.addEventListener('dblclick', (e) => { e.stopPropagation(); reset(); });
  edge.addEventListener('focus', () => tell());
  edge.addEventListener('keydown', (e) => {
    const step = { x: { ArrowLeft: -20, ArrowRight: 20 }, y: { ArrowUp: -20, ArrowDown: 20 } }[axis][e.key];
    if (step) set(shown() + step * grows);
    else if (e.key === 'Home') set(min);
    else if (e.key === 'End') set(most());
    else if (e.key === 'Enter') { reset(); e.preventDefault(); return; }
    else return;
    e.preventDefault(); e.stopPropagation(); keep();
  });
  tell(now()); // it is on no page yet
  return edge;
}

export function createPanel(rootEl, callbacks, options = {}) {
  const state = {
    tab: 'overview',
    selectionKey: '',
    generation: 0,
    metricMode: 'sparklines',
    timeRange: '1h',
    selectedMetricKey: null,
    eventFilter: 'all',
    logWarnOnly: false,
    logQuery: '',
    ioOpen: false,
    lastModel: null,
    lastSelectedIds: new Set(),
    summary: null,
    // What a reader works on, kept while the selection and scope stay the same: `send` and `memories`.
    kept: {},
  };

  // One element for all drawings of the panel, so that an update does not take the focus from it.
  const logsEdge = resizeEdge(rootEl, {
    name: '--logs', label: 'Height of the logs', initial: 200, min: 80, axis: 'y', grows: 1,
    max: () => Math.max(600, rootEl.clientHeight || 0), size: () => logsEdge.previousElementSibling?.offsetHeight,
  });
  const aside = el('aside', { class: 'obs-panel', hidden: '', 'aria-label': 'Coglet telemetry and details' });
  const header = el('div', { class: 'sp-header' });
  const eyebrow = el('div', { class: 'sp-eyebrow' });
  const addrEl = el('span', { class: 'sp-address' });
  const closeBtn = buttonEl({ class: 'sp-close', 'aria-label': 'Close details panel' }, '×', () => callbacks.onClearSelection());
  eyebrow.append(addrEl, closeBtn);
  const titleEl = el('h2');
  const roleEl = el('p', { class: 'sp-role' });
  const descEl = el('p', { class: 'sp-sub' });
  // What the node says it is doing now: its `subtitle`.
  const stateEl = el('p', { class: 'sp-sub sp-state' });
  const statusEl = el('p', { class: 'sp-sub sp-status' });
  const actionsEl = el('div', { class: 'sp-actions' });
  header.append(eyebrow, titleEl, roleEl, descEl, stateEl, statusEl, actionsEl);

  const toolbar = el('div', { class: 'telemetry-bar' });
  const modeGroup = el('div', { class: 'obs-pill-group', role: 'group', 'aria-label': 'Metrics view' });
  const modeBtns = ['sparklines', 'graph'].map(m => buttonEl({ 'data-mview': m, pressed: m === state.metricMode },
    m === 'sparklines' ? 'Sparklines' : 'Graph', () => { state.metricMode = m; syncToolbar(); rerender(); }));
  modeGroup.append(...modeBtns);
  const rangeGroup = el('div', { class: 'obs-pill-group', role: 'group', 'aria-label': 'Time range' });
  const rangeBtns = TIME_RANGES.map(r => buttonEl({ 'data-range': r, pressed: r === state.timeRange },
    r, () => { state.timeRange = r; syncToolbar(); rerender(); }));
  rangeGroup.append(...rangeBtns);
  toolbar.append(modeGroup, rangeGroup);

  const body = el('div', { class: 'sp-body' });
  const tabbar = el('div', { class: 'obs-pill-group inspector-tabs', role: 'tablist', 'aria-label': 'Inspector view' });
  const tabs = ['overview', 'patches', 'memories'].map(key => {
    const button = el('button', { type: 'button', role: 'tab', 'data-tab': key }, key[0].toUpperCase() + key.slice(1));
    button.addEventListener('click', () => { state.tab = key; rerender(); });
    button.addEventListener('keydown', e => {
      const keys = ['ArrowLeft', 'ArrowRight', 'Home', 'End'];
      if (!keys.includes(e.key)) return;
      e.preventDefault();
      const index = tabs.indexOf(button);
      const next = e.key === 'Home' ? 0 : e.key === 'End' ? tabs.length - 1
        : (index + (e.key === 'ArrowRight' ? 1 : -1) + tabs.length) % tabs.length;
      tabs[next].click(); tabs[next].focus();
    });
    tabbar.append(button);
    return button;
  });
  aside.append(header, tabbar, toolbar, body, resizeEdge(rootEl, {
    name: '--side', label: 'Width of the details', initial: 420, min: 300, axis: 'x', grows: -1,
    // The table keeps 320 px next to it, or it covers a small page.
    max: () => { const all = rootEl.clientWidth || 1280; return all >= 900 ? all - 320 : all - 12; },
  }));
  rootEl.append(aside);

  // Container-scoped Find dialog
  const searchDlg = el('dialog', { class: 'obs-search', 'aria-label': 'Find Coglet or group' });
  const searchInput = el('input', { type: 'search', class: 'obs-search-input', placeholder: 'Search dotted address, Coglet name, or role…' });
  const searchResults = el('div', { class: 'obs-search-results', id: `${rootEl.id}-search-results`, role: 'listbox', 'aria-label': 'Matches' });
  // The field keeps the focus; the arrow keys move the mark and assistive technology follows it.
  searchInput.setAttribute('role', 'combobox');
  searchInput.setAttribute('aria-label', 'Search Coglets and groups');
  searchInput.setAttribute('aria-autocomplete', 'list');
  searchInput.setAttribute('aria-controls', `${rootEl.id}-search-results`);
  const searchNote = el('div', { class: 'obs-search-note', role: 'status' });
  let marked = 0;
  searchDlg.append(searchInput, searchResults, searchNote);
  rootEl.append(searchDlg);

  function syncToolbar() {
    modeBtns.forEach(b => setPressed(b, b.dataset.mview === state.metricMode));
    rangeBtns.forEach(b => setPressed(b, b.dataset.range === state.timeRange));
  }

  function renderIoContract(node) {
    const io = node.ioContract;
    const sec = el('section', { class: 'sp-section' });
    const details = el('details', { class: 'io-contract' });
    if (state.ioOpen) details.open = true;
    details.addEventListener('toggle', () => { state.ioOpen = details.open; });

    const reqs = io?.requests || [];
    const resps = io?.responses || [];
    const alarms = io?.alarms || [];
    const sum = el('summary', { 'data-focus': 'io' });
    const left = el('span', { class: 'io-sum-left' });
    left.append(el('span', { class: 'io-caret' }, '▸'), document.createTextNode(' I/O Contract & Schemas'));
    sum.append(left, el('span', { class: 'io-sum-counts' }, `${reqs.length} in · ${resps.length} resp · ${alarms.length} alarms`));
    details.append(sum);

    const wrap = el('div', { class: 'io-body' });
    if (!io || (!reqs.length && !resps.length && !alarms.length && !io.envelope)) {
      wrap.append(el('div', { class: 'obs-empty' }, 'No I/O contract schemas declared for this Coglet.'));
    } else {
      if (io.envelope) wrap.append(el('div', { class: 'io-envelope' }, io.envelope));
      const addGroup = (title, tag, tagCls, items, peerPrefix, peerKey, hasTrigger = false) => {
        if (!items.length) return;
        const g = el('div');
        g.append(el('div', { class: 'io-group-title' }, `${title} (${items.length})`));
        for (const item of items) {
          const card = el('div', { class: 'io-card' });
          const head = el('div', { class: 'io-card-head' });
          head.append(el('span', { class: `io-tag ${tagCls}` }, tag), el('span', { class: 'io-name' }, item.name));
          if (item[peerKey]) head.append(el('span', { class: 'io-peer' }, `${peerPrefix} ${item[peerKey]}`));
          card.append(head);
          if (hasTrigger && item.trigger) card.append(el('div', { class: 'io-trigger' }, `when ${item.trigger}`));
          if (item.schema) card.append(el('pre', { class: 'io-struct' }, item.schema));
          g.append(card);
        }
        wrap.append(g);
      };
      addGroup('Incoming Requests & Handled Events', 'IN', 'in', reqs, '←', 'from');
      addGroup('Response Format & Outbound I/O', 'RESP', 'out', resps, '→', 'to');
      addGroup('Alarms & Exceptions Generated', 'ALARM', 'alarm', alarms, '→', 'target', true);
    }
    details.append(wrap);
    sec.append(details);
    return sec;
  }

  /** What failed below the node, each entry leading there; null if nothing did. */
  function renderFailedInside(model, node) {
    const { shown, total } = failedBelow(model, node.id);
    if (!total) return null;
    const sec = listSection(`Failed inside (${total})`, shown.map((f) => {
      const open = buttonEl({ class: 'peer-open', 'data-focus': `failed:${f.id}`, title: 'Select this node and bring it into view' }, undefined, () => callbacks.onFocusAndSelect(f.id));
      open.append(el('span', {}, f.address));
      if (f.reason) open.append(el('br'), el('span', { class: 'ev-payload' }, f.reason));
      return [open];
    }), ' failed-inside');
    if (total > shown.length) sec.append(el('div', { class: 'obs-empty' }, `${total - shown.length} more not listed`));
    return sec;
  }

  function renderMetrics(telemetry) {
    const sec = headed(`Metrics (last ${state.timeRange.toUpperCase()})`, [el('span', { class: 'ev-ts' }, 'coglet.metrics')]);
    if (!telemetry.metrics.length) { sec.append(el('div', { class: 'obs-empty' }, 'No metrics reported.')); return sec; }

    if (state.metricMode === 'sparklines') {
      const grid = el('div', { class: 'metric-grid' });
      for (const m of telemetry.metrics) {
        const pts = m.windows[state.timeRange] || [];
        const nums = pts.map(p => p.v).filter(v => v !== null);
        const latest = nums.length ? nums[nums.length - 1] : null;
        const peak = nums.length ? Math.max(...nums) : null;
        const color = safeHexColor(m.color);
        const card = el('div', { class: `metric-card${state.selectedMetricKey === m.key ? ' active-metric' : ''}` });
        const top = el('div', { class: 'm-top' });
        top.append(el('span', {}, m.shortLabel), el('span', {}, peak === null ? 'pk —' : `pk ${fmtRate(peak, '')}`));
        const val = el('span', { class: 'm-val' }, fmtRate(latest, m.unit));
        val.style.color = color;
        card.append(top, val, sparklineSvg(pts, color));
        card.addEventListener('click', () => { state.selectedMetricKey = m.key; state.metricMode = 'graph'; syncToolbar(); rerender(); });
        grid.append(card);
      }
      sec.append(grid);
      return sec;
    }

    // Interactive hover-crosshair Time-Series Graph
    const active = telemetry.metrics.find(m => m.key === state.selectedMetricKey) || telemetry.metrics[0];
    state.selectedMetricKey = active.key;
    const panel = el('div', { class: 'graph-panel' });
    const tabs = el('div', { class: 'graph-series-tabs' });
    tabs.append(...telemetry.metrics.map(m => buttonEl({ pressed: m.key === active.key, 'data-focus': `series:${m.key}` }, m.shortLabel,
      () => { state.selectedMetricKey = m.key; rerender(); })));
    const pts = active.windows[state.timeRange] || [];
    const nums = pts.map(p => p.v).filter(v => v !== null);
    const readout = el('div', { class: 'graph-readout' });
    const rLabel = el('span', {}, active.label);
    const rVal = el('span', {}, nums.length ? fmtRate(nums[nums.length - 1], active.unit) : 'No samples');
    readout.append(rLabel, rVal);
    panel.append(tabs, readout, interactiveGraph(pts, safeHexColor(active.color), active.unit, (pt) => {
      rVal.textContent = pt ? `${pt.t} · ${fmtRate(pt.v, active.unit)}` : (nums.length ? fmtRate(nums[nums.length - 1], active.unit) : 'No samples');
    }));
    sec.append(panel);
    return sec;
  }

  /** The reported numbers, or else Metrics. Nothing says that none were reported where the panel has some. */
  function renderSummary(nodes, telemetry, lists, views) {
    if (!lists.length) {
      const section = telemetry.metrics.length || !hasMetricCards(views) ? renderMetrics(telemetry) : null;
      return { section, dls: [] };
    }
    const section = el('section', { class: 'sp-section sp-stats' });
    section.append(el('h3', {}, 'Reported numbers'));
    const dls = lists.map((lines, i) => {
      const dl = el('dl');
      writeNumbers(dl, lines);
      if (nodes.length > 1) section.append(el('h4', {}, nodes[i].address));
      section.append(dl);
      return dl;
    });
    return { section, dls };
  }

  /** Brings only these numbers up to date: drawing all again would drop what is typed or open in the panel. */
  function updateNumbers(nodes) {
    // Several selected nodes show no host sections, so no cards hold their numbers.
    const views = nodes.length === 1 ? viewDescriptors(options, nodes[0], 'inspectorSections') : [];
    const lists = numberLists(nodes, views), { section, dls } = state.summary;
    if (dls.length && lists.length) lists.forEach((lines, i) => writeNumbers(dls[i], lines));
    else if (dls.length || lists.length) {
      state.summary = renderSummary(nodes, aggregateTelemetry(nodes), lists, views);
      section.replaceWith(state.summary.section);
    }
  }

  function renderEvents(telemetry) {
    if (!telemetry.events.length) { const sec = headed('Events (0)'); sec.append(el('div', { class: 'obs-empty' }, 'No events reported.')); return sec; }
    const pills = el('div', { class: 'obs-pill-group' });
    const filters = [['all', 'All'], ['signal', 'Signals'], ['exception', 'Exceptions'], ['patch', 'Patches']];
    pills.append(...filters.map(([k, lbl]) => buttonEl({ pressed: state.eventFilter === k, 'data-focus': `events:${k}` }, lbl,
      () => { state.eventFilter = k; rerender(); })));
    const rangeMaxMin = RANGE_MINUTES[state.timeRange] ?? 60;
    const filtered = telemetry.events.filter(e => e.ageMin <= rangeMaxMin && (state.eventFilter === 'all'
      || (state.eventFilter === 'signal' && (e.kind === 'signal' || e.kind === 'policy' || e.kind === 'lifecycle'))
      || e.kind === state.eventFilter));
    const sec = headed(`Events (${filtered.length})`, [pills]);
    if (!filtered.length) { sec.append(el('div', { class: 'obs-empty' }, 'No matching events.')); return sec; }
    const list = el('div', { class: 'event-list' });
    for (const ev of filtered) {
      const row = el('div', { class: 'event-row' });
      const eh = el('div', { class: 'event-head' });
      const kindCls = ['signal', 'policy', 'exception', 'patch', 'lifecycle'].includes(ev.kind) ? ev.kind : 'signal';
      eh.append(el('span', { class: `ev-badge ${kindCls}` }, ev.kind), el('span', { class: 'ev-type' }, ev.type), el('span', { class: 'ev-ts' }, ev.ts));
      row.append(eh);
      if (ev.summary) row.append(el('div', { class: 'ev-summary' }, ev.summary));
      if (ev.payload) row.append(el('div', { class: 'ev-payload' }, ev.payload));
      list.append(row);
    }
    sec.append(list);
    return sec;
  }

  function renderLogs(telemetry) {
    const sec = headed('Logs');
    if (!telemetry.logs.length) { sec.append(el('div', { class: 'obs-empty' }, 'No logs reported.')); return sec; }
    const row = el('div', { class: 'log-filter-row' });
    const inp = el('input', { type: 'search', class: 'log-filter-input', placeholder: 'Filter logs…', value: state.logQuery });
    const warnBtn = buttonEl({ class: 'btn-outline', 'data-focus': 'warn', pressed: state.logWarnOnly }, 'WARN only', () => { state.logWarnOnly = !state.logWarnOnly; setPressed(warnBtn, state.logWarnOnly); drawLogs(); });
    const list = el('div', { class: 'log-list' });
    const drawLogs = () => {
      list.replaceChildren();
      const q = state.logQuery.trim().toLowerCase();
      const rows = telemetry.logs.filter(l => (!state.logWarnOnly || l.level === 'WARN' || l.level === 'ERROR')
        && (!q || `${l.source} ${l.msg} ${l.fields}`.toLowerCase().includes(q)));
      if (!rows.length) { list.append(el('div', { class: 'obs-empty' }, 'No matching logs.')); return; }
      for (const l of rows) {
        const item = el('div', { class: 'log-entry' });
        item.append(el('span', { class: 'ev-ts' }, `${l.ts} `), el('span', { class: `log-lvl-${l.level}` }, `${l.level} `),
          el('span', {}, `[${l.source}] ${l.msg}${l.fields ? ` · ${l.fields}` : ''}`));
        list.append(item);
      }
    };
    inp.addEventListener('input', () => { state.logQuery = inp.value; drawLogs(); });
    row.append(inp, warnBtn);
    sec.append(row, list, logsEdge);
    drawLogs();
    return sec;
  }

  function renderPatches(telemetry) {
    const sec = el('section', { class: 'sp-section patches-panel' });
    sec.append(el('h3', {}, 'Patches'));
    if (!telemetry.patches?.length) sec.append(el('div', { class: 'obs-empty' }, telemetry.patches ? 'No patches' : 'Patch history not provided by host'));
    for (const p of telemetry.patches || []) {
      const details = el('details', { 'data-key': JSON.stringify([p.id, p.ts, p.summary]) });
      details.append(el('summary', { 'data-focus': `patch:${details.dataset.key}` }, [p.id, p.ts, p.summary, p.author, p.status].filter(Boolean).join(' · ')),
        el('pre', { class: 'patch-diff' }, p.diff));
      sec.append(details);
    }
    return sec;
  }

  function showMemories(result, memories) {
    result.replaceChildren();
    if (memories === undefined) result.append(el('div', { class: 'obs-empty' }, 'Memory access not enabled by host'));
    else if (!memories.length) result.append(el('div', { class: 'obs-empty' }, 'No memories'));
    else for (const m of memories) {
      const item = el('article');
      item.append(el('h4', {}, [m.id, m.ts, m.summary].filter(Boolean).join(' · ')), el('pre', {}, m.content));
      result.append(item);
    }
  }

  /** The query form and its answer. Once asked, the answer stays in place of the node's own memories. */
  function createMemoryQuery() {
    const form = el('form');
    const query = el('input', { type: 'search', 'aria-label': 'Memory query', placeholder: 'Query memories…' });
    const button = el('button', { type: 'submit' }, 'Query memories');
    const result = el('div', { 'aria-live': 'polite' });
    const kept = { form, result, address: '', asked: false };
    let request = 0;
    form.addEventListener('submit', async e => {
      e.preventDefault();
      const generation = state.generation, current = ++request;
      kept.asked = true;
      button.disabled = true;
      result.textContent = 'Loading memories…';
      try {
        const memories = normalizeMemories(await options.onQueryMemories(kept.address, query.value));
        if (generation === state.generation && current === request) showMemories(result, memories);
      } catch {
        if (generation === state.generation && current === request) result.textContent = 'Memory query failed';
      } finally { button.disabled = false; }
    });
    form.append(query, button);
    return kept;
  }

  function renderMemories(nodes, telemetry) {
    const sec = el('section', { class: 'sp-section memories-panel' });
    sec.append(el('h3', {}, 'Memories'));
    const kept = nodes.length === 1 && typeof options.onQueryMemories === 'function'
      ? (state.kept.memories ||= createMemoryQuery()) : null;
    const result = kept?.result ?? el('div', { 'aria-live': 'polite' });
    if (!kept?.asked) showMemories(result, telemetry.memories);
    if (kept) { kept.address = nodes[0].address; sec.append(kept.form); }
    sec.append(result);
    return sec;
  }

  /** The Send Event drawer. Its draft stays; `follow` brings the event types up to date with the node. */
  function createSendEvent() {
    const drawer = el('details', { class: 'send-event' });
    drawer.append(el('summary', {}, 'Send Event'));
    const form = el('form');
    const freeform = options.allowFreeformEvents === true;
    const type = el(freeform ? 'input' : 'select', { 'aria-label': 'Event type' });
    const payload = el('textarea', { 'aria-label': 'Event payload' }, '{}');
    const send = el('button', { type: 'submit' }, 'Send');
    const status = el('div', { role: 'status' });
    const undeclared = 'No inbound event contract declared';
    let node = null, names = [], offered = false, list = null, disabled = true;
    form.addEventListener('submit', async e => {
      e.preventDefault();
      if (disabled || !type.value.trim() || (!freeform && !names.includes(type.value))) return;
      let data;
      try { data = JSON.parse(payload.value); }
      catch { status.textContent = 'Event payload must be valid JSON'; return; }
      const { address } = node;
      await dispatchHost(options, dispatchKey('send', node), send, async () => {
        try {
          await options.onSendEvent(address, type.value, data);
          status.textContent = 'Event sent';
        } catch { status.textContent = 'Send event failed'; }
      });
      // The contract may have gone meanwhile.
      send.disabled ||= disabled;
    });
    form.append(type, payload, send, status);
    drawer.append(form);

    function follow(next) {
      const declared = [...new Set((next.ioContract?.requests || []).map(r => r.name).filter(Boolean))];
      if (!node || JSON.stringify(declared) !== JSON.stringify(names)) {
        const chosen = type.value;
        // A removed name must not stay chosen, and no other one takes its place unasked.
        const removed = names.includes(chosen) && !declared.includes(chosen);
        if (!freeform) {
          type.replaceChildren(...declared.map(name => el('option', { value: name }, name)));
          type.value = declared.includes(chosen) ? chosen : offered ? '' : declared[0] ?? '';
        } else {
          if (declared.length && !list) {
            list = el('datalist', { id: `${rootEl.id}-event-types` });
            type.setAttribute('list', list.id);
            form.append(list);
          }
          list?.replaceChildren(...declared.map(name => el('option', { value: name })));
          if (removed) type.value = '';
          else if (!offered && !chosen) type.value = declared[0] ?? '';
        }
        if (removed) status.textContent = 'The chosen event type is no longer declared';
      }
      node = next; names = declared; offered ||= declared.length > 0;
      disabled = !names.length && !freeform;
      type.disabled = payload.disabled = send.disabled = disabled;
      if (disabled) status.textContent = undeclared;
      else {
        if (status.textContent === undeclared) status.textContent = '';
        hostPending(options, dispatchKey('send', node), send);
      }
    }
    return { drawer, follow };
  }

  function renderHostActions(node) {
    if (typeof options.onSendEvent === 'function') {
      const kept = state.kept.send ||= createSendEvent();
      kept.follow(node);
      actionsEl.append(kept.drawer);
    }
    if (typeof options.onJoinSession === 'function') for (const session of node.sessions) {
      const button = el('button', { type: 'button', 'data-focus': `join:${session.id}`, title: `${session.model} · ${session.state} · ${session.tokPerMin ?? '—'} tok/m · ${session.startedAt}` }, `Join Session · ${session.id}`);
      const status = el('span', { role: 'status' });
      const key = dispatchKey('join', node, session.id);
      hostPending(options, key, button);
      button.addEventListener('click', () => dispatchHost(options, key, button, async () => {
        try { await options.onJoinSession(node.address, session.id); status.textContent = 'Session joined'; }
        catch { status.textContent = 'Join session failed'; }
      }));
      actionsEl.append(button, status);
    }
  }

  function rerender() { if (state.lastModel) render(state.lastModel, state.lastSelectedIds); }

  /** Everything of the model that the panel shows, but the reported numbers (see updateNumbers). The places on the map are not. Null if a host's section can't be compared. */
  function contentOf(model, selectedIds) {
    const nodes = [...selectedIds].map(id => model.nodes.get(id)).filter(Boolean);
    const peer = id => [id, model.nodes.get(id)?.address];
    try { return JSON.stringify([
      nodes.map(({ stats, note, x, y, w, h, ...n }) => [n, model.nodes.get(n.parentId)?.label]),
      model.edges.filter(e => selectedIds.has(e.source) !== selectedIds.has(e.target)).map(e => [peer(e.source), peer(e.target), e.stream, e.label]),
      nodes.length === 1 ? viewDescriptors(options, nodes[0], 'inspectorSections') : null,
      nodes.length === 1 ? failedBelow(model, nodes[0].id) : null,
    ], (key, value) => (key.startsWith('_') ? undefined : value)); } catch { return null; }
  }

  /** An update that changes nothing here leaves the panel alone, with its focus, its selected text and what is typed in it. */
  function update(model, selectedIds) {
    const content = model && selectedIds.size ? contentOf(model, selectedIds) : '';
    if (content && content === state.content && !aside.hidden && JSON.stringify([model.scope, ...selectedIds]) === state.selectionKey) {
      state.lastModel = model;
      if (state.summary?.section) updateNumbers([...selectedIds].map(id => model.nodes.get(id)).filter(Boolean));
      return;
    }
    state.content = content;
    render(model, selectedIds);
  }

  // Drawing replaces the elements of the panel. A reader of the same node keeps the patches they
  // opened, the log filter they are typing in, their event draft and their memory query.
  function render(model, selectedIds) {
    const key = JSON.stringify([model?.scope, ...selectedIds]);
    const same = key === state.selectionKey, tab = state.tab;
    const filter = body.querySelector('.log-filter-input');
    const caret = filter && filter === body.getRootNode?.().activeElement ? [filter.selectionStart, filter.selectionEnd] : null;
    // Kept elements are put back into new sections, which takes the focus from them.
    const active = body.getRootNode?.().activeElement;
    const focusKey = within(active, aside) ? active.getAttribute?.('data-focus') : null; // names a control that is made anew
    const held = [logsEdge, state.kept.send?.drawer, state.kept.memories?.form].some(part => within(active, part));
    const range = held && typeof active.selectionStart === 'number'
      ? [active.selectionStart, active.selectionEnd, active.selectionDirection] : null;
    const scrolled = held ? active.scrollTop : 0;
    const opened = new Set([...body.querySelectorAll('details[data-key]')].filter(d => d.open).map(d => d.dataset.key));
    draw(model, selectedIds, key);
    if (!same || tab !== state.tab || aside.hidden) return;
    for (const d of body.querySelectorAll('details[data-key]')) d.open = opened.has(d.dataset.key);
    if (focusKey) [...aside.querySelectorAll('[data-focus]')].find(n => n.getAttribute('data-focus') === focusKey)?.focus({ preventScroll: true });
    if (held) {
      active.focus({ preventScroll: true });
      if (range) active.setSelectionRange(...range);
      active.scrollTop = scrolled;
    }
    if (caret) {
      const next = body.querySelector('.log-filter-input');
      next?.focus({ preventScroll: true });
      next?.setSelectionRange(...caret);
    }
  }

  function draw(model, selectedIds, key) {
    // Another selection or scope drops the draft and the query, also an answer still under way.
    if (key !== state.selectionKey) { state.tab = 'overview'; state.selectionKey = key; state.generation++; state.kept = {}; }
    state.summary = null;
    state.lastModel = model;
    state.lastSelectedIds = new Set(selectedIds);
    if (!model || selectedIds.size === 0) { aside.hidden = true; return; }
    aside.hidden = false;
    const selNodes = [...selectedIds].map(id => model.nodes.get(id)).filter(Boolean);
    if (!selNodes.length) { aside.hidden = true; return; }

    const telemetry = aggregateTelemetry(selNodes);
    // A control that can change nothing is not shown. The ranges only differ in events older than the shortest
    // one and no older than the longest.
    const measured = telemetry.metrics.length > 0;
    modeGroup.hidden = !measured;
    rangeGroup.hidden = !measured && !telemetry.events.some(e =>
      e.ageMin > RANGE_MINUTES[TIME_RANGES[0]] && e.ageMin <= RANGE_MINUTES[TIME_RANGES.at(-1)]);
    toolbar.hidden = state.tab !== 'overview' || rangeGroup.hidden;
    tabs.forEach(b => { b.setAttribute('aria-selected', String(b.dataset.tab === state.tab)); b.tabIndex = b.dataset.tab === state.tab ? 0 : -1; b.classList.toggle('active', b.dataset.tab === state.tab); });
    actionsEl.replaceChildren();
    body.replaceChildren();
    const isMulti = selNodes.length >= 2;
    const views = isMulti ? [] : viewDescriptors(options, selNodes[0], 'inspectorSections');
    statusEl.hidden = isMulti;
    statusEl.textContent = isMulti ? '' : `Status: ${selNodes[0].status || 'unknown'}`;
    if (!isMulti) {
      const n = selNodes[0];
      addrEl.textContent = n.address;
      titleEl.textContent = n.label;
      const role = n.role ?? null;
      roleEl.hidden = role === null;
      roleEl.textContent = role || NO_ROLE;
      roleEl.classList.toggle('unstated', !role);
      // The role says what it is; without one something else has to.
      descEl.textContent = n.description || (role === null ? n.subtitle || n.kind : '');
      descEl.hidden = !descEl.textContent;
      // Not twice: the line above or the role may say the same.
      const now = n.subtitle || '';
      stateEl.textContent = now === descEl.textContent || now === role ? '' : now;
      stateEl.hidden = !stateEl.textContent;
      actionsEl.append(buttonEl({ 'data-focus': 'zoom' }, 'Zoom Inside ↗', () => callbacks.onZoomToNode(n.id)));
      if (n.parentId && model.nodes.has(n.parentId)) {
        const parent = model.nodes.get(n.parentId);
        actionsEl.append(buttonEl({ 'data-focus': 'up' }, `Up to ${parent.label} ↖`, () => callbacks.onSelectSingle(parent.id)));
      }
      renderHostActions(n);
      if (state.tab === 'overview') {
        const failed = renderFailedInside(model, n);
        if (failed) body.append(failed);
        body.append(renderIoContract(n));
        body.append(renderDescriptors(views, n, options));
      }
    } else {
      addrEl.textContent = `${selNodes.length} selected nodes`;
      titleEl.textContent = 'Multi-Select Flow Isolation';
      roleEl.hidden = true;
      descEl.hidden = false;
      descEl.textContent = 'Showing direct data flow strictly between selected nodes.';
      stateEl.hidden = true;
      stateEl.textContent = '';
      const sec = el('section', { class: 'sp-section' });
      const pills = el('div', { class: 'multi-pill-list' });
      for (const n of selNodes) {
        const pill = el('div', { class: 'multi-pill' });
        pill.append(el('span', {}, n.address), buttonEl({ 'aria-label': `Remove ${n.label}`, 'data-focus': `remove:${n.id}` }, '×', () => callbacks.onToggleMulti(n.id)));
        pills.append(pill);
      }
      sec.append(pills);
      if (state.tab === 'overview') body.append(sec);
    }

    if (state.tab === 'patches') { body.append(renderPatches(telemetry)); return; }
    if (state.tab === 'memories') { body.append(renderMemories(selNodes, telemetry)); return; }
    state.summary = renderSummary(selNodes, telemetry, numberLists(selNodes, views), views);
    if (state.summary.section) body.append(state.summary.section);
    body.append(renderEvents(telemetry), renderLogs(telemetry));

    // Connected peers: the address selects only that peer, + adds it into the multi-select
    const peerIds = new Set();
    for (const e of model.edges) {
      if (selectedIds.has(e.source) && !selectedIds.has(e.target)) peerIds.add(e.target);
      if (selectedIds.has(e.target) && !selectedIds.has(e.source)) peerIds.add(e.source);
    }
    if (peerIds.size) {
      body.append(listSection(`Connected Peers (${peerIds.size})`, [...peerIds].filter(pid => model.nodes.has(pid)).map(pid => [
        buttonEl({ class: 'peer-open', 'data-open-peer': pid, 'data-focus': `open:${pid}`, title: 'Select only this peer and bring it into view' }, model.nodes.get(pid).address, () => callbacks.onFocusAndSelect(pid)),
        buttonEl({ class: 'btn-outline', 'data-add-peer': pid, 'data-focus': `add:${pid}`, title: 'Add to multi-select' }, '+', () => callbacks.onToggleMulti(pid)),
      ])));
    }
  }

  /** Marks the result that Enter opens: the one at `index`, or the nearest there is. */
  function mark(index) {
    const items = [...searchResults.children];
    marked = Math.max(0, Math.min(items.length - 1, index));
    items.forEach((b, i) => b.setAttribute('aria-selected', String(i === marked)));
    searchInput.setAttribute('aria-expanded', String(items.length > 0));
    if (!items.length) { searchInput.removeAttribute('aria-activedescendant'); return; }
    searchInput.setAttribute('aria-activedescendant', items[marked].getAttribute('id'));
    items[marked].scrollIntoView?.({ block: 'nearest' });
  }

  function renderSearchList() {
    searchResults.replaceChildren();
    searchNote.textContent = '';
    if (state.lastModel) {
      const q = searchInput.value.trim().toLowerCase();
      const matches = [...state.lastModel.nodes.values()].filter(n => !q
        || `${n.address} ${n.label} ${n.role ?? ''} ${n.description}`.toLowerCase().includes(q));
      for (const [i, n] of matches.slice(0, 20).entries()) {
        const btn = el('button', { type: 'button', class: 'obs-search-item', role: 'option', id: `${rootEl.id}-search-${i}` });
        btn.append(el('span', {}, n.label), el('span', { class: 'ev-ts' }, n.address));
        btn.addEventListener('click', () => { searchDlg.close(); callbacks.onFocusAndSelect(n.id); });
        // Tab still reaches each row; the mark goes along, so that no two rows look chosen.
        btn.addEventListener('focus', () => mark(i));
        searchResults.append(btn);
      }
      if (!matches.length) searchNote.textContent = 'No matches';
      else if (matches.length > 20) searchNote.textContent = `20 of ${matches.length} matches: type more to narrow`;
    }
    mark(0);
  }
  searchInput.addEventListener('input', renderSearchList);
  searchInput.addEventListener('keydown', e => {
    // With a modifier the arrows still select text, and Enter may still be finishing an input method.
    if (e.isComposing || e.shiftKey || e.altKey || e.ctrlKey || e.metaKey) return;
    const step = { ArrowDown: 1, ArrowUp: -1 }[e.key];
    if (step) mark(marked + step);
    else if (e.key === 'Enter') searchResults.children[marked]?.click();
    else return;
    e.preventDefault();
  });

  return {
    render: update,
    openSearch(model) {
      state.lastModel = model;
      searchInput.value = '';
      renderSearchList();
      if (!searchDlg.open) searchDlg.showModal();
      searchInput.focus();
    },
    dropAnswers() {
      state.generation++; // an answer still under way is not shown
      if (state.kept.memories) { state.kept.memories.asked = false; state.kept.memories.result.replaceChildren(); }
      state.content = null; // so that the next update draws again, even one that brings the same patches back
      rerender();
    },
    setTimeRange(r) { state.timeRange = r; syncToolbar(); rerender(); },
    closeSearch() { if (searchDlg.open) searchDlg.close(); },
    searchOpen: () => searchDlg.open,
    resetState() { state.tab = 'overview'; state.selectionKey = ''; state.generation++; if (searchDlg.open) searchDlg.close(); state.ioOpen = false; state.selectedMetricKey = null; state.eventFilter = 'all'; state.logWarnOnly = false; state.logQuery = ''; },
    destroy() { state.generation++; if (searchDlg.open) searchDlg.close(); aside.remove(); searchDlg.remove(); },
  };
}

function sparklineSvg(pts, color) {
  const svg = sEl('svg', { class: 'spark', viewBox: '0 0 120 26', preserveAspectRatio: 'none' });
  const nums = pts.map(p => p.v).filter(v => v !== null);
  if (nums.length < 2) return svg;
  const lo = Math.min(...nums), hi = Math.max(...nums), span = hi - lo || 1;
  let d = '';
  pts.forEach((p, i) => {
    if (p.v === null) return;
    const x = (i / Math.max(1, pts.length - 1)) * 118 + 1;
    const y = 24 - ((p.v - lo) / span) * 20;
    d += `${d && pts[i - 1]?.v !== null ? 'L' : 'M'}${x.toFixed(1)} ${y.toFixed(1)}`;
  });
  if (d) svg.append(sEl('path', { d, fill: 'none', stroke: color, 'stroke-width': 1.6 }));
  return svg;
}

function interactiveGraph(pts, color, unit, onHover) {
  const wrap = el('div', { class: 'graph-svg-wrap' });
  const svg = sEl('svg', { viewBox: '0 0 340 132', preserveAspectRatio: 'none' });
  const nums = pts.map(p => p.v).filter(v => v !== null);
  if (nums.length >= 2) {
    const lo = Math.min(...nums), hi = Math.max(...nums), span = hi - lo || 1;
    let d = '';
    const coords = pts.map((p, i) => p.v === null ? null
      : ({ x: 12 + (i / Math.max(1, pts.length - 1)) * 316, y: 116 - ((p.v - lo) / span) * 96, pt: p }));
    coords.forEach((c, i) => { if (c) d += `${d && coords[i - 1] ? 'L' : 'M'}${c.x.toFixed(1)} ${c.y.toFixed(1)}`; });
    svg.append(sEl('path', { d, fill: 'none', stroke: color, 'stroke-width': 2 }));
    const cross = sEl('line', { x1: 0, y1: 8, x2: 0, y2: 122, stroke: 'var(--dim)', 'stroke-dasharray': '3 3', display: 'none' });
    const dot = sEl('circle', { r: 3.5, fill: color, display: 'none' });
    svg.append(cross, dot);
    svg.addEventListener('pointermove', e => {
      const rect = svg.getBoundingClientRect();
      const idx = Math.max(0, Math.min(pts.length - 1, Math.round(((e.clientX - rect.left) / Math.max(1, rect.width)) * (pts.length - 1))));
      const c = coords[idx];
      if (!c) { cross.setAttribute('display', 'none'); dot.setAttribute('display', 'none'); onHover(null); return; }
      cross.setAttribute('x1', c.x); cross.setAttribute('x2', c.x); cross.setAttribute('display', '');
      dot.setAttribute('cx', c.x); dot.setAttribute('cy', c.y); dot.setAttribute('display', '');
      onHover(c.pt);
    });
    svg.addEventListener('pointerleave', () => { cross.setAttribute('display', 'none'); dot.setAttribute('display', 'none'); onHover(null); });
  }
  wrap.append(svg);
  return wrap;
}
