/**
 * What the table shows, as plain data: rates from counters, one row per node, sums, order.
 * No DOM. A number that no host reported stays null and is never shown as 0.
 */

/** Said of a coglet that has no role where others have one. */
export const NO_ROLE = 'No role stated';

const MINUTE = 60_000;
const KEPT_MS = 5 * MINUTE; // how far back the trend goes
const APART_MS = 4_000; // samples closer than this replace each other
const BUCKETS = 20;
const WHOLE = ['steps', 'failed', 'sent', 'busySeconds']; // counters that only shrink when they began again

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
    if (last && (stats.pid !== last.pid || WHOLE.some(shrank))) list.length = 0;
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

  /** Growth in each 15 s of the last five minutes, oldest first; null where it is not known. */
  trend(id) {
    const list = this.#seen.get(id);
    if (!list || list.length < 2) return null;
    const end = list.at(-1), key = end.steps === null ? 'busySeconds' : 'steps';
    if (end[key] === null) return null;
    let i = 0;
    const total = (t) => {
      if (t < list[0].at) return null;
      while (i < list.length - 2 && list[i + 1].at < t) i++;
      const [a, b] = [list[i], list[i + 1]];
      // At a reading its own number holds; between two, both have to be known.
      if (t === a.at) return a[key];
      if (t === b.at) return b[key];
      if (a[key] === null || b[key] === null) return null;
      return a[key] + ((b[key] - a[key]) * (t - a.at)) / (b.at - a.at);
    };
    const edges = Array.from({ length: BUCKETS + 1 }, (_, n) => total(end.at - KEPT_MS + (n * KEPT_MS) / BUCKETS));
    return edges.slice(1).map((v, n) => (v === null || edges[n] === null ? null : Math.max(0, v - edges[n])));
  }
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

// ----------------------------------------------------------------------- rows

const SUMMED = ['busy', 'rate', 'failRate', 'sent', 'waiting', 'tokens', 'rss', 'steps', 'failed', 'time', 'stepRate', 'stepBusy', 'stepTime'];
const add = (a, b) => (a === null ? b : b === null ? a : a + b);

/** Time per step: of the last minute, or since the counters began if there was no step in it. */
function stepMs(v) {
  if (v.stepBusy > 0 && v.stepRate > 0) return (v.stepBusy * MINUTE) / v.stepRate;
  return v.stepTime > 0 && v.steps + v.failed > 0 ? (v.stepTime * 1000) / (v.steps + v.failed) : null;
}

