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
 *   w               the next time window of the sparklines    c   what each column shows
 */
import {
  COLUMNS, GROUPS, MODES, Rates, Trends, WINDOWS, chipText, columnsFor, foldToFit, isHistory, isNarrowed, linesOf, rowsOf, short, shownRows, summaryOf, tellingColumns,
  textOf,
} from './rows.mjs';
import { cogletsAt, markOf, savedFrom, toggleMarks, viewState } from './fleet.mjs';
import { createFleetBar } from './fleetbar.mjs';

const ROW_PX = 22;
const HOLD_MS = 4_000; // rows stay in place this long after the pointer moved over them
const OPEN_ROWS = 40; // a tree opens as far as it fits in about this many rows
const DEEPEST = 10; // levels below this one are not moved in further, so that the names stay readable
const CHOICE = 'coglet-console-table'; // where the browser keeps whether the person wants the tree or the list
const CHOSEN_WINDOW = 'coglet-console-window', CHOSEN_MODES = 'coglet-console-columns';
const CHOSEN_SORT = 'coglet-console-sort'; // the column's key and `up` or `down`, with a space between
const CHOSEN_ACTIVE = 'coglet-console-active'; // `on` if the person wants 'Active only', anything else is off
const CHOSEN_HIDDEN = 'coglet-console-hidden', SAVED_FILTERS = 'coglet-console-filters';
function keptList(key) {
  try { const list = JSON.parse(kept(key)); return Array.isArray(list) ? list : null; } catch { return null; }
}
const WINDOW_NAMES = { '5m': '5 minutes', '1h': 'hour', '6h': '6 hours', '24h': '24 hours' };
const MODE_NAMES = { number: 'Number', line: 'Line', both: 'Both' };
const SVG_NS = 'http://www.w3.org/2000/svg';
const el = (tag, className, text) => {
  const n = document.createElement(tag);
  if (className) n.className = className;
  if (text !== undefined) n.textContent = text;
  return n;
};
const put = (node, text) => { if (node.textContent !== text) node.textContent = text; };

function kept(key) { try { return localStorage.getItem(key); } catch { return null; } }
function keep(key, text) { try { localStorage.setItem(key, text); } catch { /* the page may keep nothing */ } }
function keptModes() {
  let modes = null;
  try { modes = JSON.parse(kept(CHOSEN_MODES)); } catch { /* not ours */ }
  return Object.fromEntries(COLUMNS.filter(c => c.line && MODES.includes(modes?.[c.key])).map(c => [c.key, modes[c.key]]));
}
function keptSort() {
  const [key, order, ...more] = (kept(CHOSEN_SORT) ?? '').split(' ');
  const ours = !more.length && (order === 'up' || order === 'down') && COLUMNS.some(c => c.key === key);
  return ours ? { sort: key, down: order === 'down' } : { sort: 'busy', down: true };
}
/** How often a host is asked for its history: a few times per bar. */
/** How long a host's answer is drawn if no other comes, in ms: its bars would soon tell of another time. */
const goodFor = window => Math.max(120_000, WINDOWS[window][0]);
const askAgain = window => Math.min(60_000, Math.max(10_000, WINDOWS[window][0] / 3));

/**
 * `loadTrends(window)` promises the history of all nodes, see `linesOf`. Without it, the lines have what the page saw.
 *
 * `fleet` adds what it takes to run many: marks on rows with `actions` (`{ id, label, key, danger }`) sent to
 * `onAction(id, ids)`, a filter language with facets and saved filters, and a choice of columns (`hidden` is left
 * out at first). `rowHeight()` is in px, `words` names states, `state` is shared with the host's other views.
 */
