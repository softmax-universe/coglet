/**
 * What the table shows, as plain data: rates from counters, one row per node, sums, order.
 * No DOM. A number that no host reported stays null and is never shown as 0.
 */
import { tokenTest } from './fleet.mjs';

/** Said of a coglet that has no role where others have one. */
export const NO_ROLE = 'No role stated';

const MINUTE = 60_000;
const KEPT_MS = 1.5 * MINUTE; // rates cover the last minute; after a longer gap between readings a node begins again
const APART_MS = 4_000; // samples closer than this replace each other
/** Counters, which only shrink when they began again. */
const GROWING = ['steps', 'failed', 'sent', 'busySeconds', 'cpuSeconds', 'tokensIn', 'tokensOut', 'costUsd', 'unpriced'];
const GAUGES = ['waiting', 'tokensPerMin', 'rssBytes'];

/** How far back a sparkline goes -> [ms in one bar, bars]. Bars begin at whole multiples of their length. */
export const WINDOWS = Object.freeze({
  '5m': [15_000, 20], '1h': [3 * MINUTE, 20], '6h': [15 * MINUTE, 24], '24h': [60 * MINUTE, 24],
});

/** Samples of each node's counters, for rates over the last minute. */
export class Rates {
  #seen = new Map();

  add(id, stats) {
    if (!stats || stats.at === null) return;
    let list = this.#seen.get(id);
    if (!list) this.#seen.set(id, list = []);
    const last = list.at(-1);
    if (last && stats.at <= last.at) return;
    // A counter shrank against the last reading that had it; one that is missing says nothing.
    const shrank = k => stats[k] !== null && stats[k] < list.findLast(s => s[k] !== null)?.[k];
    if (last && (stats.at - last.at > KEPT_MS || stats.pid !== last.pid || GROWING.some(shrank))) list.length = 0;
    if (list.length > 1 && stats.at - list.at(-2).at < APART_MS) list.pop();
    list.push(stats);
    while (list.length > 2 && list[1].at <= stats.at - KEPT_MS) list.shift();
  }

