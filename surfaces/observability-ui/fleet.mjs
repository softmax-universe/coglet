/**
 * What a host that runs a fleet adds to the table: a small filter language, facets, saved filters and
 * marks on many rows. Plain data, no DOM. All views of a page can share one state made here.
 */

/** The state a host and its views share. What the browser kept fills what the host did not give. */
export function viewState(given = {}, kept = {}) {
  const state = given;
  for (const [key, value] of Object.entries({ query: '', group: '', marks: new Set(), hidden: new Set(), saved: [], ...kept })) {
    if (state[key] === undefined) state[key] = value;
  }
  return state;
}

export const FACETS = Object.freeze([['state', 'State'], ['owner', 'Owner'], ['runtime', 'Runtime'], ['adapter', 'Adapter'], ['role', 'Role']]);

/** A value as a token of the filter has it: no spaces or commas. */
export const tokenOf = value => String(value).toLowerCase().replace(/[\s,]+/g, '_');

/** The values of a row for a facet; none where the host does not know them. */
export function valuesFor(row, key) {
  const value = key === 'state' ? row.status : key === 'owner' ? row.owner : key === 'role' ? row.role : row.fields[key];
  return (Array.isArray(value) ? value : [value]).filter(v => typeof v === 'string' && v !== '');
}

const NUMBERS = {
  busy: r => percent(r.own.busy), cpu: r => percent(r.own.cpu), steps: r => r.own.rate, wait: r => r.own.waiting,
  fail: r => r.own.failed, tokens: r => r.own.tokens, cost: r => r.own.cost,
};
const percent = v => (v === null ? null : v * 100);
const IS = {
  attention: r => r.group === 'failing' || r.word === 'check',
  unpriced: r => r.own.unpricedEver > 0,
};

/** The test of one word of the filter, or null if it is plain text. A number that is not known matches nothing. */
export function tokenTest(token) {
  let m = token.match(/^(state|owner|runtime|adapter|role):(.*)$/);
  if (m) {
    const [, key, list] = m, wanted = list.split(',').filter(Boolean);
    // Still being typed: everything.
    if (!wanted.length) return () => true;
    return r => r.coglet && [...valuesFor(r, key), ...(key === 'state' ? [r.group, r.word] : [])].some(v => wanted.includes(tokenOf(v)));
  }
  m = token.match(/^is:(.*)$/);
  if (m) return Object.hasOwn(IS, m[1]) ? r => r.coglet && IS[m[1]](r) : null;
  m = token.match(/^(busy|cpu|steps|wait|fail|tokens|cost)(>=|<=|>|<)(\d+(?:\.\d+)?)$/);
  if (!m) return null;
  const [, key, op, text] = m, limit = Number(text);
  return (r) => {
    const v = r.coglet ? NUMBERS[key](r) : null;
    if (v === null) return false;
    return op === '>' ? v > limit : op === '<' ? v < limit : op === '>=' ? v >= limit : v <= limit;
  };
}

/** The filter with a value of a facet switched on or off. */
export function toggleToken(query, key, value) {
  const words = query.trim().split(/\s+/).filter(Boolean), at = words.findIndex(w => w.toLowerCase().startsWith(`${key}:`));
  const wanted = tokenOf(value), list = at < 0 ? [] : words[at].slice(key.length + 1).toLowerCase().split(',').filter(Boolean);
  const next = list.includes(wanted) ? list.filter(v => v !== wanted) : [...list, wanted];
  const word = next.length ? [`${key}:${next.join(',')}`] : [];
  if (at < 0) words.push(...word); else words.splice(at, 1, ...word);
  return words.join(' ');
}

/** The values a facet's token in the filter has. */
export function chosenIn(query, key) {
  const word = query.toLowerCase().split(/\s+/).find(w => w.startsWith(`${key}:`));
  return word ? word.slice(key.length + 1).split(',').filter(Boolean) : [];
}

/** `[value, rows that have it]` of a facet, the most frequent first. */
export function facetCounts(rows, key) {
  const counts = new Map();
  for (const r of rows.values()) if (r.coglet) for (const v of new Set(valuesFor(r, key))) counts.set(v, (counts.get(v) ?? 0) + 1);
  return [...counts].sort(([a, x], [b, y]) => y - x || (a < b ? -1 : 1));
}

/** How many coglets a filter matches, over all of its words. */
export function countMatches(rows, query, textOf) {
  const words = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
  const tests = words.map(w => tokenTest(w) ?? (r => textOf(r).includes(w)));
  let n = 0;
  for (const r of rows.values()) if (r.coglet && tests.every(t => t(r))) n++;
  return n;
}

export const SAVED = Object.freeze([['All', ''], ['Attention', 'is:attention'], ['Busy', 'busy>8'], ['Waiting', 'wait>0'],
  ['Failed', 'fail>0'], ['Paused', 'state:paused'], ['Stopped', 'state:stopped'], ['Unpriced', 'is:unpriced']]);

/** Saved filters as the browser kept them; anything else is left out. */
export function savedFrom(text) {
  let list;
  try { list = JSON.parse(text); } catch { return []; }
  return Array.isArray(list) ? [...new Set(list.filter(q => typeof q === 'string' && q.trim()))].slice(0, 20) : [];
}

/** What a mark on a row stands for: the coglet of a coglet's row, or all below a folder. */
export function cogletsAt(rows, id) {
  if (rows.get(id).coglet) return [id];
  const out = [];
  for (let todo = [rows.get(id)], r; (r = todo.pop());) {
    if (r.coglet) out.push(r.id);
    for (let i = r.kids.length - 1; i >= 0; i--) todo.push(rows.get(r.kids[i]));
  }
  return out;
}

/** 'all', 'some' or 'none' of what a row stands for, which is `ids`, are marked. */
export function markOf(marks, ids) {
  const n = ids.filter(i => marks.has(i)).length;
  return !n ? 'none' : n === ids.length ? 'all' : 'some';
}

/** Marks all of `ids`, or takes the marks away if all have one. */
export function toggleMarks(marks, ids) {
  const on = !ids.every(id => marks.has(id));
  for (const id of ids) if (on) marks.add(id); else marks.delete(id);
}
