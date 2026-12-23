/**
 * Public entrypoint: createObservabilityUI(container, options)
 * Minimal non-truncating top bar, 120fps semantic-zoom SVG canvas,
 * floating telemetry/I-O side panel, and full scope/teardown lifecycle.
 */

import { createCanvas } from './canvas.mjs';
import { normalizeSnapshot } from './model.mjs';
import { createPanel, renderDescriptors, viewDescriptors } from './panel.mjs';
import { createTree } from './tree.mjs';

let instanceSeq = 0;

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
    if (on) b.className = 'active';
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
  const loadBtn = Object.assign(document.createElement('button'), { type: 'button', className: 'active', textContent: 'Load' });
  const pureBtn = Object.assign(document.createElement('button'), { type: 'button', textContent: 'Pure' });
  lensGroup.append(loadBtn, pureBtn);

  const findBtn = document.createElement('button');
  findBtn.type = 'button';
  findBtn.className = 'btn-outline';
  findBtn.append(document.createTextNode('Find '), Object.assign(document.createElement('kbd'), { textContent: '/' }));

  const liveBtn = Object.assign(document.createElement('button'), {
    type: 'button', className: 'btn-outline', textContent: '◉ Live',
  });
  liveBtn.setAttribute('aria-pressed', 'true');

  topbar.append(brandWrap, spacer, streamGroup, lensGroup, findBtn, liveBtn);
  rootEl.append(topbar);

  const statusbar = document.createElement('footer');
  statusbar.className = 'obs-statusbar';
  const statusLeft = document.createElement('span');
  statusLeft.textContent = 'Scroll / pinch: zoom · Drag card: move · Drag background: pan · Click: toggle card & in/out flow · Shift-click / Shift-drag: multi-select';
  const statusRight = document.createElement('span');
  statusbar.append(statusLeft, statusRight);

  let errorBanner = null;
  let currentModel = null;
  let currentScope = null;
  let reported = '[]';

  // Tells the host once per change, not on every update of the same selection.
  function reportSelection(selIds) {
    const ids = [...selIds], key = JSON.stringify(ids);
    if (key === reported) return;
    reported = key;
    // An error of the host is not one of the snapshot being drawn.
    try { options.onSelectionChange?.(ids); } catch (err) { console.error('onSelectionChange failed', err); }
  }

  const panel = createPanel(rootEl, {
    onClearSelection: () => canvas.clearSelection(),
    onZoomToNode: (id) => canvas.zoomToNode(id),
    onSelectSingle: (id) => canvas.selectSingle(id),
    onToggleMulti: (id) => canvas.toggleMulti(id),
    onFocusAndSelect: (id) => canvas.focusAndSelect(id),
  }, options);

  const canvas = createCanvas(rootEl, instId, {
    overview: options.overview === true,
    renderCardBadges: (node) => renderDescriptors(viewDescriptors(options, node, 'cardBadges'), node, options),
    onZoomChange: (pct) => { zoomOut.textContent = `${pct}%`; },
    onSelectionChange: (selIds, wireCount) => {
      panel.render(currentModel, selIds);
      if (!currentModel) return;
      reportSelection(selIds);
      if (selIds.size === 0) {
        statusRight.textContent = `${currentModel.brand} · ${currentModel.nodes.size} nodes · ${currentModel.edges.length} wires`;
      } else {
        statusRight.textContent = `${selIds.size} selected · ${wireCount} visible wire${wireCount === 1 ? '' : 's'} · Click again or Esc to close`;
      }
    },
  });
  const tree = createTree(rootEl, (id, multi) => multi ? canvas.toggleMulti(id) : canvas.selectSingle(id),
    { subtitles: options.overview === true });
  const treeBtn = Object.assign(document.createElement('button'), { type: 'button', className: 'obs-tree-toggle btn-outline', textContent: 'Tree View' });
  const showTree = (show) => {
    tree.element.hidden = !show;
    rootEl.classList.toggle('tree-view', show);
    treeBtn.textContent = show ? 'Canvas View' : 'Tree View';
    treeBtn.setAttribute('aria-pressed', String(show));
  };
  showTree(options.overview === true);
  treeBtn.addEventListener('click', () => showTree(tree.element.hidden));
  rootEl.querySelector('.obs-hud-top').append(treeBtn);
  rootEl.append(statusbar);

  fitBtn.addEventListener('click', () => canvas.fitWholePicture(true));
  for (const [key, b] of streamBtns) {
    b.addEventListener('click', () => b.classList.toggle('active', canvas.toggleStream(key)));
  }
  loadBtn.addEventListener('click', () => { loadBtn.classList.add('active'); pureBtn.classList.remove('active'); canvas.setLoadLens(true); });
  pureBtn.addEventListener('click', () => { pureBtn.classList.add('active'); loadBtn.classList.remove('active'); canvas.setLoadLens(false); });
  findBtn.addEventListener('click', () => { if (currentModel) panel.openSearch(currentModel); });
  liveBtn.addEventListener('click', () => {
    const on = liveBtn.getAttribute('aria-pressed') !== 'true';
    liveBtn.setAttribute('aria-pressed', String(on));
    liveBtn.textContent = on ? '◉ Live' : '⏸ Paused';
    rootEl.classList.toggle('paused', !on);
  });

  const onKeyDown = (e) => {
    if (e.target instanceof HTMLInputElement || e.target instanceof HTMLTextAreaElement) {
      if (e.key === 'Escape') panel.closeSearch();
      return;
    }
    if (e.key === 'f' || e.key === 'F') { e.preventDefault(); canvas.fitWholePicture(true); }
    else if (e.key === '/' || ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k')) {
      e.preventDefault(); if (currentModel) panel.openSearch(currentModel);
    } else if (e.key === 'Escape') { panel.closeSearch(); canvas.clearSelection(); }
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

  return {
    update(snapshot) {
      try {
        const next = normalizeSnapshot(snapshot);
        if (errorBanner) { errorBanner.remove(); errorBanner = null; }
        const isNewScope = currentScope !== next.scope;
        if (isNewScope) panel.resetState();
        currentModel = next;
        currentScope = next.scope;
        brandTitle.textContent = next.brand.toUpperCase();
        canvas.setModel(next, isNewScope);
        tree.render(next);
      } catch (err) {
        currentModel = null;
        currentScope = null;
        canvas.clear();
        tree.render(null);
        panel.resetState();
        panel.render(null, new Set());
        statusRight.textContent = 'Invalid snapshot';
        showError(`Invalid snapshot: ${err.message}`);
        reportSelection([]);
      }
    },
    fit: (animate = true) => canvas.fitWholePicture(animate),
    clearSelection: () => canvas.clearSelection(),
    /** Selects one node by id and moves the camera to it, no closer than it takes to see it among its surroundings. False if there is no such node. */
    select(id) {
      if (!currentModel?.nodes.has(id)) return false;
      // What is inside a compact container is drawn from 225% on.
      const { parentId } = currentModel.nodes.get(id);
      canvas.focusAndSelect(id, currentModel.nodes.get(parentId)?._lod2Container ? 2.25 : 1.5);
      return true;
    },
    destroy() {
      window.removeEventListener('keydown', onKeyDown);
      canvas.destroy();
      tree.destroy();
      panel.destroy();
      rootEl.remove();
    },
  };
}
