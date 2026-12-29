/**
 * The bars a fleet host adds above the table: saved filters, facets, the commands for marked rows and what
 * came of the last one. The facets open in the table's own menu.
 */
import { FACETS, SAVED, chosenIn, countMatches, facetCounts, toggleToken, tokenOf } from './fleet.mjs';

const el = (tag, className, text) => {
  const n = document.createElement(tag);
  if (className) n.className = className;
  if (text !== undefined) n.textContent = text;
  return n;
};
const button = (className, text, act) => {
  const b = el('button', className, text);
  b.type = 'button';
  b.addEventListener('click', act);
  return b;
};

/**
 * `view` is the shared state; `setQuery(q)` filters by it; `keepSaved()` stores the saved filters;
 * `openMenu(draw, from)` shows the table's menu; `textOf(row)` is what plain words are looked for in.
 */
export function createFleetBar({ view, actions = [], onAction, setQuery, keepSaved, openMenu, textOf, redraw }) {
  const top = el('div', 'tp-fleet'), saved = el('div', 'tp-saved'), marked = el('div', 'tp-marked'), report = el('div', 'tp-report');
  const facets = el('div', 'tp-facets');
  saved.setAttribute('role', 'group');
  saved.setAttribute('aria-label', 'Saved filters');
  marked.setAttribute('role', 'toolbar');
  marked.setAttribute('aria-label', 'Selected coglets');
  report.setAttribute('role', 'status');
  marked.hidden = report.hidden = true;
  top.append(saved, marked, report);
  let rows = new Map(), matched = new Set();

  for (const [key, label] of FACETS) {
    const b = button('btn-outline', `${label} ▾`, () => openMenu(menu => {
      const chosen = chosenIn(view.query, key), list = facetCounts(rows, key);
      menu.setAttribute('aria-label', label);
      menu.replaceChildren(...list.map(([value, n]) => {
        const item = button('tp-facet', `${value} ${n}`, () => setQuery(toggleToken(view.query, key, value)));
        item.setAttribute('aria-pressed', String(chosen.includes(tokenOf(value))));
        item.dataset.pick = `${key}:${value}`;
        return item;
      }), ...(list.length ? [] : [el('p', '', `No ${key} is known for these rows.`)]));
    }, b));
    b.dataset.facet = key;
    facets.append(b);
  }

  // What is drawn stays the same buttons while it says the same, so a click under way is not lost.
  let savedKey = '', markedKey = '';
  function drawSaved() {
    const current = view.query.trim();
    const list = [...SAVED.map(([name, q]) => [name, q, false]), ...view.saved.map(q => [q, q, true])]
      .map(([name, q, mine]) => [name, q, mine, countMatches(rows, q, textOf)]);
    const canSave = !!current && !list.some(([, q]) => q === current);
    const key = JSON.stringify([list, current, canSave, matched.size]);
    if (key === savedKey) return;
    savedKey = key;
    saved.replaceChildren(...list.flatMap(([name, q, mine, n]) => {
      const b = button('tp-view', `${name} ${n}`, () => setQuery(q));
      b.title = q || 'no filter';
      b.setAttribute('aria-pressed', String(current === q));
      if (!mine) return [b];
      const drop = button('tp-drop', '×', () => { view.saved = view.saved.filter(x => x !== q); keepSaved(); redraw(); });
      drop.setAttribute('aria-label', `Forget the saved filter ${q}`);
      return [b, drop];
    }), ...(canSave ? [button('btn-outline tp-save', 'Save filter', () => { view.saved = [...view.saved, current]; keepSaved(); redraw(); })] : []),
    el('span', 'tp-count', `${matched.size} coglets`));
  }

  function drawMarked() {
    const n = view.marks.size;
    marked.hidden = !n;
    saved.hidden = n > 0;
    const outside = [...view.marks].filter(id => !matched.has(id)).length;
    const waiting = [...view.marks].reduce((sum, id) => sum + (rows.get(id)?.own.waiting ?? 0), 0);
    const key = `${n} ${outside} ${waiting}`;
    if (key === markedKey) {
      for (const [i, a] of actions.entries()) marked.querySelectorAll('button')[i].disabled = !!a.enabled && !a.enabled([...view.marks]);
      return;
    }
    markedKey = key;
    marked.replaceChildren(el('b', '', `${n} selected`),
      el('span', 'tp-note', [waiting && `${waiting} waiting`, outside && `${outside} outside the filter`].filter(Boolean).join(', ')),
      ...actions.map((a) => {
        const b = button(`btn-outline${a.danger ? ' tp-danger' : ''}`, a.label, () => { const ids = [...view.marks]; if (ids.length && (!a.enabled || a.enabled(ids))) onAction?.(a.id, ids); });
        b.disabled = !!a.enabled && !a.enabled([...view.marks]);
        if (a.key) b.append(' ', el('kbd', '', a.key));
        return b;
      }),
      button('btn-outline', 'Clear', () => { view.marks.clear(); redraw(); }));
  }

  return {
    element: top,
    facets,
    /** `matching`: the ids of the coglets that the filter lets through. */
    draw(nextRows, matching) {
      rows = nextRows; matched = matching;
      drawSaved(); drawMarked();
    },
    /** What came of a command: `title`, and `lines` of `{ id, ok, text }`; null takes it away. */
    report(result) {
      report.hidden = !result;
      if (!result) return report.replaceChildren();
      const failed = result.lines.filter(l => !l.ok);
      const details = el('details', ''), list = el('ul', '');
      // What went wrong comes first and is open.
      details.open = failed.length > 0;
      for (const line of [...failed, ...result.lines.filter(l => l.ok)]) list.append(el('li', line.ok ? '' : 'bad', `${line.id}: ${line.text}`));
      details.append(el('summary', '', result.title), list);
      report.replaceChildren(details, button('btn-outline', 'Dismiss', () => this.report(null)));
    },
  };
}
