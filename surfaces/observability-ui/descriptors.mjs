/**
 * What a host declares for a node, drawn as DOM: `kv`, `pills`, `table`, `sparkline`, `metrics` and
 * `action` descriptors, and the element builders and host dispatch that the panel shares with them.
 * Zero innerHTML for data — DOM nodes + textContent only.
 */

import { fmtRate, safeHexColor } from './model.mjs';

const SVG_NS = 'http://www.w3.org/2000/svg';
export const el = (tag, attrs = {}, text) => {
  const n = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (k === 'class') n.className = v;
    else n.setAttribute(k, String(v));
  }
  if (text !== undefined) n.textContent = text;
  return n;
};
export const sEl = (tag, attrs = {}, text) => {
  const n = document.createElementNS(SVG_NS, tag);
  for (const [k, v] of Object.entries(attrs)) n.setAttribute(k, String(v));
  if (text !== undefined) n.textContent = text;
  return n;
};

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
export function hostPending(options, key, button) {
  const entry = pendingByHost.get(options)?.get(key);
  if (entry) { entry.add(button); button.disabled = true; }
  return !!entry;
}
export async function dispatchHost(options, key, button, invoke) {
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
export const dispatchKey = (kind, node, id = '') => JSON.stringify([kind, node.address, id]);
const scalar = v => typeof v === 'string' || typeof v === 'number' || typeof v === 'boolean' ? String(v) : '';
const SCALED = ['ms', '%', 'B'];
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

export function sparklineSvg(pts, color) {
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
