/**
 * Every process at a glance, like `top`: a summary, and one dense row per coglet that can
 * be sorted, filtered and folded into a tree. Only the rows on screen exist in the page.
 *
 * Keyboard, while the table has the focus:
 *   ArrowDown / ArrowUp, j / k, PageDown / PageUp, Home / End   move
 *   Enter / Space   open or close the details       ArrowLeft / ArrowRight   fold, unfold
 *   < / >           sort by the column before or after      r   reverse the order
 *   t               tree or flat list                       i   leave out what is idle
 *   *               open everything below the row, or fold it again
 */
import { COLUMNS, GROUPS, Rates, columnsFor, foldToFit, isNarrowed, rowsOf, short, shownRows, summaryOf } from './rows.mjs';

const ROW_PX = 22;
const HOLD_MS = 4_000; // rows stay in place this long after the pointer moved over them
const OPEN_ROWS = 40; // a tree opens as far as it fits in about this many rows
const DEEPEST = 10; // levels below this one are not moved in further, so that the names stay readable
const CHOICE = 'coglet-console-table'; // where the browser keeps whether the person wants the tree or the list
const SVG_NS = 'http://www.w3.org/2000/svg';
const el = (tag, className, text) => {
  const n = document.createElement(tag);
  if (className) n.className = className;
  if (text !== undefined) n.textContent = text;
  return n;
};
const put = (node, text) => { if (node.textContent !== text) node.textContent = text; };

function chosen() { try { return localStorage.getItem(CHOICE); } catch { return null; } }