export function createTable(rootEl, { onSelect, onStatus = () => {}, onWindow = () => {}, loadTrends = null, fleet = null }) {
  let rowPx = fleet?.rowHeight?.() ?? ROW_PX;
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
  const lines = el('div', 'tp-lines');
  const windows = el('div', 'tp-shape');
  windows.setAttribute('role', 'group');
  windows.setAttribute('aria-label', 'Time window of the sparklines');
  for (const w of Object.keys(WINDOWS)) {
    const b = toggle(w, `The sparklines show the last ${WINDOW_NAMES[w]} (w)`, () => setWindow(w));
    b.dataset.window = w;
    windows.append(b);
  }
  const columnsBtn = toggle('Columns', 'Choose number, sparkline or both for each column (c)', () => showMenu(menu.hidden || !!inMenu));
  columnsBtn.setAttribute('aria-expanded', 'false');
  const menu = el('div', 'tp-menu');
  menu.hidden = true;
  menu.setAttribute('role', 'dialog');
  menu.setAttribute('aria-label', 'What the columns show');
  lines.append(windows, columnsBtn);
  activeBtn.classList.add('tp-active');
  toggles.append(filter, lines, shape, activeBtn);
  let bar = null, fleetMedia = null, onFleetResize = null;
  summary.append(chips, sums);

  const grid = el('div', 'tp-grid');
  grid.tabIndex = 0;
  grid.setAttribute('aria-label', 'Processes');
  const head = el('div', 'tp-row tp-head');
  head.setAttribute('role', 'row');
  head.setAttribute('aria-rowindex', '1');
  const body = el('div', 'tp-body');
  body.setAttribute('role', 'rowgroup');
  // With no row to show: what there is to say, and the way out if something narrows the list.
  const empty = el('div', 'tp-empty'), emptyText = el('p', '');
  const showAll = toggle('Show all', "Switch off 'Active only', the state and the text filter", () => clearNarrowing());
  empty.hidden = true;
  empty.append(emptyText, showAll);
  const ruler = el('span', 'tp-ruler', '0'.repeat(100));
  ruler.setAttribute('aria-hidden', 'true');
  grid.append(head, body, empty, ruler);
  pane.append(summary, grid, menu); // not in the top bar, which would cut it off
  rootEl.append(pane);

  const rates = new Rates();
  const chosen = { ...keptSort(), tree: kept(CHOICE) !== 'list', query: '', group: '', activeOnly: kept(CHOSEN_ACTIVE) === 'on', collapsed: new Set() };
  const view = !fleet ? chosen : viewState(fleet.state, {
    ...chosen, language: true, saved: savedFrom(kept(SAVED_FILTERS)), hidden: new Set(keptList(CHOSEN_HIDDEN) ?? fleet.hidden ?? []),
  });
  filter.value = view.query;
  const trends = new Trends(), loaded = new Map(); // window -> the host's history, and when it came
  const late = new Map(); // the same for answers that came while paused: drawn after resume
  const hostWindow = !!fleet && Object.hasOwn(WINDOWS, view.window ?? '');
  let modes = keptModes(), span = hostWindow ? view.window
    : Object.hasOwn(WINDOWS, kept(CHOSEN_WINDOW) ?? '') ? kept(CHOSEN_WINDOW)
    : loadTrends ? '1h' : '5m'; // a page that was just opened has not seen an hour
  if (fleet) view.window = span;
  let bars = null, scopes = 0, opener = null;
  const asked = new Map(); // window -> when, and whether the answer is still open
  const known = new Set(); // the branches that were folded or opened once
  let model = null, rows = new Map(), shown = [], columns = [], selected = new Set();
  let matched = new Set(); // with `fleet`: the coglets that the filter lets through
  let cursor = null, paused = false, waiting = null, raf = 0, rowSeq = 0, movedAt = -Infinity, layout = '', widths = '';
  const drawn = new Map(); // id -> { row, cells }

  // -------------------------------------------------------------- what to show

  /** Reads the model again: new numbers, new rows. */
  function refresh() {
    if (pane.hidden || !model) return;
    rows = rowsOf(model, rates);
    foldToFit(rows, view.collapsed, known, OPEN_ROWS);
    drawLines();
    arrange(performance.now() - movedAt < HOLD_MS);
    if (!paused) askTrends();
  }

  /** Works the sparklines out again; the rows are drawn after it. */
  function drawLines() {
    bars = linesOf(loaded.get(span)?.history ?? trends.view(span), rows);
    drawSummary();
  }

  /** The host's history is asked for when a new model comes, so a page that rests asks for nothing. */
  async function askTrends() {
    const window = span, now = performance.now(), last = asked.get(window), scope = scopes;
    // One at a time, but one that never comes is not waited for.
    if (!loadTrends || (last && now - last.at < (last.open ? Math.max(60_000, askAgain(window)) : askAgain(window)))) return;
    const mine = { at: now, open: true };
    asked.set(window, mine);
    let answer = null;
    try { answer = await loadTrends(window); } catch { /* what there is stays, and the next time may be better */ }
    mine.open = false;
    if (scope !== scopes || asked.get(window) !== mine || !isHistory(answer)) return;
    const entry = { history: answer, at: performance.now() };
    if (paused) { late.set(window, entry); return; }
    take(window, entry);
    if (pane.hidden || !model || window !== span) return;
    drawLines(); drawRows();
  }
  function take(window, entry) {
    loaded.set(window, entry);
    trends.clear(); // the host knows more than the page
  }
  function setWindow(w) {
    span = w;
    if (fleet) view.window = w;
    keep(CHOSEN_WINDOW, w);
    drawWindow(); onWindow(w);
    if (pane.hidden || !model) return;
    drawLines(); drawRows(); askTrends();
  }
  function drawWindow() {
    for (const b of windows.children) b.setAttribute('aria-pressed', String(b.dataset.window === span));
  }

  // What each column shows: a small panel under its button.
  function setModes(next) {
    modes = next;
    keep(CHOSEN_MODES, JSON.stringify(modes));
    drawSummary(); arrange(true); drawMenu();
  }
  let inMenu = null; // what draws the menu when it is not about the columns
  function drawMenu() {
    if (menu.hidden) return;
    const focus = (menu.getRootNode?.() ?? document).activeElement, at = focus && menu.contains?.(focus) ? focus.dataset.pick : null;
    if (inMenu) {
      inMenu(menu);
      if (at) [...menu.querySelectorAll('button')].find(b => b.dataset.pick === at)?.focus();
      return;
    }
    menu.setAttribute('aria-label', 'What the columns show');
    const list = tellingColumns(rows).filter(c => c.line), modeOf = c => modes[c.key] ?? c.mode;
    const line = (key, label, about, is, pick, note = '') => {
      const row = el('div', 'tp-pick'), group = el('div', 'tp-shape');
      row.title = about;
      group.setAttribute('role', 'group');
      group.setAttribute('aria-label', label);
      for (const m of MODES) {
        const b = toggle(MODE_NAMES[m], '', () => pick(m));
        b.dataset.pick = `${key}:${m}`;
        b.setAttribute('aria-pressed', String(is(m)));
        group.append(b);
      }
      row.append(el('span', '', label), group, el('small', '', note));
      return row;
    };
    const reset = toggle('Defaults', 'Show in each column what it shows at first', () => setModes({}));
    reset.dataset.pick = 'reset';
    menu.replaceChildren(
      line('all', 'All', 'Every column', m => list.every(c => modeOf(c) === m), m => setModes({ ...modes, ...Object.fromEntries(list.map(c => [c.key, m])) })),
      ...list.map((c) => {
        const drawn = columns.find(x => x.key === c.key);
        return line(c.key, c.label, c.about, m => modeOf(c) === m, m => setModes({ ...modes, [c.key]: m }),
          !drawn ? 'no room' : drawn.mode !== modeOf(c) ? 'no room for the line' : '');
      }), reset, ...(fleet ? [shownChoice()] : []));
    // The buttons are new ones, and the focus stays where it was.
    if (at) [...menu.querySelectorAll('button')].find(b => b.dataset.pick === at)?.focus();
  }
  /** Which columns there are at all. */
  function shownChoice() {
    const group = el('div', 'tp-shown');
    group.setAttribute('role', 'group');
    group.setAttribute('aria-label', 'Shown columns');
    for (const c of tellingColumns(rows).filter(c => c.rank)) {
      const b = toggle(c.label, c.about, () => {
        if (view.hidden.has(c.key)) view.hidden.delete(c.key); else view.hidden.add(c.key);
        keep(CHOSEN_HIDDEN, JSON.stringify([...view.hidden]));
        layout = ''; arrange(true); drawMenu();
      });
      b.dataset.pick = `shown:${c.key}`;
      b.setAttribute('aria-pressed', String(!view.hidden.has(c.key)));
      group.append(b);
    }
    return group;
  }
  function showMenu(on, from = columnsBtn, draw = null) {
    if (on) { opener = from; inMenu = draw; }
    menu.hidden = !on;
    columnsBtn.setAttribute('aria-expanded', String(on));
    drawMenu();
    if (on) menu.querySelector('button')?.focus();
  }

  /** Picks and orders the rows. `hold` keeps them where they are, for a pointer about to click. */
  function arrange(hold = false) {
    if (pane.hidden || !model) return;
    view.held = hold ? new Map(shown.map((r, i) => [r.id, i])) : null;
    shown = shownRows(rows, view);
    if (fleet) matched = new Set(shownRows(rows, { ...view, tree: false, held: null }).filter(r => r.coglet).map(r => r.id));
    fitColumns();
    body.style.height = `${shown.length * rowPx}px`;
    grid.setAttribute('role', view.tree ? 'treegrid' : 'grid');
    grid.setAttribute('aria-rowcount', String(shown.length + 1));
    if (!shown.some(r => r.id === cursor)) cursor = shown.find(r => selected.has(r.id))?.id ?? null;
    drawEmpty();
    drawRows();
    drawFleet();
    const all = summaryOf(rows).count, seen = shown.reduce((n, r) => n + (r.counted ? 1 : 0) + (isFolded(r) ? r.below : 0), 0);
    onStatus(`${seen === all ? all : `${seen} of ${all}`} shown${paused ? ' · paused' : ''}`);
  }

  // ------------------------------------------------------------------- fleet

  function markBox(label, act) {
    const box = el('input', 'tp-mark');
    box.type = 'checkbox';
    box.tabIndex = -1;
    box.setAttribute('aria-label', label);
    box.addEventListener('click', (e) => { e.stopPropagation(); act(); grid.focus({ preventScroll: true }); });
    return box;
  }
  /** What a row stands for: a folder for what of it the filter lets through. */
  const standsFor = id => cogletsAt(rows, id).filter(x => matched.has(x));
  function markShown() { toggleMarks(view.marks, [...matched]); drawRows(); drawFleet(); }
  function mark(id) { toggleMarks(view.marks, standsFor(id)); drawRows(); drawFleet(); }
  function drawFleet() {
    if (!bar) return;
    bar.draw(rows, matched);
    const box = head.querySelector?.('.tp-mark'), all = [...matched], n = all.filter(id => view.marks.has(id)).length;
    if (box) { box.checked = n > 0 && n === all.length; box.indeterminate = n > 0 && n < all.length; }
  }
  function act(action) {
    // The marked rows, or without any the one the cursor is at.
    const ids = view.marks.size ? [...view.marks] : cursor === null || !rows.has(cursor) ? [] : standsFor(cursor);
    if (ids.length && (!action.enabled || action.enabled(ids))) fleet.onAction?.(action.id, ids);
  }

  /** Says why no row is shown. A table with no data has nothing that a filter could hide. */
  function drawEmpty() {
    const focused = (pane.getRootNode?.() ?? document).activeElement === showAll;
    const causes = [], text = view.query.trim();
    // A group with nothing in it, alone, is a table with no data.
    if (!shown.length && (rows.size > 1 || [...rows.values()].some(r => r.type !== 'group'))) {
      if (view.activeOnly) causes.push("'Active only'");
      if (view.group) causes.push(`the state “${view.group}”`);
      if (text) causes.push(`the text “${text}”`);
    }
    empty.hidden = shown.length > 0;
    showAll.hidden = !causes.length;
    const named = causes.length > 1 ? `${causes.slice(0, -1).join(', ')} and ${causes.at(-1)}` : causes[0];
    put(emptyText, causes.length ? `No row to show with ${named}.` : 'Nothing is here yet.');
    // New data can take the button away; the keyboard then goes on in the table.
    if (focused && (empty.hidden || showAll.hidden)) grid.focus({ preventScroll: true });
  }
  /** Takes away all that narrows the list. */
  function clearNarrowing() {
    view.query = filter.value = ''; view.group = '';
    grid.scrollTop = 0;
    drawSummary();
    if (view.activeOnly) setActiveOnly(false); else keepPlace(arrange);
    grid.focus({ preventScroll: true });
  }

  function fitColumns() {
    const ch = (ruler.offsetWidth || 720) / 100;
    columns = columnsFor(rows, Math.floor(((grid.clientWidth || 1200) - 24) / ch) - (fleet ? 4 : 0), modes, view.hidden);
    if (fleet) columns.unshift({ key: 'mark', label: '', about: 'Select', wide: 3, width: 3, mode: 'number' });
    const next = JSON.stringify([columns.map(c => [c.key, c.mode]), view.sort, view.down]);
    if (next === layout) return;
    layout = next;
    // The name grows with the page, and so does the text at the end.
    widths = columns.map(c => (c.key === 'name' ? 'minmax(26ch, 3fr)'
      : c.key === 'note' && !fleet ? 'minmax(18ch, 4fr)' : `${c.wide}ch`)).join(' ');
    head.style.gridTemplateColumns = widths;
    head.replaceChildren(...columns.map((c) => {
      const cell = el('div', `tp-cell${c.number ? ' num' : ''}`), sorted = c.key === view.sort;
      cell.setAttribute('role', 'columnheader');
      cell.title = c.about;
      if (c.key === 'mark') { cell.append(markBox('Select all shown', () => markShown())); return cell; }
      cell.setAttribute('aria-sort', sorted ? (view.down ? 'descending' : 'ascending') : 'none');
      const b = el('button', sorted ? 'sorted' : '', `${c.label}${sorted ? (view.down ? '▾' : '▴') : ''}`);
      b.type = 'button'; b.tabIndex = -1;
      b.dataset.sort = c.key;
      cell.append(b);
      return cell;
    }));
    drawn.clear();
    body.replaceChildren();
    drawMenu();
  }

  function sortBy(key, down) {
    view.sort = key; view.down = down;
    keep(CHOSEN_SORT, `${key} ${down ? 'down' : 'up'}`);
    arrange();
  }
  function drawShape() {
    treeBtn.setAttribute('aria-pressed', String(view.tree));
    listBtn.setAttribute('aria-pressed', String(!view.tree));
  }
  function setTree(on) {
    if (on === view.tree) return;
    view.tree = on;
    keep(CHOICE, on ? 'tree' : 'list');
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
  function drawActive() { activeBtn.setAttribute('aria-pressed', String(view.activeOnly)); }
  /** The person's choice, kept for the next start. `reveal` switches the filter off for one row only. */
  function setActiveOnly(on) { view.activeOnly = on; keep(CHOSEN_ACTIVE, on ? 'on' : 'off'); drawActive(); keepPlace(arrange); }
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
    const wanted = [['', `${count} total`], ...GROUPS.filter(g => groups[g] || g === view.group).map(g => [g, chipText(rows, g)])];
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
      ['busy', 'busy', sum.busy?.toFixed(2), 'Steps under way at the same time, on average over the last minute, waiting included. Programs on this computer add the processors they used'],
      ['cpu', 'CPU', sum.cpu?.toFixed(2), 'Processors in use, on average over the last minute'],
      ['rate', 'steps/min', 0, 'Steps per minute, over the last minute'],
      ['failed', 'failed/min', sum.failRate === null ? null : short(sum.failRate), 'Failed steps per minute, over the last minute', sum.failRate > 0],
      ['waiting', 'waiting', 0, 'Events waiting to be handled'],
      ['tokens', 'tokens/min', 0, 'Model tokens per minute, in and out, over the last minute'],
      ['cost', '$/min', 0, 'Estimated dollars per minute for model calls, over the last minute. + or ?: some calls told no price'],
    ];
    const telling = new Set(tellingColumns(rows).map(c => c.key));
    sums.replaceChildren(...facts.flatMap(([key, label, text, about, bad]) => {
      const c = COLUMNS.find(x => x.key === key), mode = fleet ? 'number' : modes[key] ?? c.mode;
      let value = text === 0 ? c.show(sum[key], sum) : text ?? '—'; // a rate takes a second reading
      // A total that misses what some did not report is only a lower bound.
      const field = key === 'failed' ? 'failRate' : key;
      if (fleet && sum[field] !== null && [...rows.values()].some(r => r.counted && r.own[field] === null)) value = `≥${value}`;
      if (!telling.has(key)) return [];
      const f = el('span', bad ? 'bad' : '');
      f.title = about;
      if (mode !== 'number') {
        const line = el('span', `tp-line ${key}`);
        line.classList.toggle('unsure', !!c.dollars && bars.unpriced());
        drawBars(line, bars.total(c));
        f.append(line);
      }
      if (mode !== 'line') f.append(el('b', '', value));
      f.append(document.createTextNode(mode === 'line' ? label : ` ${label}`));
      return [f];
    }));
  }

  function scheduleRows() {
    if (!raf) raf = requestAnimationFrame(() => { raf = 0; drawRows(); });
  }

  function drawRows() {
    if (pane.hidden) return;
    const top = grid.scrollTop || 0;
    const first = Math.max(0, Math.floor(top / rowPx) - 6);
    const last = Math.min(shown.length, Math.ceil((top + (grid.clientHeight || 800)) / rowPx) + 6);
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
        if (c.key === 'mark') cell.append(markBox('Select', () => mark(r.id)));
        else if (c.key === 'name') cell.append(el('span', 'tp-fold'), el('span', 'tp-prefix'), el('span', 'tp-name'), el('span', 'tp-below'));
        else if (c.mode !== 'number') {
          const value = el('span', 'tp-value');
          value.style.width = c.mode === 'line' ? '0' : `${c.width + 1}ch`; // so that the lines stand in one column
          cell.append(el('span', `tp-line ${c.key}`), value);
        }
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
    row.style.transform = `translateY(${index * rowPx}px)`;
    row.setAttribute('aria-rowindex', String(index + 2));
    row.setAttribute('aria-selected', String(selected.has(r.id)));
    if (view.tree) {
      row.setAttribute('aria-level', String(r.depth + 1));
      if (r.kids.length) row.setAttribute('aria-expanded', String(!folded)); else row.removeAttribute('aria-expanded');
    } else { row.removeAttribute('aria-level'); row.removeAttribute('aria-expanded'); }
    columns.forEach((c, i) => {
      const cell = cells[i];
      if (c.key === 'mark') {
        const box = cell.children[0], stands = standsFor(r.id), is = markOf(view.marks, stands);
        cell.className = 'tp-cell mark';
        box.hidden = !stands.length;
        box.checked = is === 'all'; box.indeterminate = is === 'some';
        box.setAttribute('aria-label', `Select ${r.prefix}${r.name}`);
        row.classList.toggle('marked', is === 'all');
      } else if (c.key === 'name') {
        const [arrow, prefix, name, below] = cell.children;
        cell.className = 'tp-cell name';
        const indent = view.tree ? Math.min(r.depth, DEEPEST) * 16 : 0;
        cell.style.paddingLeft = `${indent}px`;
        cell.style.backgroundSize = `${indent}px 100%`; // the lines of the tree
        put(arrow, !view.tree ? '' : r.kids.length ? (folded ? '▸' : '▾') : ' ');
        put(prefix, view.tree || !r.prefix ? '' : `\u200e${r.prefix}\u200e`);
        put(name, r.name);
        put(below, folded ? ` +${r.below}` : fleet && r.container ? ` ${r.below}` : '');
        cell.title = `${r.prefix}${r.name}`;
      } else {
        // A dash is a number this row lacks; a row that reports no numbers at all stays empty.
        const value = c.key === 'word' ? word : c.value(r, v);
        let text = value === null && r.silent && !r.container ? '' : c.show(value, v);
        if (fleet) {
          if (c.key === 'word') text = fleet.words?.[whole ? group : r.status] ?? text;
          const lacks = c.number && whole && r.partial.has(c.key) && r.sum[c.key] !== null;
          if (lacks && value !== null) text = `≥${text}`;
          if (c.number) cell.title = value === null ? 'Not known' : lacks ? 'At least: not all below report this' : '';
        }
        const faint = c.number && (value === null || value === 0);
        const bad = c.key === 'failed' && value > 0;
        cell.className = `tp-cell ${c.key}${c.number ? ' num' : ''}${{ number: ' plain', line: ' lined', both: ' lined' }[c.mode]}${faint ? ' faint' : ''}`
          + `${bad ? (v.failRate > 0 ? ' bad' : ' warn') : ''}${c.key === 'waiting' && value > 0 ? ' warn' : ''}`;
        const [line, number] = c.mode === 'number' ? [null, cell] : cell.children;
        if (line) {
          const values = bars.of(c, r, whole), peak = Math.max(0, ...values);
          drawBars(line, peak > 0 || (whole ? value : c.known(r)) !== null ? values : null, peak);
          const unsure = c.dollars && bars.unpriced(r, whole), top = c.key === 'busy' && r.own.steps !== null && !whole ? Math.min(1, peak) : peak;
          line.classList.toggle('unsure', unsure);
          cell.title = [peak > 0 && (c.perMinute ? `At most ${c.perMinute(top)} per minute in the last ${WINDOW_NAMES[span]}`
            : `Now ${text}, at most ${c.show(top, {})} in the last ${WINDOW_NAMES[span]}`), unsure && 'some calls told no price'].filter(Boolean).join('; ');
        }
        put(number, c.mode === 'line' ? '' : text);
        if (c.key === 'note') { cell.title = text; cell.classList.toggle('faint', r.unstated); }
        if (c.key === 'busy' && c.mode !== 'line') number.style.backgroundSize = `${Math.round(Math.min(1, value ?? 0) * 100)}% 100%`;
      }
    });
  }

  /** Bars on a thin line, which begins where there are numbers. Each row has its own scale. */
  function drawBars(cell, values, peak = Math.max(0, ...(values ?? []))) {
    const from = values ? values.findIndex(v => v !== null) : -1;
    const d = peak > 0 ? values.map((v, i) => (v ? `M${i} 10V${(10 - Math.max(1.5, (v / peak) * 10)).toFixed(1)}H${i + 0.8}V10Z` : '')).join('') : '';
    const key = `${from} ${values?.length} ${d}`;
    if (cell.dataset.d === key) return;
    cell.dataset.d = key;
    if (from < 0) { cell.replaceChildren(); return; }
    const svg = document.createElementNS(SVG_NS, 'svg');
    svg.setAttribute('viewBox', `0 0 ${values.length} 10`);
    svg.setAttribute('preserveAspectRatio', 'none');
    svg.setAttribute('aria-hidden', 'true');
    for (const [name, path] of [['base', `M${from} 10V9.3H${values.length}V10Z`], ['bars', d]]) {
      if (!path) continue;
      const p = document.createElementNS(SVG_NS, 'path');
      p.setAttribute('class', name);
      p.setAttribute('d', path);
      svg.append(p);
    }
    cell.replaceChildren(svg);
  }

  // --------------------------------------------------------------------- input

  /** Scrolls just far enough for the row to be in view; a row that is not shown stays so. */
  function showRow(id) {
    const i = shown.findIndex(r => r.id === id);
    if (i < 0) return;
    const top = i * rowPx, height = (grid.clientHeight || 800) - rowPx - 4; // the head covers one row
    if (top < grid.scrollTop) grid.scrollTop = top;
    else if (top + rowPx > grid.scrollTop + height) grid.scrollTop = top + rowPx - height;
    drawRows();
  }
  const showCursor = () => showRow(cursor);
  function moveTo(index) {
    if (!shown.length) return;
    cursor = shown[Math.max(0, Math.min(shown.length - 1, index))].id;
    showCursor();
  }

  function onKey(e) {
    if (e.altKey || e.ctrlKey || e.metaKey || e.target !== grid) return;
    const at = shown.findIndex(r => r.id === cursor), r = shown[at];
    const page = Math.max(1, Math.floor((grid.clientHeight || 800) / rowPx) - 2);
    const i = columns.findIndex(c => c.key === view.sort), spans = Object.keys(WINDOWS);
    const sortTo = (c) => { if (c && c.key !== 'mark') sortBy(c.key, !!c.number); };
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
      '<': () => sortTo(columns[i - 1]), '>': () => sortTo(columns[i + 1]),
      r: () => sortBy(view.sort, !view.down),
      '*': () => { if (view.tree && r?.kids.length && !isNarrowed(view)) openAll(r); },
      w: () => setWindow(spans[(spans.indexOf(span) + 1) % spans.length]), c: () => showMenu(true, grid),
      t: () => setTree(!view.tree), i: () => setActiveOnly(!view.activeOnly),
    };
    if (fleet) {
      Object.assign(keys, {
        h: keys.ArrowLeft, l: keys.ArrowRight, x: () => { if (r) mark(r.id); }, a: markShown,
        // `t` belongs to a command; the capital keeps the tree and the list.
        T: keys.t,
      });
      delete keys.t;
      for (const a of fleet.actions ?? []) if (a.key) keys[a.key] = () => act(a);
      // Esc closes the details first, and then takes the marks away.
      if (!selected.size && view.marks.size) keys.Escape = () => { view.marks.clear(); drawRows(); drawFleet(); };
    }
    if (!Object.hasOwn(keys, e.key)) return;
    e.preventDefault(); e.stopPropagation();
    keys[e.key]();
  }

  grid.addEventListener('keydown', onKey);
  grid.addEventListener('focus', () => { if (cursor === null) moveTo(Math.ceil(grid.scrollTop / rowPx)); });
  grid.addEventListener('scroll', scheduleRows, { passive: true });
  body.addEventListener('pointermove', () => { movedAt = performance.now(); }, { passive: true });
  body.addEventListener('pointerleave', () => { movedAt = -Infinity; });
  head.addEventListener('click', (e) => {
    const key = e.target.dataset?.sort, c = COLUMNS.find(x => x.key === key);
    if (!c) return;
    sortBy(key, key === view.sort ? !view.down : !!c.number);
    grid.focus({ preventScroll: true }); // the button is a new one now
  });
  head.addEventListener('contextmenu', (e) => { e.preventDefault(); showMenu(true, grid); });
  const onOutside = (e) => { if (!menu.hidden && !menu.contains(e.target) && !columnsBtn.contains(e.target) && !opener?.contains?.(e.target)) showMenu(false); };
  rootEl.addEventListener('pointerdown', onOutside);
  menu.addEventListener('keydown', (e) => {
    if (e.key !== 'Escape') return;
    e.preventDefault(); e.stopPropagation();
    showMenu(false); opener.focus({ preventScroll: true });
  });
  // Shift-click adds rows to the selection, so it must not also select the text between them. A press that
  // is prevented gives no focus either, so the table takes it here, without a ring, as with any press.
  body.addEventListener('mousedown', (e) => {
    if (!e.shiftKey || !e.target.closest?.('.tp-row')) return;
    e.preventDefault();
    grid.focus({ preventScroll: true, focusVisible: false });
  });
  body.addEventListener('click', (e) => {
    const id = e.target.closest?.('.tp-row')?.dataset.nodeId;
    if (!id || e.target.className === 'tp-cell mark') return;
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
  if (fleet) {
    pane.classList.add('tp-run');
    bar = createFleetBar({
      view, actions: fleet.actions, onAction: fleet.onAction, textOf,
      redraw: () => { drawRows(); drawFleet(); },
      keepSaved: () => keep(SAVED_FILTERS, JSON.stringify(view.saved)),
      setQuery: (q) => { view.query = filter.value = q; grid.scrollTop = 0; keepPlace(arrange); drawMenu(); },
      openMenu: (draw, from) => showMenu(menu.hidden || inMenu === null || opener !== from, from, draw),
    });
    pane.insertBefore(bar.element, summary);
    toggles.append(bar.facets);
    toggles.classList.add('tp-run-toggles');
    filter.placeholder = 'Filter: path, state:paused, wait>0  /';
    const size = () => { rowPx = fleet.rowHeight?.() ?? ROW_PX; pane.style.setProperty('--tp-row', `${rowPx}px`); };
    size();
    fleetMedia = globalThis.matchMedia?.('(max-width: 760px)');
    onFleetResize = () => { size(); layout = ''; arrange(); };
    fleetMedia?.addEventListener?.('change', onFleetResize);
  }
  drawShape(); drawWindow(); drawActive();
  if (hostWindow || loadTrends || kept(CHOSEN_WINDOW)) onWindow(span);
  const observer = typeof ResizeObserver === 'function' ? new ResizeObserver(() => arrange(true)) : null;
  observer?.observe(grid);

  /** A mark on what is gone would act on nothing that can be seen. */
  function pruneMarks() {
    if (fleet && model) for (const id of view.marks) if (!model.nodes.has(id)) view.marks.delete(id);
  }

  return {
    element: pane,
    toolbar: toggles,
    view,
    report: result => bar?.report(result),
    /** Takes a new model. Numbers are counted also while the table is hidden or paused. */
    render(next, isNewScope = false) {
      if (isNewScope || !next) { rates.clear(); trends.clear(); loaded.clear(); late.clear(); asked.clear(); scopes++; view.collapsed.clear(); known.clear(); cursor = null; if (fleet) { view.marks.clear(); bar?.report(null); } }
      if (next) {
        for (const [w, { at }] of loaded) if (performance.now() - at > goodFor(w)) loaded.delete(w);
        for (const n of next.nodes.values()) { rates.add(n.id, n.stats); if (!loaded.has(span)) trends.add(n.id, n.stats); }
        for (const kept of [rates, trends]) kept.keep(id => next.nodes.has(id));
      }
      if (paused && next && !isNewScope) { waiting = next; return; }
      waiting = null;
      model = next;
      pruneMarks();
      if (model) keepPlace(refresh);
      else { rows = new Map(); shown = []; drawn.clear(); body.replaceChildren(); body.style.height = ''; empty.hidden = true; chips.replaceChildren(); sums.replaceChildren(); matched.clear(); drawFleet(); }
    },
    show(on) {
      pane.hidden = !on;
      layout = '';
      if (!on) return;
      keepPlace(refresh);
      // Coming from the map, the one selected row may be far from where the table was left.
      if (selected.size === 1) showRow(...selected);
    },
    setPaused(on) {
      paused = on;
      if (!on && waiting) { model = waiting; waiting = null; pruneMarks(); }
      if (!on) {
        for (const [w, entry] of late) if (performance.now() - entry.at <= goodFor(w)) take(w, entry);
        late.clear();
      }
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
        drawActive();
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
      fleetMedia?.removeEventListener?.('change', onFleetResize);
      rootEl.removeEventListener?.('pointerdown', onOutside);
      pane.remove();
    },
  };
}
