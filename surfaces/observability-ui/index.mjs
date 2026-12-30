/**
 * Public entrypoint: createObservabilityUI(container, options)
 * Minimal non-truncating top bar, a table like `top`, 120fps semantic-zoom SVG canvas,
 * floating telemetry/I-O side panel, and full scope/teardown lifecycle.
 */

import { createCanvas } from './canvas.mjs';
import { normalizeSnapshot } from './model.mjs';
import { createPanel, renderDescriptors, setPressed, viewDescriptors } from './panel.mjs';
import { createTable } from './table.mjs';

let instanceSeq = 0;

// Where the browser keeps what the person last chose in the top bar. Paused is never kept.
const CHOSEN_VIEW = 'coglet-console-view', CHOSEN_STREAMS = 'coglet-console-streams', CHOSEN_LENS = 'coglet-console-lens';
function kept(key) { try { return localStorage.getItem(key); } catch { return null; } }
function keep(key, text) { try { localStorage.setItem(key, text); } catch { /* the page may keep nothing */ } }

export function createObservabilityUI(container, options = {}) {
  if (!container) throw new Error('Container element is required');
  const instId = ++instanceSeq;
  const rootEl = document.createElement('div');
  rootEl.className = 'obs-root';
  rootEl.id = `obs-${instId}`;
  container.replaceChildren(rootEl);

  // Minimal non-truncating top bar (no LOD tabs, no -/slider/+ zoom buttons)
  const topbar = document.createElement('header');
  topbar.className = 'obs-topbar';
  const brandWrap = document.createElement('div');
  brandWrap.className = 'obs-brand';
  const brandTitle = document.createElement('strong');
  brandTitle.textContent = options.brand || 'COGENT';
  const zoomOut = document.createElement('output');
  zoomOut.className = 'obs-zoom';
  zoomOut.textContent = '100%';
  const fitBtn = document.createElement('button');
  fitBtn.type = 'button';
  fitBtn.className = 'btn-outline';
  fitBtn.append(document.createTextNode('Fit '), Object.assign(document.createElement('kbd'), { textContent: 'F' }));
  brandWrap.append(brandTitle, zoomOut, fitBtn);

  const spacer = document.createElement('div');
  spacer.className = 'obs-spacer';

  const streamGroup = document.createElement('div');
  streamGroup.className = 'obs-pill-group obs-streams';
  streamGroup.setAttribute('role', 'group');
  streamGroup.setAttribute('aria-label', 'Visible flow streams');
  const streamDefs = [
    ['data', 'Data', 'var(--cyan)', true],
    ['policy', 'Policy', 'var(--amber)', true],
    ['patches', 'Patches', 'var(--patch-purple)', true],
    ['exceptions', 'Exceptions', 'var(--exc-red)', false],
  ];
  const streamBtns = new Map();
  for (const [key, label, color, on] of streamDefs) {
    const b = document.createElement('button');
    b.type = 'button';
    b.dataset.stream = key;
    setPressed(b, on);
    const dot = document.createElement('i');
    dot.style.background = color;
    b.append(dot, document.createTextNode(label));
    streamGroup.append(b);
    streamBtns.set(key, b);
  }

  const lensGroup = document.createElement('div');
  lensGroup.className = 'obs-pill-group obs-hide-narrow';
  lensGroup.setAttribute('role', 'group');
  lensGroup.setAttribute('aria-label', 'Load indicator lens');
  const loadBtn = Object.assign(document.createElement('button'), { type: 'button', textContent: 'Load' });
  const pureBtn = Object.assign(document.createElement('button'), { type: 'button', textContent: 'Pure' });
  setPressed(loadBtn, true);
  setPressed(pureBtn, false);
  lensGroup.append(loadBtn, pureBtn);
  // The lens only changes load bars, so it shows once the drawn snapshot has load. An inline style, since the
  // class sets `display`; '' leaves the table view and narrow windows to the stylesheet.
  const offerLens = (model) => {
    lensGroup.style.display = model && [...model.nodes.values()].some(n => n.load) ? '' : 'none';
  };
  offerLens(null);

  const findBtn = document.createElement('button');
  findBtn.type = 'button';
  findBtn.className = 'obs-find btn-outline';
  findBtn.append(document.createTextNode('Find '), Object.assign(document.createElement('kbd'), { textContent: '/' }));

  // A stream button only changes wires of its stream, so it shows while the drawn snapshot has one. It stays
  // pressed or not while hidden. Inline styles, as for the lens.
  const offerStreams = (model) => {
    const wired = new Set(model?.edges.map(e => e.stream));
    const at = rootEl.getRootNode?.().activeElement;
    for (const [key, b] of streamBtns) b.style.display = wired.has(key) ? '' : 'none';
    const shown = [...streamBtns.values()].filter(b => b.style.display === '');
    streamGroup.style.display = shown.length ? '' : 'none';
    // A hidden button drops the focus on the page, where Tab starts over.
    if ([...streamBtns.values()].includes(at) && !shown.includes(at)) (shown[0] ?? findBtn).focus({ preventScroll: true });
  };
  offerStreams(null);

  const liveBtn = Object.assign(document.createElement('button'), {
    type: 'button', className: 'btn-outline', textContent: '◉ Live',
  });
  liveBtn.setAttribute('aria-pressed', 'true');

  const viewBtn = Object.assign(document.createElement('button'), { type: 'button', className: 'obs-view-toggle btn-outline' });

  topbar.append(brandWrap, spacer, streamGroup, lensGroup, findBtn);
  rootEl.append(topbar);

  const statusbar = document.createElement('footer');
  statusbar.className = 'obs-statusbar';
  const statusLeft = document.createElement('span');
  const MAP_HELP = 'Scroll / pinch / + -: zoom · Drag card: move · Drag background / arrows: pan · Click: toggle card & in/out flow · Shift-click / Shift-drag: multi-select';
  const TABLE_HELP = '↑ ↓: move · Enter: details · /: filter · ← →: fold, open · *: open all below · t: tree or list · i: active only · w: time window · c: columns · < >: sort by the next column · r: reverse';
  const statusRight = document.createElement('span');
  statusbar.append(statusLeft, statusRight);

  let errorBanner = null;
  let currentModel = null;
  let currentScope = null;
  let paused = false;
  let held = null; // the newest snapshot of this scope that came while paused
  let reported = '[]';

  // Tells the host once per change, not on every update of the same selection.
  function reportSelection(selIds) {
    const ids = [...selIds], key = JSON.stringify(ids);
    if (key === reported) return;
    reported = key;
    // An error of the host is not one of the snapshot being drawn.
    try { options.onSelectionChange?.(ids); } catch (err) { console.error('onSelectionChange failed', err); }
  }

  // Closing the details must not leave the focus on the page, where the table keys do nothing and Tab starts over.
  let trail = []; // the card selected last, then what it is inside of
  const focused = () => rootEl.getRootNode?.().activeElement;
  const inDetails = () => {
    const at = focused();
    return !!at && !!rootEl.querySelector('.obs-panel')?.contains?.(at);
  };
  function handBackFocus() {
    if (showsTable) { table.element.querySelector('.tp-grid').focus({ preventScroll: true }); return; }
    // The canvas pans a card that gets the focus into view. Here the camera stays, so the card is not told.
    const still = (e) => e.stopPropagation();
    rootEl.addEventListener('focus', still, true);
    const cards = [...rootEl.querySelectorAll('.node-box')];
    // A card that is gone, or not drawn at this zoom, cannot take the focus: what it is inside of does.
    const took = trail.some((id) => {
      const card = cards.find(c => c.dataset.nodeId === id);
      card?.focus({ preventScroll: true });
      return !!card && focused() === card;
    });
    rootEl.removeEventListener('focus', still, true);
    if (!took) findBtn.focus({ preventScroll: true });
  }

  /** Selects a node on the map and moves the camera to it, no closer than it takes to see it among its surroundings. */
  function jumpTo(id) {
    // What is inside a compact container is drawn from 225% on.
    const parentId = currentModel?.nodes.get(id)?.parentId;
    canvas.focusAndSelect(id, currentModel?.nodes.get(parentId)?._lod2Container ? 2.25 : 1.5);
  }

  /** Selects a node and brings it into view, in the view that is shown. */
  const goTo = (id) => (showsTable ? showInTable(id) : jumpTo(id));

  /** 'Up to <parent>'. The button goes with the details it is in, so the focus goes on to the next one, or to the heading. */
  function goUp(id) {
    const pressed = inDetails() ? focused() : null;
    goTo(id);
    const at = focused();
    // The host may have put the focus elsewhere when it was told of the selection.
    if (!pressed || (at && at !== pressed && at !== document.body)) return;
    const details = rootEl.querySelector('.obs-panel');
    (details.querySelector('[data-focus="up"]') ?? details.querySelector('h2')).focus({ preventScroll: true });
  }

  const panel = createPanel(rootEl, {
    onClearSelection: () => canvas.clearSelection(),
    onZoomToNode: (id) => { showTable(false); canvas.zoomToNode(id); },
    onSelectSingle: goUp,
    onToggleMulti: (id) => canvas.toggleMulti(id),
    onFocusAndSelect: goTo,
  }, options);

  const canvas = createCanvas(rootEl, instId, {
    overview: options.overview === true,
    cardBadges: (node) => viewDescriptors(options, node, 'cardBadges'),
    renderCardBadges: (node) => renderDescriptors(viewDescriptors(options, node, 'cardBadges'), node, options),
    onZoomChange: (pct) => { zoomOut.textContent = `${pct}%`; },
    onSelectionChange: (selIds, wireCount) => {
      const closing = selIds.size === 0 && inDetails(); // asked before the panel hides and drops the focus
      if (selIds.size) {
        trail = [];
        for (let id = [...selIds].at(-1); id && !trail.includes(id); id = currentModel?.nodes.get(id)?.parentId) trail.push(id);
      }
      panel.render(currentModel, selIds);
      rootEl.classList.toggle('has-selection', selIds.size > 0);
      table.setSelection(selIds);
      if (closing) handBackFocus(); // before the host is told, which may put the focus elsewhere
      if (!currentModel) return;
      reportSelection(selIds);
      if (showsTable) return;
      if (selIds.size === 0) {
        statusRight.textContent = `${currentModel.brand} · ${currentModel.nodes.size} nodes · ${currentModel.edges.length} wires`;
      } else {
        statusRight.textContent = `${selIds.size} selected · ${wireCount} visible wire${wireCount === 1 ? '' : 's'} · Click again or Esc to close`;
      }
    },
  });
  const table = createTable(rootEl, {
    // A paused table can hold rows that are gone.
    onSelect: (id, multi) => (held ?? currentModel)?.nodes.has(id) && (multi ? canvas.toggleMulti(id) : canvas.selectSingle(id)),
    onStatus: (text) => { statusRight.textContent = text; },
    onWindow: panel.setTimeRange,
    loadTrends: options.loadTrends,
    fleet: options.fleet,
  });
  topbar.append(...[table.toolbar, options.toolbar, viewBtn, liveBtn].filter(Boolean));
  let showsTable = false;
  const showTable = (show) => {
    showsTable = show;
    rootEl.classList.toggle('table-view', show);
    viewBtn.textContent = show ? 'Map' : 'Table';
    viewBtn.title = show ? 'Show who sends to whom, as a map' : 'Show one row per coglet, like top';
    // The bar cuts the help off in a narrow window: the title still has all of it.
    statusLeft.textContent = statusLeft.title = show ? options.fleet?.help ?? TABLE_HELP : MAP_HELP;
    canvas.setShown(!show);
    table.show(show);
  };
  function showInTable(id) { canvas.selectOnly(id); table.reveal(id); }
  // Only the button keeps the view: the page also changes it itself, as for 'Zoom Inside'.
  const chosenView = kept(CHOSEN_VIEW);
  showTable(chosenView === 'table' || (chosenView !== 'map' && options.overview === true));
  viewBtn.addEventListener('click', () => { showTable(!showsTable); keep(CHOSEN_VIEW, showsTable ? 'table' : 'map'); });
  rootEl.append(statusbar);
  // The bar wraps when one row is too narrow for it. The stylesheet starts what is below where the bar ends.
  // A frame later: moving the map while sizes are being reported would make the browser report a resize loop.
  const barObserver = typeof ResizeObserver === 'function' ? new ResizeObserver(() => requestAnimationFrame(() => {
    if (topbar.offsetHeight) rootEl.style.setProperty('--topbar-h', `${topbar.offsetHeight}px`);
  })) : null;
  barObserver?.observe(topbar);

  fitBtn.addEventListener('click', () => canvas.fitWholePicture(true));
  let chosenStreams = null;
  try { chosenStreams = JSON.parse(kept(CHOSEN_STREAMS)); } catch { /* damaged: the first choices stay */ }
  for (const [key, , , on] of streamDefs) {
    const b = streamBtns.get(key), chosen = chosenStreams?.[key];
    if (typeof chosen === 'boolean' && chosen !== on) setPressed(b, canvas.toggleStream(key));
    b.addEventListener('click', () => {
      setPressed(b, canvas.toggleStream(key));
      const active = canvas.getActiveStreams();
      keep(CHOSEN_STREAMS, JSON.stringify(Object.fromEntries(streamDefs.map(([k]) => [k, active.has(k)]))));
    });
  }
  const setLens = (load) => { setPressed(loadBtn, load); setPressed(pureBtn, !load); canvas.setLoadLens(load); };
  if (kept(CHOSEN_LENS) === 'pure') setLens(false);
  loadBtn.addEventListener('click', () => { setLens(true); keep(CHOSEN_LENS, 'load'); });
  pureBtn.addEventListener('click', () => { setLens(false); keep(CHOSEN_LENS, 'pure'); });
  const find = () => {
    if (!currentModel) return;
    if (showsTable) table.focusFilter(); else panel.openSearch(currentModel);
  };
  findBtn.addEventListener('click', find);
  liveBtn.addEventListener('click', () => {
    paused = !paused;
    liveBtn.setAttribute('aria-pressed', String(!paused));
    liveBtn.textContent = paused ? '⏸ Paused' : '◉ Live';
    rootEl.classList.toggle('paused', paused);
    if (!paused && held) {
      try { drawMap(held, false); } catch (err) { reject(err); }
    }
    table.setPaused(paused);
  });

  // An arrow moves the view its way, so the picture goes the other way.
  const PAN = 80, ZOOM = 1.25;
  const cameraKeys = new Map([
    ['+', () => canvas.zoomBy(ZOOM)],
    ['-', () => canvas.zoomBy(1 / ZOOM)],
    ['ArrowLeft', () => canvas.panBy(PAN, 0)],
    ['ArrowRight', () => canvas.panBy(-PAN, 0)],
    ['ArrowUp', () => canvas.panBy(0, PAN)],
    ['ArrowDown', () => canvas.panBy(0, -PAN)],
  ]);

  const onKeyDown = (e) => {
    if (e.target instanceof HTMLInputElement || e.target instanceof HTMLTextAreaElement || e.target?.tagName === 'SELECT') {
      if (e.key === 'Escape') panel.closeSearch();
      return;
    }
    const plain = !e.ctrlKey && !e.metaKey && !e.altKey;
    const key = e.key.toLowerCase();
    // ⌘F and Ctrl+F find as ⌘K does. With Shift, Alt, or ⌘ and Ctrl together (full screen) F stays the browser's.
    const findChord = ((e.metaKey || e.ctrlKey) && key === 'k')
      || (key === 'f' && e.metaKey !== e.ctrlKey && !e.altKey && !e.shiftKey);
    // The Find dialog is modal: its keys are not for the map behind it.
    const finding = panel.searchOpen();
    // Many layouts need Shift for +. Resize edges and the details keep their own keys.
    const move = plain && (!e.shiftKey || e.key === '+') && !showsTable && !finding
      && !e.target?.closest?.('.obs-edge') && !e.target?.closest?.('.obs-panel') && cameraKeys.get(e.key);
    if (move) { if (move()) e.preventDefault(); }
    else if (plain && key === 'f' && !showsTable && !finding) { e.preventDefault(); canvas.fitWholePicture(true); }
    else if ((plain && e.key === '/') || findChord) {
      e.preventDefault(); find();
    } else if (e.key === 'Escape') {
      if (finding) panel.closeSearch(); else canvas.clearSelection();
    }
  };
  window.addEventListener('keydown', onKeyDown);

  function showError(msg) {
    if (!errorBanner) {
      errorBanner = document.createElement('div');
      errorBanner.className = 'obs-error-banner';
      errorBanner.setAttribute('role', 'alert');
      rootEl.append(errorBanner);
    }
    errorBanner.textContent = msg;
  }

  /** Puts a model on the map and, through the selection, into the details. */
  function drawMap(next, isNewScope) {
    held = null;
    if (isNewScope) { panel.resetState(); trail = []; } // the same id in another scope is another card
    currentModel = next;
    currentScope = next.scope;
    brandTitle.textContent = next.brand.toUpperCase();
    canvas.setModel(next, isNewScope);
    offerStreams(next);
    offerLens(next);
  }

  /** Nothing of an earlier snapshot stays on the page, paused or not. */
  function reject(err) {
    const closing = inDetails();
    trail = [];
    held = null;
    currentModel = null;
    currentScope = null;
    canvas.clear();
    offerStreams(null);
    offerLens(null);
    table.render(null);
    panel.resetState();
    panel.render(null, new Set());
    statusRight.textContent = 'Invalid snapshot';
    showError(`Invalid snapshot: ${err.message}`);
    if (closing) handBackFocus();
    reportSelection([]);
  }

  return {
    /** With `options.fleet`: the state that the table shares with the host's other views. */
    viewState: table.view,
    /** Says what came of a command on marked rows, see `fleetbar.mjs`. */
    report: result => table.report(result),
    update(snapshot) {
      try {
        const next = normalizeSnapshot(snapshot);
        if (errorBanner) { errorBanner.remove(); errorBanner = null; }
        const isNewScope = currentScope !== next.scope;
        if (paused && !isNewScope) held = next;
        else drawMap(next, isNewScope);
        table.render(next, isNewScope); // holds it too while paused, and counts it
      } catch (err) {
        reject(err);
      }
    },
    fit: (animate = true) => canvas.fitWholePicture(animate),
    clearSelection: () => canvas.clearSelection(),
    /** Takes the patch histories and memory answers off the page, also a paused one and a query under way. The selection stays. */
    dropAnswers() {
      for (const model of [currentModel, held]) for (const node of model?.nodes.values() ?? []) {
        node.telemetry = { ...node.telemetry, patches: undefined, memories: node.telemetry.memories && [] };
      }
      panel.dropAnswers();
    },
    /** Selects one node by id and moves the camera to it, no closer than it takes to see it among its surroundings. False if there is no such node. */
    select(id) {
      if (!currentModel?.nodes.has(id)) return false;
      goTo(id);
      return true;
    },
    destroy() {
      window.removeEventListener('keydown', onKeyDown);
      barObserver?.disconnect();
      canvas.destroy();
      table.destroy();
      panel.destroy();
      rootEl.remove();
    },
  };
}