export function createTable(rootEl, { onSelect, onStatus = () => {} }) {
  const pane = el('section', 'obs-table');
  pane.setAttribute('aria-label', 'Processes');
  pane.hidden = true;

  const summary = el('div', 'tp-summary');
  const chips = el('div', 'tp-chips');
  chips.setAttribute('role', 'group');
  chips.setAttribute('aria-label', 'Show only one state');
  const sums = el('div', 'tp-sums');
  const toggles = el('div', 'tp-toggles');
  const filter = el('input', 'tp-filter');
  filter.type = 'search';
  filter.placeholder = 'Filter  /';
  filter.setAttribute('aria-label', 'Filter');
  const toggle = (text, title, act) => {
    const b = el('button', 'btn-outline', text);
    b.type = 'button'; b.title = title;
    b.addEventListener('click', act);
    return b;
  };
  const treeBtn = toggle('Tree', 'Show what is inside what (t)', () => setTree(true));
  const listBtn = toggle('List', 'Show all in one order (t)', () => setTree(false));
  const shape = el('div', 'tp-shape');
  shape.setAttribute('role', 'group');
  shape.setAttribute('aria-label', 'Tree or list');
  shape.append(treeBtn, listBtn);
  const activeBtn = toggle('Active only', 'Leave out what is idle (i)', () => setActiveOnly(!view.activeOnly));
  toggles.append(filter, shape, activeBtn);
  summary.append(chips, sums);

  const grid = el('div', 'tp-grid');
  grid.tabIndex = 0;
  grid.setAttribute('aria-label', 'Processes');
  const head = el('div', 'tp-row tp-head');
  head.setAttribute('role', 'row');
  head.setAttribute('aria-rowindex', '1');
  const body = el('div', 'tp-body');
  body.setAttribute('role', 'rowgroup');
  const empty = el('p', 'tp-empty');
  empty.hidden = true;
  const ruler = el('span', 'tp-ruler', '0'.repeat(100));
  ruler.setAttribute('aria-hidden', 'true');
  grid.append(head, body, empty, ruler);
  pane.append(summary, grid);
  rootEl.append(pane);

  const rates = new Rates();
  const view = { sort: 'busy', down: true, tree: chosen() !== 'list', query: '', group: '', activeOnly: false, collapsed: new Set() };
  const known = new Set(); // the branches that were folded or opened once
  let model = null, rows = new Map(), shown = [], columns = [], selected = new Set();
  let cursor = null, paused = false, waiting = null, raf = 0, rowSeq = 0, movedAt = -Infinity, layout = '', widths = '';
  const drawn = new Map(); // id -> { row, cells }

  // -------------------------------------------------------------- what to show

  /** Reads the model again: new numbers, new rows. */
  function refresh() {
    if (pane.hidden || !model) return;
    rows = rowsOf(model, rates);
    foldToFit(rows, view.collapsed, known, OPEN_ROWS);
    drawSummary();
    arrange(performance.now() - movedAt < HOLD_MS);
  }

  /** Picks and orders the rows. `hold` keeps them where they are, for a pointer about to click. */
  function arrange(hold = false) {
    if (pane.hidden || !model) return;
    view.held = hold ? new Map(shown.map((r, i) => [r.id, i])) : null;
    shown = shownRows(rows, view);
    fitColumns();
    body.style.height = `${shown.length * ROW_PX}px`;
    grid.setAttribute('role', view.tree ? 'treegrid' : 'grid');
    grid.setAttribute('aria-rowcount', String(shown.length + 1));
    empty.hidden = shown.length > 0;
    if (!shown.length) empty.textContent = rows.size > 1 ? 'Nothing matches the filter.' : 'Nothing is here yet.';
    if (!shown.some(r => r.id === cursor)) cursor = shown.find(r => selected.has(r.id))?.id ?? null;
    drawRows();
    const all = summaryOf(rows).count, seen = shown.reduce((n, r) => n + (r.counted ? 1 : 0) + (isFolded(r) ? r.below : 0), 0);
    onStatus(`${seen === all ? all : `${seen} of ${all}`} shown${paused ? ' · paused' : ''}`);
  }

  function fitColumns() {
    const ch = (ruler.offsetWidth || 720) / 100;
    columns = columnsFor(rows, Math.floor(((grid.clientWidth || 1200) - 24) / ch));
    const next = JSON.stringify([columns.map(c => c.key), view.sort, view.down]);
    if (next === layout) return;
    layout = next;
    // The name grows with the page, and so does the text at the end.
    widths = columns.map(c => (c.key === 'name' ? 'minmax(26ch, 3fr)'
      : c.key === 'note' ? 'minmax(18ch, 4fr)' : `${c.width}ch`)).join(' ');
    head.style.gridTemplateColumns = widths;
    head.replaceChildren(...columns.map((c) => {
      const cell = el('div', `tp-cell${c.number ? ' num' : ''}`), sorted = c.key === view.sort;
      cell.setAttribute('role', 'columnheader');
      cell.title = c.about;
      if (!c.value) { cell.textContent = c.label; return cell; }
      cell.setAttribute('aria-sort', sorted ? (view.down ? 'descending' : 'ascending') : 'none');
      const b = el('button', sorted ? 'sorted' : '', `${c.label}${sorted ? (view.down ? '▾' : '▴') : ''}`);
      b.type = 'button'; b.tabIndex = -1;
      b.dataset.sort = c.key;
      cell.append(b);
      return cell;
    }));
    drawn.clear();
    body.replaceChildren();
  }

  function sortBy(key, down) { view.sort = key; view.down = down; arrange(); }
  function drawShape() {
    treeBtn.setAttribute('aria-pressed', String(view.tree));
    listBtn.setAttribute('aria-pressed', String(!view.tree));
  }
  function setTree(on) {
    if (on === view.tree) return;
    view.tree = on;
    try { localStorage.setItem(CHOICE, on ? 'tree' : 'list'); } catch { /* the page may keep nothing */ }
    drawShape(); keepPlace(arrange); showCursor();
  }
  function openTo(id) {
    for (let up = rows.get(id)?.parent; up; up = rows.get(up)?.parent) view.collapsed.delete(up);
  }
  /** The row the person is at stays in view when what hid the folds is gone. */
  function keepPlace(change) {
    const id = cursor;
    change();
    if (id === null || !view.tree || isNarrowed(view) || shown.some(r => r.id === id) || !rows.has(id)) return;
    openTo(id);
    cursor = id;
    arrange(); showCursor();
  }
  const isFolded = r => view.tree && r.kids.length > 0 && view.collapsed.has(r.id) && !isNarrowed(view);
  function setActiveOnly(on) { view.activeOnly = on; activeBtn.setAttribute('aria-pressed', String(on)); keepPlace(arrange); }
  function setGroup(group) { view.group = view.group === group ? '' : group; drawSummary(); keepPlace(arrange); }
  /** The rows around it stay where they are, under the pointer. */
  function fold(id, on) { view.collapsed[on ? 'add' : 'delete'](id); arrange(true); }
  /** Opens a branch with all in it; if all of it is open, folds it. */
  function openAll(r) {
    const branches = [];
    for (let todo = [r], x; (x = todo.pop());) {
      if (x.kids.length) branches.push(x.id);
      for (const k of x.kids) todo.push(rows.get(k));
    }
    if (branches.some(id => view.collapsed.has(id))) for (const id of branches) view.collapsed.delete(id);
    else for (const id of branches) view.collapsed.add(id);
    arrange(true);
  }

  // ------------------------------------------------------------------- drawing

  function drawSummary() {
    const { count, groups, sum } = summaryOf(rows);
    const wanted = [['', `${count} total`], ...GROUPS.filter(g => groups[g] || g === view.group).map(g => [g, `${groups[g]} ${g}`])];
    // The buttons stay the same ones, so that the focus and a click under way are not lost.
    for (const [i, [group, text]] of wanted.entries()) {
      let b = chips.children[i];
      if (!b) {
        b = el('button', '');
        b.type = 'button';
        b.addEventListener('click', () => setGroup(b.dataset.group));
        chips.append(b);
      }
      b.dataset.group = group;
      put(b, text);
      b.setAttribute('aria-pressed', String(view.group === group));
    }
    while (chips.children.length > wanted.length) chips.children[wanted.length].remove();

    const facts = [
      ['load', sum.busy === null ? null : sum.busy.toFixed(2), 'Steps under way at the same time, on average over the last minute. Programs on this computer add the processors they used'],
      ['steps/min', sum.rate === null ? null : short(sum.rate), 'Steps per minute, over the last minute'],
      ['failed/min', sum.failRate === null ? null : short(sum.failRate), 'Failed steps per minute, over the last minute', sum.failRate > 0],
      ['waiting', sum.waiting === null ? null : short(sum.waiting), 'Events waiting to be handled'],
      ['tokens/min', sum.tokens === null ? null : short(sum.tokens), 'Model tokens per minute'],
    ].filter(f => f[1] !== null);
    sums.replaceChildren(...facts.map(([label, value, about, bad]) => {
      const f = el('span', bad ? 'bad' : '');
      f.title = about;
      f.append(el('b', '', value), document.createTextNode(` ${label}`));
      return f;
    }));
  }

  function scheduleRows() {
    if (!raf) raf = requestAnimationFrame(() => { raf = 0; drawRows(); });
  }

  function drawRows() {
    if (pane.hidden) return;
    const top = grid.scrollTop || 0;
    const first = Math.max(0, Math.floor(top / ROW_PX) - 6);
    const last = Math.min(shown.length, Math.ceil((top + (grid.clientHeight || 800)) / ROW_PX) + 6);
    const keep = new Set();
    for (let i = first; i < last; i++) { keep.add(shown[i].id); drawRow(shown[i], i); }
    for (const [id, { row }] of drawn) if (!keep.has(id)) { row.remove(); drawn.delete(id); }
    const at = drawn.get(cursor);
    if (at) grid.setAttribute('aria-activedescendant', at.row.id);
    else grid.removeAttribute('aria-activedescendant');
  }

  function drawRow(r, index) {
    let d = drawn.get(r.id);
    if (!d) {
      const row = el('div'), cells = columns.map((c) => {
        const cell = el('div', '');
        cell.setAttribute('role', 'gridcell');
        if (c.key === 'name') cell.append(el('span', 'tp-fold'), el('span', 'tp-prefix'), el('span', 'tp-name'), el('span', 'tp-below'));
        return cell;
      });
      row.setAttribute('role', 'row');
      row.id = `${rootEl.id}-row-${++rowSeq}`;
      row.dataset.nodeId = r.id;
      row.style.gridTemplateColumns = widths;
      row.append(...cells);
      body.append(row);
      drawn.set(r.id, d = { row, cells });
    }
    const { row, cells } = d;
    const folded = isFolded(r), whole = view.tree && (r.container || folded);
    const { word, group } = whole ? r.branch : r;
    const v = whole ? r.sum : r.own;
    const asleep = group === 'stopped' || group === 'unknown' || (v.rate === 0 && v.waiting === 0 && group !== 'failing');
    row.className = `tp-row state-${group}${asleep ? ' asleep' : ''}${r.container ? ' container' : ''}`
      + `${selected.has(r.id) ? ' selected' : ''}${cursor === r.id ? ' cursor' : ''}`;
    row.style.transform = `translateY(${index * ROW_PX}px)`;
    row.setAttribute('aria-rowindex', String(index + 2));
    row.setAttribute('aria-selected', String(selected.has(r.id)));
    if (view.tree) {
      row.setAttribute('aria-level', String(r.depth + 1));
      if (r.kids.length) row.setAttribute('aria-expanded', String(!folded)); else row.removeAttribute('aria-expanded');
    } else { row.removeAttribute('aria-level'); row.removeAttribute('aria-expanded'); }
    columns.forEach((c, i) => {
      const cell = cells[i];
      if (c.key === 'name') {
        const [arrow, prefix, name, below] = cell.children;
        cell.className = 'tp-cell name';
        const indent = view.tree ? Math.min(r.depth, DEEPEST) * 16 : 0;
        cell.style.paddingLeft = `${indent}px`;
        cell.style.backgroundSize = `${indent}px 100%`; // the lines of the tree
        put(arrow, !view.tree ? '' : r.kids.length ? (folded ? '▸' : '▾') : ' ');
        put(prefix, view.tree || !r.prefix ? '' : `\u200e${r.prefix}\u200e`);
        put(name, r.name);
        put(below, folded ? ` +${r.below}` : '');
        cell.title = `${r.prefix}${r.name}`;
      } else if (c.key === 'trend') {
        cell.className = 'tp-cell trend';
        drawTrend(cell, whole || (r.own.steps ?? r.own.time) === null ? null : rates.trend(r.id));
      } else {
        // A dash is a number this row lacks; a row that reports no numbers at all stays empty.
        const value = c.key === 'word' ? word : c.value(r, v), text = value === null && r.silent && !r.container ? '' : c.show(value);
        const faint = c.number && (value === null || value === 0);
        const bad = c.key === 'failed' && value > 0;
        cell.className = `tp-cell ${c.key}${c.number ? ' num' : ''}${faint ? ' faint' : ''}`
          + `${bad ? (v.failRate > 0 ? ' bad' : ' warn') : ''}${c.key === 'waiting' && value > 0 ? ' warn' : ''}`;
        put(cell, text);
        if (c.key === 'note') { cell.title = text; cell.classList.toggle('faint', r.unstated); }
        if (c.key === 'busy') cell.style.backgroundSize = `${Math.round(Math.min(1, value ?? 0) * 100)}% 100%`;
      }
    });
  }

  function drawTrend(cell, values) {
    const peak = Math.max(0, ...(values ?? []));
    const d = peak > 0 ? values.map((v, i) => (v ? `M${i} 10V${(10 - Math.max(1, (v / peak) * 10)).toFixed(1)}H${i + 0.8}V10Z` : '')).join('') : '';
    if (cell.dataset.d === d) return;
    cell.dataset.d = d;
    if (!d) { cell.replaceChildren(); return; }
    const svg = document.createElementNS(SVG_NS, 'svg'), path = document.createElementNS(SVG_NS, 'path');
    svg.setAttribute('viewBox', `0 0 ${values.length} 10`);
    svg.setAttribute('preserveAspectRatio', 'none');
    svg.setAttribute('aria-hidden', 'true');
    path.setAttribute('d', d);
    svg.append(path);
    cell.replaceChildren(svg);
  }

  // --------------------------------------------------------------------- input

  function showCursor() {
    const i = shown.findIndex(r => r.id === cursor);
    if (i < 0) return;
    const top = i * ROW_PX, height = (grid.clientHeight || 800) - ROW_PX - 4; // the head covers one row
    if (top < grid.scrollTop) grid.scrollTop = top;
    else if (top + ROW_PX > grid.scrollTop + height) grid.scrollTop = top + ROW_PX - height;
    drawRows();
  }
  function moveTo(index) {
    if (!shown.length) return;
    cursor = shown[Math.max(0, Math.min(shown.length - 1, index))].id;
    showCursor();
  }

  function onKey(e) {
    if (e.altKey || e.ctrlKey || e.metaKey || e.target !== grid) return;
    const at = shown.findIndex(r => r.id === cursor), r = shown[at];
    const page = Math.max(1, Math.floor((grid.clientHeight || 800) / ROW_PX) - 2);
    const sortable = columns.filter(c => c.value), i = sortable.findIndex(c => c.key === view.sort);
    const sortTo = (c) => { if (c) sortBy(c.key, !!c.number); };
    const keys = {
      ArrowDown: () => moveTo(at + 1), j: () => moveTo(at + 1),
      ArrowUp: () => moveTo(at - 1), k: () => moveTo(at - 1),
      PageDown: () => moveTo(at + page), PageUp: () => moveTo(at - page),
      Home: () => moveTo(0), End: () => moveTo(shown.length - 1),
      Enter: () => { if (r) onSelect(r.id, e.shiftKey); }, ' ': () => { if (r) onSelect(r.id, e.shiftKey); },
      ArrowLeft: () => {
        if (!view.tree || !r) return;
        if (r.kids.length && !isFolded(r) && !isNarrowed(view)) fold(r.id, true);
        else if (r.parent) moveTo(shown.findIndex(x => x.id === r.parent));
      },
      ArrowRight: () => {
        if (!view.tree || !r?.kids.length) return;
        if (isFolded(r)) fold(r.id, false); else moveTo(at + 1);
      },
      '<': () => sortTo(sortable[i - 1]), '>': () => sortTo(sortable[i + 1]),
      r: () => sortBy(view.sort, !view.down),
      '*': () => { if (view.tree && r?.kids.length && !isNarrowed(view)) openAll(r); },
      t: () => setTree(!view.tree), i: () => setActiveOnly(!view.activeOnly),
    };
    if (!Object.hasOwn(keys, e.key)) return;
    e.preventDefault(); e.stopPropagation();
    keys[e.key]();
  }

  grid.addEventListener('keydown', onKey);
  grid.addEventListener('focus', () => { if (cursor === null) moveTo(Math.ceil(grid.scrollTop / ROW_PX)); });
  grid.addEventListener('scroll', scheduleRows, { passive: true });
  body.addEventListener('pointermove', () => { movedAt = performance.now(); }, { passive: true });
  body.addEventListener('pointerleave', () => { movedAt = -Infinity; });
  head.addEventListener('click', (e) => {
    const key = e.target.dataset?.sort, c = COLUMNS.find(x => x.key === key);
    if (!c) return;
    sortBy(key, key === view.sort ? !view.down : !!c.number);
    grid.focus({ preventScroll: true }); // the button is a new one now
  });
  body.addEventListener('click', (e) => {
    const id = e.target.closest?.('.tp-row')?.dataset.nodeId;
    if (!id) return;
    cursor = id;
    if (view.tree && e.target.className === 'tp-fold') {
      // While a filter is on, every match is shown and nothing is folded.
      if (isNarrowed(view)) arrange(true); else fold(id, !view.collapsed.has(id));
      return;
    }
    onSelect(id, e.shiftKey || e.metaKey || e.ctrlKey);
  });
  filter.addEventListener('input', () => { view.query = filter.value; grid.scrollTop = 0; keepPlace(arrange); });
  filter.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') { filter.value = ''; view.query = ''; keepPlace(arrange); grid.focus(); }
    else if (e.key === 'Enter' || e.key === 'ArrowDown') { grid.focus(); moveTo(0); }
    else return;
    e.preventDefault(); e.stopPropagation();
  });
  drawShape();
  const observer = typeof ResizeObserver === 'function' ? new ResizeObserver(() => arrange(true)) : null;
  observer?.observe(grid);

  return {
    element: pane,
    toolbar: toggles,
    /** Takes a new model. Numbers are counted also while the table is hidden or paused. */
    render(next, isNewScope = false) {
      if (isNewScope || !next) { rates.clear(); view.collapsed.clear(); known.clear(); cursor = null; }
      if (next) {
        for (const n of next.nodes.values()) rates.add(n.id, n.stats);
        rates.keep(id => next.nodes.has(id));
      }
      if (paused && next && !isNewScope) { waiting = next; return; }
      waiting = null;
      model = next;
      if (model) keepPlace(refresh);
      else { rows = new Map(); shown = []; drawn.clear(); body.replaceChildren(); body.style.height = ''; empty.hidden = true; chips.replaceChildren(); sums.replaceChildren(); }
    },
    show(on) {
      pane.hidden = !on;
      layout = '';
      if (on) keepPlace(refresh);
    },
    setPaused(on) {
      paused = on;
      if (!on && waiting) { model = waiting; waiting = null; }
      refresh();
    },
    setSelection(ids) {
      const changed = ids.size !== selected.size || [...ids].some(id => !selected.has(id));
      selected = new Set(ids);
      // Every update tells the selection again. Then the cursor stays where the person moved it.
      if (changed && selected.size === 1) [cursor] = selected;
      drawRows();
    },
    /** Brings a row into view, whatever hides it. */
    reveal(id) {
      if (!rows.has(id)) return;
      openTo(id);
      arrange();
      if (!shown.some(r => r.id === id)) {
        view.query = filter.value = ''; view.group = ''; view.activeOnly = false;
        activeBtn.setAttribute('aria-pressed', 'false');
        if (rows.get(id).container) { view.tree = true; drawShape(); }
        drawSummary(); arrange();
      }
      cursor = id;
      showCursor();
    },
    focusFilter() { filter.focus(); filter.select(); },
    destroy() {
      if (raf) cancelAnimationFrame(raf);
      observer?.disconnect();
      pane.remove();
    },
  };
}
