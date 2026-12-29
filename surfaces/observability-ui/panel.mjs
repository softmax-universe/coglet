/**
 * Floating side panel & Find dialog:
 * - Minimized-by-default <details> I/O Contract & Schemas (IN / RESP / ALARM)
 * - Standard Metrics (Sparklines <-> hover-crosshair Graph across 5m|1h|6h|24h)
 * - Filterable Events (All|Signals|Exceptions|Patches) & Logs (WARN only + text)
 * Zero innerHTML for data — DOM nodes + textContent only.
 */

import { TIME_RANGES, aggregateTelemetry, normalizeMemories, fmtRate, safeHexColor, failedBelow, peerWires, wiresBetween, deepestSelectedOwner } from './model.mjs';
import { COLUMNS, NO_ROLE, bytes, clock, short } from './rows.mjs';
import { resizeEdge } from './resize.mjs';
import { el, sEl, sparklineSvg, viewDescriptors, renderDescriptors, hostPending, dispatchHost, dispatchKey } from './descriptors.mjs';

export { viewDescriptors, renderDescriptors };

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
function wireLines(wires) {
  const box = el('div', { class: 'peer-wires' });
  for (const w of wires.values()) {
    const way = WAYS[w.to && w.from ? 'both' : w.to ? 'to' : 'from'];
    box.append(el('div', {}, [way, w.stream, w.label].filter(Boolean).join(' · ')));
  }
  return box;
}

/** A row for each wire between the selected nodes: from and to, then its stream and label. */
function betweenSection(model, wires) {
  const sec = headed(`Wires Between Selected (${wires.length})`, [], ' selected-wires');
  if (!wires.length) { sec.append(el('div', { class: 'obs-empty' }, 'No wire between the selected nodes.')); return sec; }
  const list = el('div', { class: 'peer-list' });
  for (const w of wires) {
    const row = el('div', { class: 'wire-row' });
    row.append(el('div', {}, `${model.nodes.get(w.source).address} → ${model.nodes.get(w.target).address}`),
      el('div', { class: 'peer-wires' }, [w.stream, w.label].filter(Boolean).join(' · ')));
    list.append(row);
  }
  sec.append(list);
  return sec;
}

const RANGE_MINUTES = { '5m': 5, '1h': 60, '6h': 360, '24h': 1440 };
const within = (node, root) => {
  while (node && node !== root) node = node.parentNode;
  return !!root && node === root;
};
const costOf = COLUMNS.find(c => c.key === 'spent').show;
const hasMetricCards = views => views.some(d => d && Object.getPrototypeOf(d) === Object.prototype && d.type === 'metrics'
  && Array.isArray(d.items) && d.items.some(m => m && typeof m === 'object'));

/**
 * For a list of several nodes that the cap cut: what the heading counts against, and a line that says how many
 * entries are not in the panel. Both are counted from the nodes' own lists. One node's list is never cut.
 */
function leftOut(nodes, list, kind) {
  const total = nodes.reduce((sum, n) => sum + n.telemetry[kind].length, 0), kept = list.length;
  if (nodes.length < 2 || total <= kept) return { of: '', note: [] };
  return { of: ` of ${total}`, note: [el('div', { class: 'obs-empty obs-left-out' }, `${kept} of ${total} ${kind} kept, ${total - kept} left out`)] };
}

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