function valuesOf(n, rates) {
  const s = n.stats, per = key => (s ? rates.perMinute(n.id, key) : null);
  const done = per('steps'), failRate = per('failed'), busy = per('busySeconds');
  const v = {
    // Steps of one coglet never overlap, but one that ends counts all its time at once.
    busy: busy === null ? null : s.steps === null ? busy / 60 : Math.min(1, busy / 60),
    rate: add(done, failRate) ?? n.load?.runsPerMin ?? null,
    failRate, sent: per('sent'),
    waiting: s?.waiting ?? null, tokens: s?.tokensPerMin ?? n.load?.tokensPerMin ?? null, rss: s?.rssBytes ?? null,
    sentTotal: s?.sent ?? null, steps: s?.steps ?? null, failed: s?.failed ?? null, time: s?.busySeconds ?? null,
  };
  // Processor time is not time in steps, and must not be divided by the steps of others.
  if (v.steps === null) v.stepRate = v.stepBusy = v.stepTime = null;
  else { v.stepRate = v.rate; v.stepBusy = v.busy; v.stepTime = v.time; }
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
      id, depth, kids, prefix, name: n.label, word, group, own, sum: own, below: 0,
      parent: n.parentId, branch: { word, group },
      // It only holds others, so it is no process itself.
      container: kids.length > 0 && !n.stats && n.cogletType !== 'coglet' && ['cogent', 'group', 'location'].includes(n.kind),
      type: n.cogletType || n.kind, note: n.note ?? (n.role === null ? n.subtitle : n.role || NO_ROLE), role: n.role ?? '',
      unstated: n.note === null && n.role === '', owner: n.stats?.owner || '', code: n.stats?.code || '',
      pid: n.stats?.pid ?? null, silent: !n.stats && !n.load,
    };
    // What is outside, such as an adapter, is listed and is no coglet, unless it reports numbers like one.
    row.counted = !row.container && (n.kind !== 'external' || !!n.stats);
    rows.set(id, row);
    const inside = depth === 0 && id === model.rootId ? '' : `${prefix}${n.label}/`;
    if (kids.length) {
      // What a container says of itself is about what it holds already.
      const sum = row.container ? Object.fromEntries(SUMMED.map(k => [k, null])) : { ...own };
      let loudest = null;
      for (const k of kids) {
        const kid = visit(k, depth + 1, inside);
        for (const key of SUMMED) sum[key] = add(sum[key], kid.sum[key]);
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

const isActive = r => r.own.busy > 0 || r.own.rate > 0 || r.own.waiting > 0 || r.own.tokens > 0
  || r.group === 'failing' || (r.own.steps === null && r.own.time === null && r.group === 'running');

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

/**
 * The rows to show, in order.
 * @param {object} view `sort` (column key), `down` (largest first), `tree`, `query`, `group`,
 *   `activeOnly`, `collapsed` (ids); `held` (id -> place) keeps an earlier order
 */
export function shownRows(rows, view) {
  const words = view.query.trim().toLowerCase().split(/\s+/).filter(Boolean);
  const fits = (r) => {
    if (view.group && (r.group !== view.group || !r.counted)) return false;
    if (view.activeOnly && !isActive(r)) return false;
    if (!words.length) return true;
    const text = `${r.prefix}${r.name} ${r.role} ${r.note} ${r.word} ${r.group} ${r.type} ${r.owner} ${r.code} ${r.pid ?? ''}`.toLowerCase();
    return words.every(w => text.includes(w));
  };
  const narrowed = isNarrowed(view);
  const column = COLUMNS.find(c => c.key === view.sort) ?? COLUMNS[0];
  // A branch stands where all that is in it puts it, so it does not jump when it is folded.
  const valueIn = r => (!view.tree ? column.value(r, r.own) : column.key === 'word' ? r.branch.word : column.value(r, r.sum));
  const compare = (a, b) => {
    if (view.held) {
      const d = (view.held.get(a.id) ?? Infinity) - (view.held.get(b.id) ?? Infinity);
      if (d) return d || 0;
    }
    const x = valueIn(a), y = valueIn(b);
    const none = v => v === null || v === '';
    if (none(x) !== none(y)) return none(x) ? 1 : -1; // what is not known comes last either way
    const d = none(x) ? 0 : typeof x === 'string' ? x.localeCompare(y) : x - y;
    if (d) return view.down ? -d : d;
    return (b.own.time ?? 0) - (a.own.time ?? 0) || (`${a.prefix}${a.name}` < `${b.prefix}${b.name}` ? -1 : 1);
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

// `known` says whether a row has the number, also before a second sample gives its rate.
const number = (key, label, width, rank, about, show = short, known = r => r.own[key]) => (
  { key, label, width, rank, about, number: true, value: (_, v) => v[key], show, known });
const word = (key, label, width, rank, about, more = {}) => (
  { key, label, width, rank, about, value: r => r[key], show: v => (v === null ? '' : String(v)), ...more });

/** In the order they stand; `width` in characters; the highest `rank` goes first when space is short. */
export const COLUMNS = Object.freeze([
  word('word', 'STATE', 7, 0, 'State'),
  { ...word('name', 'COGLET', 26, 0, 'Name, after what it is in'), value: r => `${r.prefix}${r.name}` },
  number('busy', '%BUSY', 7, 1, 'Share of the last minute spent in steps. For a program on this computer, the processor time it used', percent, r => r.own.time),
  { key: 'trend', label: 'LAST 5 MIN', width: 13, rank: 10, about: 'Steps over the last five minutes, each row on its own scale',
    known: r => r.own.steps ?? r.own.time },
  number('rate', 'STEP/M', 7, 2, 'Steps per minute, over the last minute', short, r => r.own.rate ?? r.own.steps),
  number('ms', 'MS/STEP', 8, 6, 'Time per step in milliseconds: over the last minute, or since the counters began if there was no step in it', short,
    r => (r.own.steps === null ? null : r.own.time)),
  number('waiting', 'WAIT', 6, 3, 'Events waiting to be handled'),
  number('failed', 'FAILED', 7, 4, 'Failed steps since the counters began'),
  number('tokens', 'TOK/M', 7, 5, 'Model tokens per minute'),
  number('rss', 'MEM', 6, 7, 'Memory in use', bytes),
  number('sent', 'SENT/M', 7, 11, 'Messages sent to other coglets per minute, over the last minute', short, r => r.own.sentTotal),
  number('steps', 'STEPS', 7, 12, 'Steps done since the counters began'),
  number('time', 'TIME+', 9, 8, 'Time spent in steps since the counters began. For a program on this computer, its processor time', clock),
  word('pid', 'PID', 7, 13, 'Process number', { number: true }),
  word('type', 'TYPE', 10, 14, 'What it is', { varied: true }),
  word('owner', 'OWNER', 16, 15, 'Owner', { varied: true }),
  word('code', 'CODE', 9, 16, 'Revision of the code it runs', { show: v => v.slice(0, 8) }),
  word('note', 'ROLE', 18, 9, 'What it is for, or what is wrong with it'),
]);

/** The columns that say something about these rows and fit into `space` characters. */
export function columnsFor(rows, space) {
  const tells = (c) => {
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
  };
  const columns = COLUMNS.filter(tells);
  let used = columns.reduce((sum, c) => sum + c.width + 1, 0);
  while (used > space && columns.some(c => c.rank)) {
    const least = columns.reduce((a, b) => (b.rank > a.rank ? b : a));
    columns.splice(columns.indexOf(least), 1);
    used -= least.width + 1;
  }
  return columns;
}