  /** Forgets nodes that are gone. */
  keep(has) { for (const id of this.#seen.keys()) if (!has(id)) this.#seen.delete(id); }
  clear() { this.#seen.clear(); }

  /** Growth per minute of a counter over the last minute, or over what was seen of it. */
  perMinute(id, key) {
    const list = this.#seen.get(id), b = list?.at(-1);
    if (!b || list.length < 2 || b[key] === null) return null;
    let a = list[0];
    for (const s of list) { if (s.at > b.at - MINUTE) break; a = s; }
    return a[key] === null ? null : (Math.max(0, b[key] - a[key]) * MINUTE) / (b.at - a.at);
  }
}

// ----------------------------------------------------------------- sparklines

/**
 * What the page saw of each node's numbers since it was opened, in the bars of every window.
 * Only bars in which something was not 0 take room.
 */
export class Trends {
  #seen = new Map();
  #since = Infinity;
  #now = 0;

  add(id, stats) {
    if (!stats || stats.at === null) return;
    const { at } = stats;
    this.#since = Math.min(this.#since, at); this.#now = Math.max(this.#now, at);
    let h = this.#seen.get(id);
    if (!h) this.#seen.set(id, h = { at, pid: stats.pid, last: {}, bars: Object.fromEntries(Object.keys(WINDOWS).map(w => [w, new Map()])) });
    if (at < h.at) return;
    // Nobody measured the time of a gap: nothing is spread over it, and the bars from before it stay.
    if (at - h.at > KEPT_MS) { h.at = at; h.last = {}; }
    const parts = [];
    // A program that began again did what it did at a time nobody knows, also for a counter it reports only later.
    if (stats.pid !== h.pid) h.last = {};
    for (const k of GROWING) {
      if (stats[k] === null) continue;
      const was = h.last[k];
      h.last[k] = { n: stats[k], at };
      if (was && at > was.at && stats[k] > was.n) parts.push([k, was.at, stats[k] - was.n]);
    }
    for (const k of GAUGES) if (stats[k] > 0) parts.push([k, h.at, stats[k]]);
    h.at = at; h.pid = stats.pid;
    if (!parts.length) return;
    for (const [w, [step, count]] of Object.entries(WINDOWS)) {
      const bars = h.bars[w], last = Math.floor(at / step), first = last - count + 1;
      for (const i of bars.keys()) if (i < first) bars.delete(i);
      for (const [k, from, n] of parts) {
        for (let i = Math.max(first, Math.floor(from / step)); i <= last; i++) {
          let bar = bars.get(i);
          if (!bar) bars.set(i, bar = {});
          if (GAUGES.includes(k)) bar[k] = Math.max(bar[k] ?? 0, n);
          // Growth is spread over the time it took.
          else bar[k] = (bar[k] ?? 0) + (n * (Math.min(at, (i + 1) * step) - Math.max(from, i * step))) / (at - from);
        }
      }
    }
  }

  /** Forgets nodes that are gone. */
  keep(has) { for (const id of this.#seen.keys()) if (!has(id)) this.#seen.delete(id); }
  clear() { this.#seen.clear(); this.#since = Infinity; this.#now = 0; }

  /** In the form in which a host tells its history (`loadTrends`). */
  view(window) {
    const [step, count] = WINDOWS[window], end = (Math.floor(this.#now / step) + 1) * step, nodes = {};
    for (const [id, h] of this.#seen) {
      for (const [i, bar] of h.bars[window]) {
        const at = i - (end / step - count);
        if (at < 0) continue;
        nodes[id] ??= {};
        for (const [k, n] of Object.entries(bar)) (nodes[id][k] ??= Array(count).fill(0))[at] = n;
      }
    }
    return { step, count, end, now: this.#now, since: this.#since, nodes };
  }
}

/** Whether a host's answer can be drawn. */
export const isHistory = h => !!h && typeof h === 'object' && !!h.nodes && typeof h.nodes === 'object'
  && ['step', 'count', 'end', 'now', 'since'].every(k => Number.isFinite(h[k])) && h.step > 0 && h.count > 0 && h.count <= 1000;

/**
 * The bars of the columns for one history: `{ step, count, end, now, since, nodes }`, times in ms, where
 * `nodes` has by id the growth of the counters in each bar and the most that the other numbers were,
 * oldest first. What is not in there was 0. Bars from before `since` are null.
 */
export function linesOf({ step, count, end, now, since, nodes }, rows) {
  // A bar that is only partly over counts for its part, but one that just began does not say much yet.
  const minutes = Array.from({ length: count }, (_, i) => {
    const from = end - (count - i) * step, seen = Math.min(now, from + step) - Math.max(since, from);
    return seen > 0 ? Math.max(seen, step / 4) / MINUTE : null;
  });
  const sumOf = (list) => {
    const parts = list.filter(Boolean);
    if (parts.length < 2) return parts[0] ?? null;
    const sum = {};
    for (const part of parts) {
      for (const [k, series] of Object.entries(part)) {
        const to = sum[k] ??= Array(count).fill(0);
        for (let i = 0; i < count; i++) to[i] += series[i] || 0;
      }
    }
    return sum;
  };
  const own = (id) => {
    const seen = Object.hasOwn(nodes, id) ? nodes[id] : null;
    if (!seen || typeof seen !== 'object') return null;
    const { own: v } = rows.get(id);
    const series = Object.fromEntries(Object.entries(seen).filter(([, s]) => Array.isArray(s)));
    // As for the numbers: processor time is not divided by the steps of others, and tokens count once.
    if (v.steps !== null && series.busySeconds) series.stepSeconds = series.busySeconds;
    // Nor do failures count as steps where no steps were told.
    if ((v.steps !== null || series.steps) && series.failed) series.stepFailed = series.failed;
    if (v.tokensEver !== null) delete series.tokensPerMin;
    return series;
  };
  const sums = new Map();
  let every;
  const all = () => (every === undefined ? every = sumOf([...rows.values()].filter(r => r.counted).map(r => own(r.id))) : every);
  const below = (r) => {
    if (!sums.has(r.id)) {
      const kids = sumOf(r.kids.map(k => below(rows.get(k))));
      sums.set(r.id, r.container ? kids ?? own(r.id) : sumOf([own(r.id), kids]));
    }
    return sums.get(r.id);
  };
  const draw = (column, series) => minutes.map((m, i) => (m === null ? null : column.line(k => series?.[k]?.[i] || 0, m)));
  return {
    /** The bars of a row, `whole` with everything below it. */
    of: (column, r, whole) => draw(column, whole ? below(r) : own(r.id)),
    total: column => draw(column, all()),
    /** Whether a call in this time told no price; without a row, any call at all. */
    unpriced: (r, whole) => !!(!r ? all() : whole ? below(r) : own(r.id))?.unpriced?.some(n => n > 0),
  };
}

// ---------------------------------------------------------------------- state

/** status -> [word in the table, group in the summary] */
const STATES = {
  running: ['run', 'running'], healthy: ['ok', 'running'], idle: ['idle', 'idle'],
  paused: ['paused', 'paused'], attention: ['check', 'paused'], stopped: ['stop', 'stopped'],
  faulted: ['FAULT', 'failing'], degraded: ['FAULT', 'failing'], error: ['ERROR', 'failing'],
};
export const GROUPS = Object.freeze(['running', 'failing', 'paused', 'idle', 'stopped', 'unknown']);
export const stateOf = status => (Object.hasOwn(STATES, status) ? STATES[status] : ['?', 'unknown']);
/** The words of the table, the worst first; those in one list sort alike. */
const SEVERITY = [['ERROR', 'FAULT'], ['check'], ['?'], ['paused'], ['run', 'ok'], ['idle'], ['stop']];
const severity = word => SEVERITY.findIndex(alike => alike.includes(word));

// ----------------------------------------------------------------------- rows

const SUMMED = ['cpu', 'cost', 'unpriced', 'spent', 'unpricedEver', 'busy', 'rate', 'failRate', 'sent', 'waiting', 'tokens', 'rss', 'steps', 'failed', 'time', 'stepRate', 'stepBusy', 'stepTime', 'stepFailed'];
const add = (a, b) => (a === null ? b : b === null ? a : a + b);

/** Time per step: of the last minute, or since the counters began if there was no step in it. */
function stepMs(v) {
  if (v.stepBusy > 0 && v.stepRate > 0) return (v.stepBusy * MINUTE) / v.stepRate;
  return v.stepTime > 0 && v.steps + v.stepFailed > 0 ? (v.stepTime * 1000) / (v.steps + v.stepFailed) : null;
}

function valuesOf(n, rates) {
  const s = n.stats, per = key => (s ? rates.perMinute(n.id, key) : null);
  const done = per('steps'), failRate = per('failed'), busy = per('busySeconds'), cpu = per('cpuSeconds');
  const v = {
    // Steps of one coglet never overlap, but one that ends counts all its time at once.
    busy: busy === null ? null : s.steps === null ? busy / 60 : Math.min(1, busy / 60),
    // Failures alone are no count of steps.
    rate: (done === null ? null : add(done, failRate)) ?? n.load?.runsPerMin ?? null,
    failRate, sent: per('sent'),
    waiting: s?.waiting ?? null, rss: s?.rssBytes ?? null,
    tokens: add(per('tokensIn'), per('tokensOut')) ?? s?.tokensPerMin ?? n.load?.tokensPerMin ?? null,
    tokensEver: s ? add(s.tokensIn, s.tokensOut) : null,
    cpu: cpu === null ? null : cpu / 60, cpuTime: s?.cpuSeconds ?? null,
    // Calls whose price nobody told are missing in the cost.
    cost: per('costUsd'), unpriced: per('unpriced'), spent: s?.costUsd ?? null, unpricedEver: s?.unpriced ?? null,
    sentTotal: s?.sent ?? null, steps: s?.steps ?? null, failed: s?.failed ?? null, time: s?.busySeconds ?? null,
  };
  // Processor time is not time in steps, and must not be divided by the steps of others.
  if (v.steps === null) v.stepRate = v.stepBusy = v.stepTime = v.stepFailed = null;
  else { v.stepRate = v.rate; v.stepBusy = v.busy; v.stepTime = v.time; v.stepFailed = v.failed; }
  return { ...v, ms: stepMs(v) };
}

/** What a folder says of everything in it: one failure counts most, then that something runs. */
const LOUDEST = ['failing', 'running', 'paused', 'unknown', 'idle', 'stopped'];
const louder = (a, b) => (LOUDEST.indexOf(b.group) < LOUDEST.indexOf(a.group) ? b : a);
/** The groups of a folder that has something to say itself. */
const AMISS = ['failing', 'paused', 'unknown'];

/**
 * One row per node, in the order of the tree. `sum` is a row's values with everything below it,
 * and `branch` the state (`word`, `group`) that stands for all of that.
 */
export function rowsOf(model, rates) {
  const rows = new Map();
  const visit = (id, depth, prefix) => {
    const n = model.nodes.get(id), kids = model.childrenMap.get(id) || [];
    const [word, group] = stateOf(n.status);
    const own = valuesOf(n, rates);
    const row = {
      id, depth, kids, prefix, address: n.address, name: n.label, word, group, own, sum: own, below: 0,
      parent: n.parentId, branch: { word, group },
      // It only holds others, so it is no process itself.
      container: kids.length > 0 && !n.stats && n.cogletType !== 'coglet' && ['cogent', 'group', 'location'].includes(n.kind),
      type: n.cogletType || n.kind, note: n.note ?? (n.role === null ? n.subtitle : n.role || NO_ROLE), role: n.role ?? '',
      subtitle: n.subtitle, unstated: n.note === null && n.role === '', owner: n.stats?.owner || '', code: n.stats?.code || '',
      pid: n.stats?.pid ?? null, silent: !n.stats && !n.load,
      status: n.status, fields: n.fields, coglet: n.cogletType === 'coglet',
      // The numbers of `sum` that lack a part, because something below did not report it.
      partial: new Set(),
    };
    // What is outside, such as an adapter, is listed and is no coglet, unless it reports numbers like one.
    row.counted = !row.container && (n.kind !== 'external' || !!n.stats);
    rows.set(id, row);
    const inside = depth === 0 && id === model.rootId ? '' : `${prefix}${n.label}/`;
    if (kids.length) {
      // What a container says of itself is about what it holds already.
      const sum = row.container ? Object.fromEntries(SUMMED.map(k => [k, null])) : { ...own };
      let loudest = null;
      // A coglet with coglets below adds its own numbers too, so one it lacks is missing from the sum.
      if (!row.container && row.counted) for (const key of SUMMED) if (own[key] === null) row.partial.add(key);
      for (const k of kids) {
        const kid = visit(k, depth + 1, inside);
        for (const key of SUMMED) {
          sum[key] = add(sum[key], kid.sum[key]);
          if (kid.partial.has(key) || (kid.counted && kid.own[key] === null)) row.partial.add(key);
        }
        row.below += kid.below + (kid.counted ? 1 : 0);
        loudest = loudest ? louder(loudest, kid.branch) : kid.branch;
      }
      if (loudest.group === 'failing' || (row.container && !AMISS.includes(group))) row.branch = loudest;
      if (row.container) for (const key of SUMMED) sum[key] ??= own[key];
      row.sum = { ...sum, ms: stepMs(sum) };
    }
    return row;
  };
  for (const id of [model.rootId, ...model.externals, ...model.substrates]) visit(id, 0, '');
  return rows;
}

export function summaryOf(rows) {
  const groups = Object.fromEntries(GROUPS.map(g => [g, 0])), sum = Object.fromEntries(SUMMED.map(k => [k, null]));
  let count = 0;
  for (const r of rows.values()) {
    if (!r.counted) continue;
    count++; groups[r.group]++;
    for (const k of SUMMED) sum[k] = add(sum[k], r.own[k]);
  }
  return { count, groups, sum };
}

/** What a state's chip says. The paused group also has the rows to check, which it names apart. */
export function chipText(rows, group) {
  const words = new Map();
  for (const r of rows.values()) {
    if (!r.counted || r.group !== group) continue;
    const word = r.word === 'check' ? r.word : group;
    words.set(word, (words.get(word) ?? 0) + 1);
  }
  // A chosen chip stays when its last row is gone.
  if (!words.size) return `0 ${group}`;
  return [...words].sort(([a], [b]) => a.localeCompare(b)).map(([word, n]) => `${n} ${word}`).join(', ');
}

// A row to check needs somebody, so it is never left out, whatever it does.
const isActive = r => r.own.busy > 0 || r.own.rate > 0 || r.own.failRate > 0 || r.own.waiting > 0 || r.own.tokens > 0
  || r.group === 'failing' || r.word === 'check' || (r.own.steps === null && r.own.time === null && r.group === 'running');

/** Whether only some rows are asked for. Then the tree shows every match, folded or not. */
export const isNarrowed = view => view.query.trim() !== '' || !!view.group || view.activeOnly;

/**
 * Folds branches that were not in `known` before, so that the tree has about `most` rows. The way down
 * to the first choice is open, however much is there. Below it, level by level, the largest branches
 * stay folded until the others fit. Those of one size are treated alike.
 */
export function foldToFit(rows, collapsed, known, most) {
  let level = [...rows.values()].filter(r => r.parent === null), count = level.length;
  const open = new Set();
  for (let top = true; level.length;) {
    const inside = list => list.flatMap(r => r.kids.map(k => rows.get(k)));
    const old = inside(level.filter(r => known.has(r.id) && !collapsed.has(r.id)));
    let fresh = level.filter(r => r.kids.length && !known.has(r.id));
    const fits = () => count + old.length + inside(fresh).length <= most;
    top &&= level[0].parent === null || level.length === 1;
    while (!top && fresh.length && !fits()) {
      const largest = Math.max(...fresh.map(r => r.kids.length));
      fresh = fresh.filter(r => r.kids.length < largest);
    }
    for (const r of fresh) open.add(r.id);
    level = [...old, ...inside(fresh)];
    count += level.length;
  }
  for (const r of rows.values()) {
    if (!r.kids.length || known.has(r.id)) continue;
    known.add(r.id);
    if (!open.has(r.id)) collapsed.add(r.id);
  }
}

/** Text in its order, with the numbers in it as numbers: worker-2 before worker-10. One for all, as making one is dear. */
const { compare: byText } = new Intl.Collator(undefined, { numeric: true });

/** What plain words of the filter are looked for in. */
export const textOf = r => `${r.prefix}${r.name} ${r.address} ${r.role} ${r.note} ${r.subtitle} ${r.word} ${r.group} ${r.type} ${r.owner} ${r.code} ${r.pid ?? ''}`.toLowerCase();

/**
 * The rows to show, in order.
 * @param {object} view `sort` (column key), `down` (largest first), `tree`, `query`, `group`,
 *   `activeOnly`, `collapsed` (ids); `language` reads words such as `state:paused` or `wait>0`; `held` (id -> place) keeps an earlier order
 */
export function shownRows(rows, view) {
  const words = view.query.trim().toLowerCase().split(/\s+/).filter(Boolean);
  const tests = words.map(w => (view.language && tokenTest(w)) || (r => textOf(r).includes(w)));
  const fits = (r) => {
    if (view.group && (r.group !== view.group || !r.counted)) return false;
    if (view.activeOnly && !isActive(r)) return false;
    return tests.every(t => t(r));
  };
  const narrowed = isNarrowed(view);
  const column = COLUMNS.find(c => c.key === view.sort) ?? COLUMNS[0];
  // A branch stands where all that is in it puts it, so it does not jump when it is folded.
  // STATE goes by how bad it is, not by the letters of the word.
  const valueIn = r => (column.key === 'word' ? severity(view.tree ? r.branch.word : r.word) : column.value(r, view.tree ? r.sum : r.own));
  const compare = (a, b) => {
    if (view.held) {
      const d = (view.held.get(a.id) ?? Infinity) - (view.held.get(b.id) ?? Infinity);
      if (d) return d || 0;
    }
    const x = valueIn(a), y = valueIn(b);
    const none = v => v === null || v === '';
    if (none(x) !== none(y)) return none(x) ? 1 : -1; // what is not known comes last either way
    const d = none(x) ? 0 : typeof x === 'string' ? byText(x, y) : x - y;
    if (d) return view.down ? -d : d;
    const p = `${a.prefix}${a.name}`, q = `${b.prefix}${b.name}`;
    // Names that differ only in leading zeros are alike to the collator, so their letters decide.
    return (b.own.time ?? 0) - (a.own.time ?? 0) || byText(p, q) || (p < q ? -1 : 1);
  };
  if (!view.tree) {
    // A folder is no process, but one that says something is wrong is worth a row.
    return [...rows.values()].filter(r => (!r.container || AMISS.includes(r.group)) && fits(r)).sort(compare);
  }
  const wanted = new Set();
  if (narrowed) {
    for (const r of rows.values()) if (fits(r)) for (let up = r; up && !wanted.has(up.id); up = rows.get(up.parent)) wanted.add(up.id);
  }
  const out = [];
  const walk = (list) => {
    for (const r of list.sort(compare)) {
      if (narrowed && !wanted.has(r.id)) continue;
      out.push(r);
      if (narrowed || !view.collapsed.has(r.id)) walk(r.kids.map(k => rows.get(k)));
    }
  };
  walk([...rows.values()].filter(r => r.parent === null));
  return out;
}

// -------------------------------------------------------------------- columns

export function short(v) {
  if (v === null || !Number.isFinite(v)) return '—';
  if (v === 0) return '0';
  if (v < 0.05) return '<0.1';
  if (v < 9.95) return v.toFixed(1).replace(/\.0$/, '');
  if (v < 999.5) return String(Math.round(v));
  const [unit, by] = v < 999_500 ? ['k', 1e3] : v < 999.5e6 ? ['M', 1e6] : ['G', 1e9];
  return `${(v / by).toFixed(v / by < 9.95 ? 1 : 0)}${unit}`;
}
export function bytes(v) {
  if (v === null) return '—';
  const [unit, by] = v >= 1024 ** 3 ? ['G', 1024 ** 3] : v >= 1024 ** 2 ? ['M', 1024 ** 2] : ['K', 1024];
  return `${(v / by).toFixed(v / by < 9.95 ? 1 : 0)}${unit}`;
}
/** Like TIME+ in top: minutes, seconds and hundredths, and hours once there are some. */
export function clock(seconds) {
  if (seconds === null) return '—';
  if (seconds >= 360_000) return `${Math.floor(seconds / 3600)}h`;
  const s = Math.floor(seconds), two = n => String(n).padStart(2, '0');
  if (s >= 3600) return `${Math.floor(s / 3600)}:${two(Math.floor(s / 60) % 60)}:${two(s % 60)}`;
  return `${Math.floor(s / 60)}:${two(s % 60)}.${two(Math.floor((seconds - s) * 100))}`;
}
const percent = v => (v === null ? '—' : v === 0 ? '0' : v < 0.0005 ? '<0.1' : (v * 100).toFixed(v < 0.9995 ? 1 : 0));

const money = v => (v === 0 ? '0' : v < 0.0005 ? '<.001' : v < 0.995 ? v.toFixed(3).slice(1) : v < 99.5 ? v.toFixed(2) : short(v));
/** A cost that lacks calls without a price has a `+`, and one of which nothing is known is no 0. */
const cost = unpriced => (v, all) => (all[unpriced] > 0 ? (v ? `${money(v)}+` : '?') : v === null ? '—' : money(v));

// `perMinute` writes a bar of a column whose number is a total. `line` makes a bar of the sparkline from the numbers of its time (`n`) and its length in minutes.
// `known` says whether a row has the number, also before a second sample gives its rate.
const number = (key, label, width, rank, about, line, { show = short, known = r => r.own[key], mode = 'both', perMinute = null, dollars = false } = {}) => (
  { perMinute, dollars, key, label, width, rank, about, number: true, value: (_, v) => v[key], show, known, line, mode });
const word = (key, label, width, rank, about, more = {}) => (
  { key, label, width, rank, about, value: r => r[key], show: v => (v === null ? '' : String(v)), ...more });

/** What a column with a sparkline can show. */
export const MODES = Object.freeze(['number', 'line', 'both']);
const LINE = 10; // characters a sparkline takes
const allSteps = n => n('steps') + n('stepFailed');

/**
 * In the order they stand; `width` in characters; the highest `rank` goes first when space is short.
 * `mode` is what a column shows until the person chooses.
 */
export const COLUMNS = Object.freeze([
  word('word', 'STATE', 7, 0, 'State'),
  { ...word('name', 'COGLET', 26, 0, 'Name, after what it is in'), value: r => `${r.prefix}${r.name}` },
  number('busy', '%BUSY', 7, 1, 'Share of the last minute spent in steps, waiting included. For a program on this computer, the processor time it used',
    (n, m) => n('busySeconds') / (60 * m), { show: percent, known: r => r.own.time }),
  number('cpu', '%CPU', 6, 1.5, 'Processor time used over the last minute, as a share of one processor',
    (n, m) => n('cpuSeconds') / (60 * m), { show: percent, known: r => r.own.cpuTime || null }),
  number('rate', 'STEP/M', 7, 2, 'Steps per minute, over the last minute', (n, m) => allSteps(n) / m, { known: r => r.own.rate ?? r.own.steps }),
  number('ms', 'MS/STEP', 8, 6, 'Time per step in milliseconds: over the last minute, or since the counters began if there was no step in it',
    n => (allSteps(n) > 0 ? (n('stepSeconds') * 1000) / allSteps(n) : 0), { known: r => (r.own.steps === null ? null : r.own.time) }),
  number('waiting', 'WAIT', 6, 3, 'Events waiting to be handled', n => n('waiting')),
  number('failed', 'FAILED', 7, 4, 'Failed steps since the counters began. The line has them per minute', (n, m) => n('failed') / m, { perMinute: short }),
  number('tokens', 'TOK/M', 7, 5, 'Model tokens per minute, in and out, over the last minute',
    (n, m) => n('tokensPerMin') + (n('tokensIn') + n('tokensOut')) / m, { known: r => (r.own.tokensEver === null ? r.own.tokens : r.own.tokensEver || null) }),
  number('cost', '$/M', 7, 2.5, 'Estimated dollars per minute for model calls, over the last minute. + or ?: some calls told no price',
    (n, m) => n('costUsd') / m, { dollars: true, show: cost('unpriced'), known: r => r.own.spent || r.own.unpricedEver || null }),
  number('rss', 'MEM', 6, 7, 'Memory in use', n => n('rssBytes'), { show: bytes }),
  number('sent', 'SENT/M', 7, 11, 'Messages sent to other coglets per minute, over the last minute', (n, m) => n('sent') / m, { known: r => r.own.sentTotal }),
  number('steps', 'STEPS', 7, 12, 'Steps done since the counters began. The line has them per minute', (n, m) => n('steps') / m, { mode: 'number', perMinute: short }),
  number('time', 'TIME+', 9, 10, 'Time spent in steps since the counters began. For a program on this computer, its processor time. The line has the seconds per minute',
    (n, m) => n('busySeconds') / m, { show: clock, mode: 'number', perMinute: v => `${short(v)} s` }),
  number('spent', 'COST', 7, 9.9, 'Estimated dollars for model calls since the counters began. + or ?: some calls told no price. The line has them per minute',
    (n, m) => n('costUsd') / m, { dollars: true, show: cost('unpricedEver'), known: r => r.own.spent || r.own.unpricedEver || null, mode: 'number', perMinute: money }),
  word('pid', 'PID', 7, 13, 'Process number', { number: true }),
  word('type', 'TYPE', 10, 14, 'What it is', { varied: true }),
  word('owner', 'OWNER', 16, 15, 'Owner', { varied: true }),
  word('code', 'CODE', 9, 16, 'Revision of the code it runs', { show: v => v.slice(0, 8) }),
  word('note', 'ROLE', 18, 5.5, 'What it is for, or what is wrong with it'),
  { ...word('runtime', 'RUNTIME', 10, 5.8, 'Where it runs'), value: r => r.fields.runtime ?? '' },
  { ...word('adapters', 'ADAPTERS', 16, 8, 'The adapters it is connected to'), value: r => [r.fields.adapter ?? []].flat().join(', ') },
]);

/** The columns that say something about these rows. */
export function tellingColumns(rows) {
  return COLUMNS.filter((c) => {
    if (c.rank === 0) return true;
    const seen = new Set();
    for (const r of rows.values()) {
      if (r.container) continue;
      const v = c.known ? c.known(r) : c.value(r, r.own);
      if (v === null || v === '') continue;
      seen.add(v);
      if (!c.varied || seen.size > 1) return true;
    }
    return false;
  });
}

/**
 * The columns that fit into `space` characters, each with the `mode` it has there. `chosen` has the modes
 * that the person picked. Where nothing was picked, a sparkline gives way before a column of some weight does.
 */
export function columnsFor(rows, space, chosen = {}, hidden = new Set()) {
  const wide = (c, mode) => c.width + (mode === 'both' ? LINE : mode === 'line' ? Math.max(0, LINE - c.width) : 0);
  const columns = tellingColumns(rows).filter(c => !hidden.has(c.key)).map((c) => {
    const mode = c.line ? chosen[c.key] ?? c.mode : 'number';
    return { ...c, mode, wide: wide(c, mode) };
  });
  const lineRank = c => (c.mode === 'both' && !chosen[c.key] ? 8 + c.rank * 0.3 : 0);
  const next = c => Math.max(c.rank, lineRank(c));
  let used = columns.reduce((sum, c) => sum + c.wide + 1, 0);
  while (used > space && columns.some(c => c.rank)) {
    const least = columns.reduce((a, b) => (next(b) > next(a) ? b : a));
    used -= least.wide + 1;
    if (lineRank(least) > least.rank) {
      least.mode = 'number'; least.wide = least.width;
      used += least.wide + 1;
    } else columns.splice(columns.indexOf(least), 1);
  }
  return columns;
}