export function createPanel(rootEl, callbacks, options = {}) {
  const hostTabs = createHostTabs(options.inspectorTabs);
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
    // What a reader works on, kept while the selection and scope stay the same: `send`, `memories` and
    // `olderFor`, the range whose older events are shown.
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
  // Takes the focus when the tab it was in goes away and no tabs are left.
  const titleEl = el('h2', { tabindex: -1 });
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
  const tabs = [...['overview', 'patches', 'memories'].map(key => ({ key, label: key[0].toUpperCase() + key.slice(1) })), ...hostTabs.entries].map(({ key, label }) => {
    const button = el('button', { type: 'button', role: 'tab', 'data-tab': key }, label);
    button.addEventListener('click', () => { state.tab = key; rerender(); });
    button.addEventListener('keydown', e => {
      const keys = ['ArrowLeft', 'ArrowRight', 'Home', 'End'];
      if (!keys.includes(e.key)) return;
      e.preventDefault();
      const offered = tabs.filter(t => !t.hidden), index = offered.indexOf(button);
      const next = e.key === 'Home' ? 0 : e.key === 'End' ? offered.length - 1
        : (index + (e.key === 'ArrowRight' ? 1 : -1) + offered.length) % offered.length;
      offered[next].click(); offered[next].focus();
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

  /** For several nodes, whose events are in one list, each says which of them has it, and its source if that is another. */
  function renderEvents(telemetry, nodes) {
    const owners = nodes.length > 1 ? new Map(nodes.flatMap(n => n.telemetry.events.map(e => [e, n.address]))) : null;
    if (!telemetry.events.length) { const sec = headed('Events (0)'); sec.append(el('div', { class: 'obs-empty' }, 'No events reported.')); return sec; }
    const pills = el('div', { class: 'obs-pill-group' });
    const filters = [['all', 'All'], ['signal', 'Signals'], ['exception', 'Exceptions'], ['patch', 'Patches']];
    pills.append(...filters.map(([k, lbl]) => buttonEl({ pressed: state.eventFilter === k, 'data-focus': `events:${k}` }, lbl,
      () => { state.eventFilter = k; rerender(); })));
    const rangeMaxMin = RANGE_MINUTES[state.timeRange] ?? 60;
    const ofKind = telemetry.events.filter(e => state.eventFilter === 'all'
      || (state.eventFilter === 'signal' && (e.kind === 'signal' || e.kind === 'policy' || e.kind === 'lifecycle'))
      || e.kind === state.eventFilter);
    const older = ofKind.filter(e => e.ageMin > rangeMaxMin).length;
    const all = state.kept.olderFor === state.timeRange;
    const filtered = all ? ofKind : ofKind.filter(e => e.ageMin <= rangeMaxMin);
    const cut = leftOut(nodes, telemetry.events, 'events');
    const sec = headed(`Events (${filtered.length}${cut.of})`, [pills]);
    sec.append(...cut.note);
    // Says why the range leaves events out. Some are older than any range, so they are shown from here.
    const olderRow = el('div', { class: 'older-events' });
    if (older) olderRow.append(el('span', { class: 'obs-empty' }, `${older} older than ${state.timeRange}`),
      buttonEl({ class: 'btn-outline', 'data-focus': 'events:older', 'aria-label': all ? 'Hide older events' : 'Show older events' },
        all ? 'Hide' : 'Show', () => { state.kept.olderFor = all ? null : state.timeRange; rerender(); }));
    if (!filtered.length) { sec.append(older ? olderRow : el('div', { class: 'obs-empty' }, 'No matching events.')); return sec; }
    const list = el('div', { class: 'event-list' });
    for (const ev of filtered) {
      const row = el('div', { class: 'event-row' });
      const eh = el('div', { class: 'event-head' });
      const kindCls = ['signal', 'policy', 'exception', 'patch', 'lifecycle'].includes(ev.kind) ? ev.kind : 'signal';
      eh.append(el('span', { class: `ev-badge ${kindCls}` }, ev.kind), el('span', { class: 'ev-type' }, ev.type), el('span', { class: 'ev-ts' }, ev.ts));
      row.append(eh);
      const owner = owners?.get(ev);
      if (owner) row.append(el('div', { class: 'ev-payload ev-origin' }, ev.source && ev.source !== owner ? `${owner} · from ${ev.source}` : owner));
      if (ev.summary) row.append(el('div', { class: 'ev-summary' }, ev.summary));
      if (ev.payload) row.append(el('div', { class: 'ev-payload' }, ev.payload));
      list.append(row);
    }
    sec.append(list);
    if (older) sec.append(olderRow);
    return sec;
  }

  function renderLogs(telemetry, nodes) {
    const cut = leftOut(nodes, telemetry.logs, 'logs');
    const sec = headed(cut.of ? `Logs (${telemetry.logs.length}${cut.of})` : 'Logs');
    sec.append(...cut.note);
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
    if (!telemetry.patches.length) sec.append(el('div', { class: 'obs-empty' }, 'No patches'));
    for (const p of telemetry.patches) {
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
    const inSelection = id => deepestSelectedOwner(model, id, selectedIds) !== null; // as in peerWires
    const wire = e => [peer(e.source), peer(e.target), e.stream, e.label];
    try { return JSON.stringify([
      nodes.map(({ stats, note, x, y, w, h, ...n }) => [n, model.nodes.get(n.parentId)?.label]),
      nodes.length > 1 ? nodes.map(n => n.note) : null, // only the list of several nodes shows notes
      model.edges.filter(e => inSelection(e.source) !== inSelection(e.target)).map(wire),
      wiresBetween(model, selectedIds).map(wire),
      nodes.length === 1 ? viewDescriptors(options, nodes[0], 'inspectorSections') : null,
      nodes.length === 1 ? failedBelow(model, nodes[0].id) : null,
      typeof options.onQueryMemories === 'function', // offers the Memories tab and its query
    ], (key, value) => (key.startsWith('_') ? undefined : value)); } catch { return null; }
  }

  /** An update that changes nothing here leaves the panel alone, with its focus, its selected text and what is typed in it. */
  function update(model, selectedIds) {
    const content = model && selectedIds.size ? contentOf(model, selectedIds) : '';
    // Availability and host dependencies are checked even when built-in content is unchanged.
    const retiredFocus = within(body.getRootNode?.().activeElement, body.querySelector('.host-inspector-tab'));
    const prior = hostTabs.run();
    const offered = hostTabs.offer(model, model ? [...selectedIds].map(id => model.nodes.get(id)).filter(Boolean) : [], JSON.stringify([model?.scope, ...selectedIds]));
    const hostState = JSON.stringify(offered.map(d => d.key));
    const hostSame = hostState === state.hostState && prior === hostTabs.run();
    state.hostState = hostState;
    if (hostSame && content && content === state.content && !aside.hidden && JSON.stringify([model.scope, ...selectedIds]) === state.selectionKey) {
      state.lastModel = model;
      if (state.summary?.section) updateNumbers([...selectedIds].map(id => model.nodes.get(id)).filter(Boolean));
      return;
    }
    state.content = content;
    render(model, selectedIds, retiredFocus);
  }

  // Drawing replaces the elements of the panel. A reader of the same node keeps the patches they
  // opened, the log filter they are typing in, their event draft and their memory query.
  function render(model, selectedIds, retiredFocus = false) {
    const key = JSON.stringify([model?.scope, ...selectedIds]);
    const same = key === state.selectionKey, tab = state.tab;
    const filter = body.querySelector('.log-filter-input');
    const caret = filter && filter === body.getRootNode?.().activeElement ? [filter.selectionStart, filter.selectionEnd] : null;
    // Kept elements are put back into new sections, which takes the focus from them.
    const active = body.getRootNode?.().activeElement;
    const focusKey = within(active, aside) ? active.getAttribute?.('data-focus') : null; // names a control that is made anew
    const hostHeld = within(active, body.querySelector('.host-inspector-tab'));
    const held = hostHeld || [logsEdge, state.kept.send?.drawer, state.kept.memories?.form].some(part => within(active, part));
    const range = held && typeof active.selectionStart === 'number'
      ? [active.selectionStart, active.selectionEnd, active.selectionDirection] : null;
    const scrolled = held ? active.scrollTop : 0;
    const opened = new Set([...body.querySelectorAll('details[data-key]')].filter(d => d.open).map(d => d.dataset.key));
    const inside = retiredFocus || within(active, aside);
    draw(model, selectedIds, key);
    if (!same || aside.hidden) return;
    // The update took away the chosen tab, or the tab that has the focus.
    const gone = tab !== state.tab || (tabs.includes(active) && !shown(active));
    for (const d of body.querySelectorAll('details[data-key]')) d.open = opened.has(d.dataset.key);
    const again = focusKey ? [...aside.querySelectorAll('[data-focus]')].find(n => n.getAttribute('data-focus') === focusKey) : null;
    again?.focus({ preventScroll: true });
    // What had the focus may have gone with the tab: it must not fall to the page.
    if ((gone || hostHeld || retiredFocus) && inside && !again && !shown(active)) (tabbar.hidden ? titleEl : tabs.find(b => !b.hidden && b.dataset.tab === state.tab)).focus({ preventScroll: true });
    if (held && shown(active)) {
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

  /** In the panel, with nothing around it hidden. */
  function shown(node) {
    while (node && node !== aside && !node.hidden) node = node.parentNode;
    return node === aside;
  }

  function draw(model, selectedIds, key) {
    // Another selection or scope drops the draft and the query, also an answer still under way.
    if (key !== state.selectionKey) { state.tab = 'overview'; state.selectionKey = key; state.generation++; state.kept = {}; state.toTop = true; }
    const selNodes = model ? [...selectedIds].map(id => model.nodes.get(id)).filter(Boolean) : [];
    const hostOffered = hostTabs.offer(model, selNodes, key);
    state.summary = null;
    state.lastModel = model;
    state.lastSelectedIds = new Set(selectedIds);
    if (!model || selectedIds.size === 0) { aside.hidden = true; return; }
    aside.hidden = false;
    if (!selNodes.length) { aside.hidden = true; return; }
    // It is read from the top. Only now: a hidden element takes no scroll position, and the node may come later.
    if (state.toTop) { body.scrollTop = 0; state.toTop = false; }

    const telemetry = aggregateTelemetry(selNodes);
    // A control that can change nothing is not shown. The ranges only differ in events older than the shortest
    // one and no older than the longest.
    const measured = telemetry.metrics.length > 0;
    modeGroup.hidden = !measured;
    rangeGroup.hidden = !measured && !telemetry.events.some(e =>
      e.ageMin > RANGE_MINUTES[TIME_RANGES[0]] && e.ageMin <= RANGE_MINUTES[TIME_RANGES.at(-1)]);
    const offered = {
      overview: true,
      patches: telemetry.patches !== undefined,
      memories: telemetry.memories !== undefined || (selNodes.length === 1 && typeof options.onQueryMemories === 'function'),
    };
    for (const def of hostOffered) offered[def.key] = true;
    if (!Object.hasOwn(offered, state.tab) || !offered[state.tab]) state.tab = 'overview';
    tabs.forEach(b => { b.hidden = !Object.hasOwn(offered, b.dataset.tab) || !offered[b.dataset.tab]; });
    tabbar.hidden = !offered.patches && !offered.memories && !hostOffered.length;
    if (!hostOffered.some(d => d.key === state.tab)) hostTabs.stop();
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
      descEl.textContent = 'Overview lists the direct wires between the selected nodes and, apart from them, any peers outside the selection.';
      stateEl.hidden = true;
      stateEl.textContent = '';
      const sec = el('section', { class: 'sp-section' });
      const pills = el('div', { class: 'multi-pill-list' });
      for (const n of selNodes) {
        const pill = el('div', { class: 'multi-pill' });
        const what = el('div', { class: 'multi-what' }), why = n.note || n.subtitle;
        what.append(el('div', {}, n.address), el('div', { class: 'multi-status' }, `Status: ${n.status || 'unknown'}`));
        if (why) what.append(el('div', { class: 'multi-why' }, why));
        pill.append(what, buttonEl({ 'aria-label': `Remove ${n.label}`, 'data-focus': `remove:${n.id}` }, '×', () => callbacks.onToggleMulti(n.id)));
        pills.append(pill);
      }
      sec.append(pills);
      if (state.tab === 'overview') body.append(sec, betweenSection(model, wiresBetween(model, selectedIds)));
    }

    if (hostOffered.some(d => d.key === state.tab)) { body.append(hostTabs.show(state.tab, options)); return; }
    if (state.tab === 'patches') { body.append(renderPatches(telemetry)); return; }
    if (state.tab === 'memories') { body.append(renderMemories(selNodes, telemetry)); return; }
    state.summary = renderSummary(selNodes, telemetry, numberLists(selNodes, views), views);
    if (state.summary.section) body.append(state.summary.section);
    body.append(renderEvents(telemetry, selNodes), renderLogs(telemetry, selNodes));

    // Connected peers: the address selects only that peer, + adds it into the multi-select
    const peers = peerWires(model, selectedIds);
    if (peers.size) {
      body.append(listSection(`Connected Peers (${peers.size})`, [...peers.keys()].filter(pid => model.nodes.has(pid)).map(pid => [
        buttonEl({ class: 'peer-open', 'data-open-peer': pid, 'data-focus': `open:${pid}`, title: 'Select only this peer and bring it into view' }, model.nodes.get(pid).address, () => callbacks.onFocusAndSelect(pid)),
        buttonEl({ class: 'btn-outline', 'data-add-peer': pid, 'data-focus': `add:${pid}`, title: 'Add to multi-select' }, '+', () => callbacks.onToggleMulti(pid)),
        wireLines(peers.get(pid)),
      ]), ' connected-peers'));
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
        || `${n.address} ${n.label} ${n.role ?? ''} ${n.description} ${n.status} ${n.note ?? ''} ${n.subtitle ?? ''} ${n.stats?.pid ?? ''} ${n.stats?.owner ?? ''}`
          .toLowerCase().includes(q));
      // The name typed goes first, or the limit of 20 can hide it behind nodes that only mention it.
      const rank = n => {
        const name = n.label.toLowerCase();
        return name === q ? 0 : name.startsWith(q) ? 1 : name.includes(q) || n.address.toLowerCase().includes(q) ? 2 : 3;
      };
      if (q) matches.sort((a, b) => rank(a) - rank(b)); // a stable sort: tree order within each group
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
      hostTabs.stop();
      state.generation++; // an answer still under way is not shown
      if (state.kept.memories) { state.kept.memories.asked = false; state.kept.memories.result.replaceChildren(); }
      state.content = null; // so that the next update draws again, even one that brings the same patches back
      rerender();
    },
    setTimeRange(r) { state.timeRange = r; syncToolbar(); rerender(); },
    closeSearch() { if (searchDlg.open) searchDlg.close(); },
    searchOpen: () => searchDlg.open,
    resetState() { hostTabs.stop(); state.tab = 'overview'; state.selectionKey = ''; state.generation++; if (searchDlg.open) searchDlg.close(); state.ioOpen = false; state.selectedMetricKey = null; state.eventFilter = 'all'; state.logWarnOnly = false; state.logQuery = ''; },
    destroy() { hostTabs.destroy(); state.generation++; if (searchDlg.open) searchDlg.close(); aside.remove(); searchDlg.remove(); },
  };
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

function createHostTabs(definitions = []) {
  if (!Array.isArray(definitions)) throw new TypeError('inspectorTabs must be an array');
  const keys = new Set(['overview', 'patches', 'memories']);
  const entries = definitions.map(def => {
    if (!def || typeof def.key !== 'string' || !/^[a-z][a-z0-9_-]*$/.test(def.key)
      || keys.has(def.key) || typeof def.label !== 'string' || !def.label.trim()
      || typeof def.render !== 'function' || (def.available !== undefined && typeof def.available !== 'function')
      || (def.revision !== undefined && typeof def.revision !== 'function')) {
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
    if (!context || context.selectionKey !== selectionKey) stop();
    context = Object.freeze({ model, nodes: Object.freeze([...nodes]), scope: model?.scope, selectionKey });
    const offered = entries.filter(def => {
      if (!nodes.length) return false;
      try { return !def.available || def.available(context) === true; } catch { return false; }
    });
    if (active && (!offered.some(def => def.key === active.key)
      || !Object.is(active.revision, revision(entries.find(def => def.key === active.key))))) stop();
    return offered;
  }
  // Default dependencies are selected node data, not normalization/layout object identities.
  function revision(def) {
    try {
      const value = def.revision ? def.revision(context)
        : JSON.stringify(context.nodes.map(({ x, y, w, h, ...node }) => node));
      if (value !== null && !['string', 'number', 'boolean', 'undefined'].includes(typeof value)) throw new TypeError('Invalid revision');
      return value;
    } catch { return Symbol('uncomparable'); }
  }
  function show(key, options) {
    const def = entries.find(d => d.key === key);
    if (!def || destroyed) { stop(); return null; }
    if (active?.key === key) return active.box;
    stop();
    const captured = context;
    const run = { key, revision: revision(def), box: el('div', { class: 'host-inspector-tab', role: 'tabpanel' }), controller: new AbortController(), cleanups: new Set() };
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
      Promise.resolve(def.render(Object.freeze({ ...captured, signal: run.controller.signal, onCleanup })))
        .then(sections => {
          if (!current()) return;
          if (!Array.isArray(sections)) throw new TypeError('Host tab must return descriptors');
          const single = captured.nodes.length === 1;
          run.box.replaceChildren(renderDescriptors(sections, single ? captured.nodes[0] : { address: '', id: '' },
            single ? options : { ...options, onViewAction: undefined }));
        }).catch(fail);
    } catch { fail(); }
    return run.box;
  }
  return { entries, offer, show, stop, run: () => active, destroy() { destroyed = true; stop(); context = null; } };
}
