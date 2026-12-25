/**
 * 120fps infinite vector SVG semantic-zoom canvas:
 * - Zero backdrop-filter / drop-shadow; static dot background; overflow: clip
 * - Cached viewport rect (0 getBoundingClientRect() in wheel / pointermove)
 * - rAF camera coalescing, .interacting dashFlow pause, memoized LOD & frustum culling
 * - Click-to-toggle IN/OUT flow isolation, Shift/Cmd-click & Shift-drag marquee multi-select
 */

import { createPortPlan, createRoutingContext, routeEdge, placeEdgeLabel } from './routing.mjs';
import { STREAM_COLORS, belongsTo, edgeMatchesSelection, failedInside, fmtRate, isBroken } from './model.mjs';
import { resizeEdge } from './panel.mjs';
import { fitCardTexts } from './cardtext.mjs';

const SVG_NS = 'http://www.w3.org/2000/svg';
const clamp = (v, lo, hi) => Math.max(lo, Math.min(hi, v));
const smoothstep = (e0, e1, x) => {
  const t = clamp((x - e0) / (e1 - e0), 0, 1);
  return t * t * (3 - 2 * t);
};
const sEl = (tag, attrs = {}, text) => {
  const n = document.createElementNS(SVG_NS, tag);
  for (const [k, v] of Object.entries(attrs)) n.setAttribute(k, String(v));
  if (text !== undefined) n.textContent = text;
  return n;
};
const statusDotColor = (s) => ({
  healthy: 'var(--mint)', running: 'var(--mint)', attention: 'var(--amber)', paused: 'var(--amber)',
  error: 'var(--exc-red)', degraded: 'var(--exc-red)', faulted: 'var(--exc-red)', idle: 'var(--cyan)',
}[s] || 'var(--muted)');
const needsAttention = (s) => s === 'attention' || s === 'paused';
// Stopped is a hollow ring so it differs from unknown by shape, not only colour.
const statusDotPaint = (s) => (s === 'stopped'
  ? { fill: 'none', stroke: 'var(--muted)', 'stroke-width': 1.4 }
  : { fill: statusDotColor(s) });

export function createCanvas(rootEl, instId, callbacks) {
  const viewport = document.createElement('main');
  viewport.className = 'obs-viewport';
  viewport.setAttribute('aria-label', 'Semantic zoom Cogent.Coglet canvas');

  const marqueeEl = document.createElement('div');
  marqueeEl.className = 'obs-marquee';

  const svg = sEl('svg', { class: 'obs-canvas' });
  const defs = sEl('defs');
  const markers = [
    ['cyan', '#67c6e8'], ['mint', '#82dfb0'], ['amber', '#efb15c'],
    ['patch', '#7c3aed'], ['exception', '#ef3b46'],
  ];
  for (const [k, fill] of markers) {
    const m = sEl('marker', {
      id: `obs-${instId}-arrow-${k}`, viewBox: '0 0 10 10', refX: 8, refY: 5,
      markerWidth: 5.5, markerHeight: 5.5, orient: 'auto-start-reverse',
    });
    m.append(sEl('path', { d: 'M 1 1.8 L 8.5 5 L 1 8.2 z', fill }));
    defs.append(m);
  }
  const worldRoot = sEl('g');
  svg.append(defs, worldRoot);
  viewport.append(svg);

  // Floating HUD (breadcrumbs + selection pill) and Minimap
  const hudTop = document.createElement('div');
  hudTop.className = 'obs-hud-top';
  const crumbsEl = document.createElement('nav');
  crumbsEl.className = 'obs-breadcrumbs';
  crumbsEl.setAttribute('aria-label', 'Cogent.Coglet hierarchy address');
  const selPill = document.createElement('div');
  selPill.className = 'obs-sel-pill';
  selPill.hidden = true;
  const selPillText = document.createElement('span');
  const selClearBtn = document.createElement('button');
  selClearBtn.type = 'button';
  selClearBtn.textContent = 'Clear';
  selClearBtn.addEventListener('click', () => clearSelection());
  selPill.append(selPillText, selClearBtn);
  const resetBtn = Object.assign(document.createElement('button'), { type: 'button', className: 'obs-reset-layout btn-outline', textContent: 'Reset Layout', hidden: true });
  resetBtn.addEventListener('click', () => resetLayout());
  hudTop.append(crumbsEl, selPill, resetBtn);

  const minimapCard = document.createElement('div');
  minimapCard.className = 'obs-minimap';
  const minimapSvg = sEl('svg', { preserveAspectRatio: 'xMidYMid meet' });
  minimapCard.append(minimapSvg, resizeEdge(rootEl, {
    name: '--minimap', label: 'Size of the small map', initial: 184, min: 120, axis: 'x', grows: 1,
    max: () => Math.min(640, (rootEl.clientWidth || 1280) - 24, ((rootEl.clientHeight || 820) - 180) * 1.77),
  }));

  rootEl.append(hudTop, marqueeEl, viewport, minimapCard);

  let model = null;
  let cam = { x: 0, y: 0, z: 0.35 };
  let shown = true, undrawn = null; // while hidden, nothing is drawn: `undrawn` says what to catch up on
  let showsWhole = true; // until the person moves the camera
  let cameraAsShown = null; // the camera before the map, just shown, moved to the selection
  let vp = { left: 0, top: 0, width: 1200, height: 800 };
  let activeStreams = new Set(['data', 'policy', 'patches']);
  let showLoadBars = true;
  let selectedIds = new Set();
  let rafId = 0, animRafId = 0, interactTimer = 0;
  let lastT1 = -1, lastT2 = -1, lastZoomPct = -1, lastFlowTier = -1, lastBreadcrumbId = '';
  let sceneKey = null, crumbsKey = ''; // what the map and the breadcrumbs on the page were drawn from
  let minimapRect = null;
  let routingContext = null;
  let portPlan = new Map(), scenePositions = new Map(), defaultPositions = new Map();
  const offsets = new Map();
  let nodeRaf = 0, pendingMove = null, drag = null;
  let mapPointer = null; // the pointer that holds the small map
  let pinchZ = null; // the zoom at the start of a running pinch gesture
  let restoring = false, parked = null; // a rebuild puts the focus back; `parked`: the card that kept it while the window had none

  function rerouteWires(changed = null) {
    const occupied = [];
    for (const item of refs.wireItems) {
      const route = !changed || changed.has(item.edge.id) ? routeEdge(model, item.edge, portPlan.get(item.edge.id), routingContext) : item.route;
      if (route !== item.route) {
        item.base.setAttribute('d', route.d); item.flow.setAttribute('d', route.d);
        item.route = route;
      }
      const box = placeEdgeLabel(model, item.edge, route.points, occupied, routingContext);
      if (box) {
        item.label.setAttribute('transform', `translate(${box.x.toFixed(1)} ${box.y.toFixed(1)})`);
        item.label.firstChild.setAttribute('width', box.w);
      }
    }
  }

  function moveNode(id, dx, dy) {
    const moved = new Set();
    for (const n of model.nodes.values()) {
      if (!belongsTo(model, n.id, id)) continue;
      moved.add(n.id);
      n.x += dx; n.y += dy;
      const old = offsets.get(n.id) || { x: 0, y: 0 };
      offsets.set(n.id, { x: old.x + dx, y: old.y + dy });
    }
    for (const nid of moved) {
      const g = refs.nodeGroups.get(nid);
      const n = model.nodes.get(nid);
      const parent = model.nodes.get(n.parentId), parentStart = scenePositions.get(n.parentId);
      const px = parent ? parent.x - parentStart.x : 0, py = parent ? parent.y - parentStart.y : 0;
      g.setAttribute('transform', `translate(${(n.x - px).toFixed(1)} ${(n.y - py).toFixed(1)})`);
      const mini = refs.minimapNodes.get(nid);
      if (mini) { mini.setAttribute('x', n.x); mini.setAttribute('y', n.y); }
    }
    routingContext.refresh(moved);
    const nextPorts = createPortPlan(model), changed = new Set(), movedNodes = [...moved].map(id => model.nodes.get(id));
    for (const item of refs.wireItems) {
      const e = item.edge;
      if (moved.has(e.source) || moved.has(e.target) || nextPorts.get(e.id).some((p, i) => { const old = portPlan.get(e.id)[i]; return p.side !== old.side || p.slot !== old.slot || p.count !== old.count; })) {
        changed.add(e.id); continue;
      }
      // Non-incident routes only need rebuilding if a moved obstacle intersects their corridor.
      if (item.route && item.route.points.some((p, i, pts) => i && movedNodes.some(n => {
        const a = pts[i - 1];
        return Math.max(a.x, p.x) >= n.x && Math.min(a.x, p.x) <= n.x + n.w && Math.max(a.y, p.y) >= n.y && Math.min(a.y, p.y) <= n.y + n.h;
      }))) changed.add(e.id);
    }
    portPlan = nextPorts;
    rerouteWires(changed);
    // Culling bounds include detached descendants, not just the unchanged parent card.
    for (const entry of [...refs.lod1Bounds, ...refs.lod2Bounds]) {
      const nodes = entry.nodes;
      const x = Math.min(...nodes.map(n => n.x)), y = Math.min(...nodes.map(n => n.y));
      entry.box = { x, y, w: Math.max(...nodes.map(n => n.x + n.w)) - x, h: Math.max(...nodes.map(n => n.y + n.h)) - y };
    }
    applyCamera();
    resetBtn.hidden = false;
  }

  function flushNodeMove() {
    if (!pendingMove) return;
    const { id, dx, dy } = pendingMove; pendingMove = null;
    moveNode(id, dx, dy);
  }

  function resetLayout() {
    cancelDrag();
    offsets.clear();
    for (const [id, pos] of defaultPositions) Object.assign(model.nodes.get(id), pos);
    buildScene(model);
    sceneKey = drawnKey(model); // on a hidden map this draws an update ahead of time
    resetBtn.hidden = true;
    applyCamera(); syncSelection();
  }

  const refs = {
    nodeGroups: new Map(),
    minimapNodes: new Map(),
    wireItems: [],
    lod0Summaries: [],
    lod1Interiors: [],
    lod1Compact: [],
    lod2Interiors: [],
    loadBars: [],
    lod1Bounds: [],
    lod2Bounds: [],
  };

  function refreshViewportRect() {
    if (drag) return;
    const r = viewport.getBoundingClientRect();
    vp = { left: r.left, top: r.top, width: Math.max(1, r.width), height: Math.max(1, r.height) };
  }

  function markInteracting() {
    showsWhole = false;
    rootEl.classList.add('interacting');
    if (interactTimer) clearTimeout(interactTimer);
    interactTimer = setTimeout(() => { rootEl.classList.remove('interacting'); interactTimer = 0; }, 130);
  }

  function scheduleCameraFrame() {
    if (rafId) return;
    rafId = requestAnimationFrame(() => { rafId = 0; applyCamera(); });
  }

  /** How much of what is inside groups shows. An overview shows it at every zoom: a big picture is not empty boxes. */
  const insides = (z) => (callbacks.overview ? 1 : smoothstep(0.42, 0.62, z));

  function applyCamera() {
    if (!model) return;
    worldRoot.setAttribute('transform', `translate(${cam.x.toFixed(2)} ${cam.y.toFixed(2)}) scale(${cam.z.toFixed(4)})`);
    const t1 = +insides(cam.z).toFixed(3);
    const t2 = +smoothstep(1.65, 2.25, cam.z).toFixed(3);

    if (t1 !== lastT1) {
      const op0 = +(1 - t1).toFixed(3), hide0 = op0 <= 0.01;
      for (const g of refs.lod0Summaries) {
        g.style.display = hide0 ? 'none' : '';
        if (!hide0) g.setAttribute('opacity', op0);
      }
      const pe1 = t1 > 0.45 ? 'auto' : 'none';
      for (const g of refs.lod1Interiors) { g.setAttribute('opacity', t1); g.style.pointerEvents = pe1; }
      lastT1 = t1;
    }

    // Frustum-cull offscreen LOD1 group/coglet interiors
    const wx0 = -cam.x / cam.z - 80, wy0 = -cam.y / cam.z - 80;
    const wx1 = (vp.width - cam.x) / cam.z + 80, wy1 = (vp.height - cam.y) / cam.z + 80;
    for (const { box, el } of refs.lod1Bounds) {
      const vis = t1 > 0.01 && box.x + box.w >= wx0 && box.x <= wx1 && box.y + box.h >= wy0 && box.y <= wy1;
      const disp = vis ? '' : 'none';
      if (el.style.display !== disp) el.style.display = disp;
    }

    if (t2 !== lastT2) {
      const op1 = +(1 - t2).toFixed(3), hide1 = op1 <= 0.01;
      for (const g of refs.lod1Compact) {
        g.style.display = hide1 ? 'none' : '';
        if (!hide1) g.setAttribute('opacity', op1);
      }
      const pe2 = t2 > 0.5 ? 'auto' : 'none';
      for (const g of refs.lod2Interiors) { g.setAttribute('opacity', t2); g.style.pointerEvents = pe2; }
      lastT2 = t2;
    }
    for (const { box, el } of refs.lod2Bounds) {
      const vis = t2 > 0.01 && box.x + box.w >= wx0 && box.x <= wx1 && box.y + box.h >= wy0 && box.y <= wy1;
      const disp = vis ? '' : 'none';
      if (el.style.display !== disp) el.style.display = disp;
    }

    const pct = Math.round(cam.z * 100);
    if (pct !== lastZoomPct) { lastZoomPct = pct; callbacks.onZoomChange(pct); }

    const flowTier = cam.z < 0.52 ? 0 : cam.z < 1.8 ? 1 : 2;
    if (flowTier !== lastFlowTier) { lastFlowTier = flowTier; applyFlowFilter(); }

    updateBreadcrumbs();
    if (minimapRect) {
      minimapRect.setAttribute('x', (-cam.x / cam.z).toFixed(1));
      minimapRect.setAttribute('y', (-cam.y / cam.z).toFixed(1));
      minimapRect.setAttribute('width', (vp.width / cam.z).toFixed(1));
      minimapRect.setAttribute('height', (vp.height / cam.z).toFixed(1));
    }
  }

  function updateBreadcrumbs(force = false) {
    if (!model) return;
    let targetId = selectedIds.size === 1 ? [...selectedIds][0] : model.rootId;
    if (selectedIds.size !== 1) {
      const cx = (vp.width / 2 - cam.x) / cam.z, cy = (vp.height / 2 - cam.y) / cam.z;
      let bestDepth = -1;
      for (const n of model.nodes.values()) {
        if (cx >= n.x && cx <= n.x + n.w && cy >= n.y && cy <= n.y + n.h && n.depth >= bestDepth) {
          bestDepth = n.depth; targetId = n.id;
        }
      }
    }
    if (!force && targetId === lastBreadcrumbId) return;
    lastBreadcrumbId = targetId;
    const chain = [];
    let cur = targetId;
    while (cur && model.nodes.has(cur)) { chain.unshift(model.nodes.get(cur)); cur = model.parentMap.get(cur); }
    // The same trail keeps its buttons, and with them hover and keyboard focus.
    const key = JSON.stringify(chain.map(n => [n.id, n.segment]));
    if (key === crumbsKey) return;
    crumbsKey = key;
    crumbsEl.replaceChildren();
    chain.forEach((n, idx) => {
      if (idx > 0) {
        const sep = document.createElement('span');
        sep.className = 'dot-sep'; sep.textContent = '.';
        crumbsEl.append(sep);
      }
      const b = document.createElement('button');
      b.type = 'button';
      if (idx === chain.length - 1) b.className = 'current';
      b.textContent = n.segment;
      b.addEventListener('click', () => { selectedIds = new Set([n.id]); zoomToNode(n.id); syncSelection(); });
      crumbsEl.append(b);
    });
  }

  function applyFlowFilter() {
    if (!model) return 0;
    const hasSel = selectedIds.size > 0, isMulti = selectedIds.size >= 2;
    const curTier = cam.z < 0.52 ? 0 : cam.z < 1.8 ? 1 : 2;
    const peerIds = new Set();
    let visible = 0;

    for (const item of refs.wireItems) {
      const { edge, base, flow, label, baseOpacity, strokeWidth } = item;
      if (!activeStreams.has(edge.stream)) {
        base.classList.add('wire-hidden');
        label.classList.add('wire-hidden');
        flow.classList.remove('flow-on');
        continue;
      }
      if (!hasSel) {
        base.classList.remove('wire-hidden');
        label.classList.remove('wire-hidden');
        base.setAttribute('opacity', String(baseOpacity));
        base.setAttribute('stroke-width', String(strokeWidth));
        const anim = edge.active && (edge.tier === curTier || (curTier === 1 && edge.tier === 0));
        flow.classList.toggle('flow-on', anim);
        if (anim) flow.setAttribute('opacity', '0.85');
        visible++;
        continue;
      }
      if (edgeMatchesSelection(model, edge, selectedIds, cam.z)) {
        visible++;
        peerIds.add(edge.source); peerIds.add(edge.target);
        base.classList.remove('wire-hidden');
        label.classList.remove('wire-hidden');
        base.setAttribute('opacity', '0.96');
        base.setAttribute('stroke-width', (strokeWidth * 1.25).toFixed(2));
        const anim = edge.tier <= curTier + 1;
        flow.classList.toggle('flow-on', anim);
        if (anim) flow.setAttribute('opacity', '0.95');
      } else {
        base.classList.add('wire-hidden');
        label.classList.add('wire-hidden');
        flow.classList.remove('flow-on');
      }
    }

    for (const [nid, g] of refs.nodeGroups) {
      const sel = selectedIds.has(nid);
      g.classList.toggle('is-selected', sel && !isMulti);
      g.classList.toggle('is-multi-selected', sel && isMulti);
      g.classList.toggle('is-flow-peer', hasSel && !sel && peerIds.has(nid));
    }
    selPill.hidden = !hasSel;
    if (hasSel) {
      selPillText.textContent = isMulti
        ? `${selectedIds.size} selected · ${visible} flow wire${visible === 1 ? '' : 's'} between`
        : `1 selected · ${visible} in/out wire${visible === 1 ? '' : 's'}`;
    }
    return visible;
  }

  function syncSelection() {
    const visible = shown ? applyFlowFilter()
      : !model ? 0 : model.edges.filter(e => edgeMatchesSelection(model, e, selectedIds)).length;
    if (shown) updateBreadcrumbs(true);
    callbacks.onSelectionChange(selectedIds, visible);
  }

  function clearSelection() { selectedIds.clear(); syncSelection(); }
  function selectSingle(id) {
    if (selectedIds.size === 1 && selectedIds.has(id)) selectedIds.clear();
    else selectedIds = new Set([id]);
    syncSelection();
  }
  function toggleMulti(id) {
    if (selectedIds.has(id)) selectedIds.delete(id);
    else selectedIds.add(id);
    syncSelection();
  }

  const panelWidth = () => Math.min(parseFloat(rootEl.style?.getPropertyValue?.('--side')) || 420, Math.max(420, vp.width - 320));

  /** Pans, at the same zoom, only as far as it takes to show a card that is outside the view or under the details. */
  function revealNode(id) {
    const n = model.nodes.get(id);
    // How far along one axis. A card too long for the view shows its start; `lead` keeps it clear of the breadcrumbs.
    const shift = (start, size, room, lead) => (size > room ? lead - start
      : start < 0 ? Math.min(lead, room - size) - start
        : start + size > room ? Math.max(0, room - size - 12) - start : 0);
    const dx = shift(cam.x + n.x * cam.z, n.w * cam.z, selectedIds.size ? Math.max(200, vp.width - panelWidth()) : vp.width, 12);
    const dy = shift(cam.y + n.y * cam.z, n.h * cam.z, vp.height, 48);
    if (!dx && !dy) return;
    if (animRafId) { cancelAnimationFrame(animRafId); animRafId = 0; }
    markInteracting();
    cam.x += dx; cam.y += dy;
    applyCamera();
  }

  /** Brings the one selected card into view when the map is shown; other selections leave the camera alone. */
  function revealSelected() {
    const [id] = selectedIds;
    const n = model.nodes.get(id); // a paused table can select a card the map does not have yet
    if (selectedIds.size !== 1 || !n) return;
    // Cards in a compact container are drawn from 225% on; cards deeper in a top container only when zoomed in
    // enough to take the pointer.
    const compact = !!model.nodes.get(n.parentId)?._lod2Container;
    let top = n;
    while (top.depth > 1 && model.nodes.has(top.parentId)) top = model.nodes.get(top.parentId);
    const folded = compact ? cam.z < 2.25
      : top !== n && top.kind !== 'external' && top.kind !== 'substrate' && insides(cam.z) <= 0.45;
    if (folded) {
      showsWhole = false;
      // The zoom that select() goes to, but never one that leaves the card undrawn.
      fitBox(n.x, n.y, n.w, n.h, 48, false, true, compact ? 2.25 : 1.5);
      const z = compact ? 2.25 : 0.62;
      if (cam.z < z) { cam = { x: 12 - n.x * z, y: 48 - n.y * z, z }; applyCamera(); }
      return;
    }
    // A card that fills all the room beside the details is in view as it is.
    const x = cam.x + n.x * cam.z, y = cam.y + n.y * cam.z;
    if (x <= 12 && y <= 48 && x + n.w * cam.z >= vp.width - panelWidth() && y + n.h * cam.z >= vp.height) return;
    revealNode(id);
  }

  function fitBox(x, y, w, h, pad = 36, animate = false, reservePanel = false, maxZ = 4.5) {
    if (animRafId) { cancelAnimationFrame(animRafId); animRafId = 0; }
    const side = reservePanel ? panelWidth() : 0;
    const availW = Math.max(200, vp.width - side - pad * 2);
    const availH = Math.max(160, vp.height - pad * 2);
    const z = clamp(Math.min(availW / Math.max(1, w), availH / Math.max(1, h)), 0.14, maxZ);
    const target = {
      x: (vp.width - side - w * z) / 2 - x * z,
      y: (vp.height - h * z) / 2 - y * z,
      z,
    };
    const reduceMotion = typeof matchMedia === 'function' && matchMedia('(prefers-reduced-motion: reduce)').matches;
    if (!animate || reduceMotion) { cam = target; applyCamera(); return; }
    const start = { ...cam }, t0 = performance.now(), dur = 260;
    const step = (now) => {
      const u = clamp((now - t0) / dur, 0, 1), e = 1 - (1 - u) ** 3;
      cam = { x: start.x + (target.x - start.x) * e, y: start.y + (target.y - start.y) * e, z: start.z + (target.z - start.z) * e };
      applyCamera();
      if (u < 1) animRafId = requestAnimationFrame(step);
      else animRafId = 0;
    };
    animRafId = requestAnimationFrame(step);
  }

  function fitWholePicture(animate = false) {
    if (model) { fitBox(0, 0, model.worldW, model.worldH, 32, animate, false); showsWhole = true; }
  }

  function zoomToNode(id, maxZ) {
    if (cameraAsShown) { cam = cameraAsShown; cameraAsShown = null; }
    const n = model?.nodes.get(id);
    if (n) { showsWhole = false; fitBox(n.x, n.y, n.w, n.h, 48, true, selectedIds.size > 0, maxZ); }
  }

  /**
   * Everything the map is drawn from, as one string: cards with their places before any drag, wires and card
   * badges. Stats and telemetry are not on the map. Null if it cannot be told, so that the map is drawn.
   */
  function drawnKey(m) {
    try {
      return JSON.stringify([m.rootId, m.externals, m.substrates, m.worldW, m.worldH,
        [...m.nodes.values()].map(n => [n.id, n.parentId, n.kind, n.depth, n.label, n.segment, n.address, n.status,
          n.subtitle, n.load, n.x, n.y, n.w, n.h, !!n._lod2Container, callbacks.cardBadges?.(n)]),
        m.edges.map(e => [e.id, e.source, e.target, e.stream, e.label, e.active, e.tier])],
      (k, v) => (typeof v === 'number' && !Number.isFinite(v) ? `${v}` : v)); // not the same as null on a badge
    } catch { return null; }
  }

  /** Takes over an update that looks like the scene on the page: the elements stay, what they stand for is new. */
  function holdModel(nextModel) {
    model = nextModel;
    routingContext = createRoutingContext(model);
    const edges = new Map(model.edges.map(e => [e.id, e]));
    for (const item of refs.wireItems) item.edge = edges.get(item.edge.id);
    for (const entry of [...refs.lod1Bounds, ...refs.lod2Bounds]) {
      entry.nodes = entry.nodes.map(n => model.nodes.get(n.id));
      if (entry.box.id) entry.box = model.nodes.get(entry.box.id); // a box without id was measured after a drag
    }
  }

  function buildScene(nextModel) {
    model = nextModel;
    scenePositions = new Map([...model.nodes].map(([id, n]) => [id, { x: n.x, y: n.y }]));
    portPlan = createPortPlan(model);
    routingContext = createRoutingContext(model);
    const held = parked;
    worldRoot.replaceChildren();
    parked = held; // a browser may blur the card it removes; that says nothing about the window
    refs.nodeGroups.clear();
    refs.wireItems = [];
    refs.lod0Summaries = []; refs.lod1Interiors = []; refs.lod1Compact = [];
    refs.lod2Interiors = []; refs.loadBars = []; refs.lod1Bounds = []; refs.lod2Bounds = [];
    lastT1 = -1; lastT2 = -1; lastFlowTier = -1; lastBreadcrumbId = ''; crumbsKey = '';

    const nodesLayer = sEl('g');
    const wiresLayer = sEl('g');
    const labelsLayer = sEl('g');
    worldRoot.append(nodesLayer, wiresLayer, labelsLayer);

    const failed = failedInside(model), failedText = id => `${failed.get(id)} failed inside`;
    const bindBox = (g, n) => {
      g.classList.add('node-box', 'obs-selectable');
      g.dataset.nodeId = n.id;
      g.setAttribute('tabindex', '0');
      g.setAttribute('role', 'button');
      g.setAttribute('aria-label', `${n.label || n.id}, status ${n.status || 'unknown'}${failed.has(n.id) ? `, ${failedText(n.id)}` : ''}`);
      refs.nodeGroups.set(n.id, g);
      // Only the keyboard brings a card into view: not a press, a rebuild, or the window getting the focus back.
      g.addEventListener('blur', () => { parked = svg.getRootNode?.().activeElement === g ? n.id : null; });
      g.addEventListener('focus', e => {
        if (restoring) return;
        const back = parked === n.id || e.relatedTarget?.closest?.('dialog'); // a closing Find hands the focus back
        parked = null;
        if (!back && g.matches?.(':focus-visible')) revealNode(n.id);
      });
      g.addEventListener('keydown', e => {
        if (e.target !== g || (e.key !== 'Enter' && e.key !== ' ')) return;
        e.preventDefault();
        if (e.shiftKey || e.metaKey || e.ctrlKey) toggleMulti(n.id);
        else selectSingle(n.id);
      });
      g.addEventListener('click', e => {
        e.stopPropagation();
        if (e.shiftKey || e.metaKey || e.ctrlKey) toggleMulti(n.id);
        else selectSingle(n.id);
      });
      g.addEventListener('dblclick', e => {
        e.stopPropagation();
        selectedIds = new Set([n.id]);
        syncSelection();
        zoomToNode(n.id);
      });
    };

    const texts = [];
    function drawNode(id, parentSvg) {
      const n = model.nodes.get(id);
      const kids = model.childrenMap.get(id) || [];
      const g = sEl('g', { transform: `translate(${n.x.toFixed(1)} ${n.y.toFixed(1)})` });
      bindBox(g, n);

      const isRoot = n.depth === 0;
      const fill = isRoot ? 'var(--plate-root)' : n.kind === 'group' ? 'var(--plate-group)'
        : n.kind === 'external' || n.kind === 'substrate' ? 'var(--plate-ext)'
        : n.depth >= 4 ? 'var(--plate-sub)' : 'var(--plate-cog)';
      // A failure inside outranks the card's own amber border; its dot keeps its own status.
      const amber = needsAttention(n.status) && !failed.has(n.id);
      const stroke = amber ? 'var(--card-stroke-attn)' : isBroken(n.status) || failed.has(n.id) ? 'var(--card-stroke-err)' : 'var(--card-stroke)';
      const frame = sEl('rect', {
        class: 'frame', width: n.w, height: n.h, rx: isRoot ? 10 : n.depth >= 4 ? 4 : 7,
        fill, stroke, 'stroke-width': isRoot ? 1.4 : 1.1,
        ...(amber ? { 'stroke-dasharray': '6 4' } : {}),
      });
      g.append(frame);
      /** One line of card text, at most `max` units wide. */
      const line = (parent, attrs, value, max, full = value) => {
        const el = sEl('text', attrs, value.replace(/[\t\n\r ]+/g, ' ').trim());
        parent.append(el);
        const item = { el, frame, max, full };
        texts.push(item);
        return item;
      };

      // Header: status dot + full name + non-overlapping dotted address
      g.append(sEl('circle', { cx: n.depth >= 4 ? 9 : 12, cy: 17, r: n.depth >= 4 ? 2.4 : 3.4, ...statusDotPaint(n.status) }));
      const titleX = n.depth >= 4 ? 17 : 22;
      const title = line(g, { x: titleX, y: 20.5, 'font-size': isRoot ? 15 : n.depth === 1 ? 14 : n.depth >= 4 ? 9.2 : 12.5, 'font-weight': 600 }, n.label, n.w - titleX - (n.depth >= 4 ? 6 : 10));
      // A cut address keeps its end, which tells the cards apart.
      if (n.w >= 340) {
        title.beside = line(g, { x: n.w - 10, y: 19, 'text-anchor': 'end', 'font-size': 9.5, fill: 'var(--muted)', class: 'mono' }, n.address, 0);
        title.beside.tail = true;
      } else if (n.depth < 4 && n.w >= 170) {
        const segs = n.address.split('.');
        const shortAddr = segs.length > 2 ? segs.slice(-2).join('.') : n.address;
        line(g, { x: 12, y: 34, 'font-size': 9, fill: 'var(--muted)', class: 'mono' }, shortAddr, n.w - 24, n.address).tail = true;
      }

      if (n.depth === 1 && kids.length > 0 && n.kind !== 'external' && n.kind !== 'substrate') {
        // Depth-1 Coglet container: LOD0 compact summary cross-fading into LOD1 children
        const lod0 = sEl('g');
        const subNames = kids.slice(0, 6).map(k => model.nodes.get(k)?.label).filter(Boolean).join(' · ');
        line(lod0, { x: 14, y: 42, 'font-size': 11, fill: 'var(--ink-soft)', class: 'mono' }, n.subtitle || subNames, n.w - 28);
        if (n.load) {
          const barW = Math.max(80, n.w - 28);
          const tokPct = clamp((n.load.tokensPerMin || 0) / n.load.maxTokens, 0, 1);
          const lb = sEl('g');
          lb.append(
            sEl('text', { x: 14, y: n.h - 24, 'font-size': 11, fill: 'var(--ink)', class: 'mono' }, `${fmtRate(n.load.tokensPerMin, 'tok/m')}  ·  ${fmtRate(n.load.runsPerMin, 'runs/m')}`),
            sEl('rect', { x: 14, y: n.h - 15, width: barW, height: 5, rx: 2.5, fill: 'var(--bar-track)' }),
            sEl('rect', { x: 14, y: n.h - 15, width: (barW * tokPct).toFixed(1), height: 5, rx: 2.5, fill: 'var(--amber)' }),
          );
          refs.loadBars.push(lb);
          lod0.append(lb);
        }
        refs.lod0Summaries.push(lod0);
        const lod1 = sEl('g', { transform: `translate(${(-n.x).toFixed(1)} ${(-n.y).toFixed(1)})` });
        for (const k of kids) drawNode(k, lod1);
        refs.lod1Interiors.push(lod1);
        refs.lod1Bounds.push({ id: n.id, nodes: [...model.nodes.values()].filter(v => belongsTo(model, v.id, n.id)), box: n, el: lod1 });
        g.append(lod0, lod1);
      } else if (n._lod2Container && kids.length > 0) {
        // Coglet with internal leaf subparts: LOD1 compact face cross-fading into LOD2 grid
        const compact = sEl('g');
        if (n.load) {
          compact.append(sEl('text', { x: 12, y: 56, 'font-size': 10.5, fill: 'var(--ink-soft)', class: 'mono' }, `${fmtRate(n.load.tokensPerMin, 'tok/m')} · ${fmtRate(n.load.runsPerMin, 'runs/m')}`));
          const lb = sEl('g');
          const bw = Math.max(60, n.w - 24);
          lb.append(
            sEl('rect', { x: 12, y: n.h - 15, width: bw, height: 4, rx: 2, fill: 'var(--bar-track)' }),
            sEl('rect', { x: 12, y: n.h - 15, width: (bw * clamp((n.load.runsPerMin || 0) / n.load.maxRuns, 0, 1)).toFixed(1), height: 4, rx: 2, fill: 'var(--cyan)' }),
          );
          refs.loadBars.push(lb);
          compact.append(lb);
        } else if (n.subtitle) {
          line(compact, { x: 12, y: 56, 'font-size': 10, fill: 'var(--muted)', class: 'mono' }, n.subtitle, n.w - 24);
        }
        refs.lod1Compact.push(compact);
        const lod2 = sEl('g', { transform: `translate(${(-n.x).toFixed(1)} ${(-n.y).toFixed(1)})` });
        for (const k of kids) drawNode(k, lod2);
        refs.lod2Interiors.push(lod2);
        refs.lod2Bounds.push({ id: n.id, nodes: [...model.nodes.values()].filter(v => belongsTo(model, v.id, n.id)), box: n, el: lod2 });
        g.append(compact, lod2);
      } else {
        if (n.subtitle && !kids.length) {
          // A small sub-card has room for a second line only just under its title.
          const small = n.h < 60;
          line(g, { x: 12, y: small ? n.h - 3 : 54, 'font-size': small ? 8 : 10.2, fill: 'var(--ink-soft)', class: 'mono' }, n.subtitle, n.w - (small ? 18 : 24));
        }
        if (n.load && !kids.length && n.h >= 66) {
          const lb = sEl('g');
          lb.append(sEl('text', { x: 12, y: n.h - 14, 'font-size': 10, fill: 'var(--ink-soft)', class: 'mono' }, `${fmtRate(n.load.tokensPerMin, 'tok/m')} · ${fmtRate(n.load.runsPerMin, 'runs/m')}`));
          refs.loadBars.push(lb);
          g.append(lb);
        }
        const childWrap = sEl('g', { transform: `translate(${(-n.x).toFixed(1)} ${(-n.y).toFixed(1)})` });
        for (const k of kids) drawNode(k, childWrap);
        if (kids.length) g.append(childWrap);
      }
      const badges = callbacks.renderCardBadges?.(n);
      if (badges?.childElementCount) {
        const foreign = sEl('foreignObject', { x: 8, y: 37, width: Math.max(1, n.w - 16), height: 16, class: 'card-badges' });
        foreign.append(badges);
        // Match the compact card's LOD visibility when its internals expand.
        if (n._lod2Container) refs.lod1Compact.push(foreign);
        else if (n.depth === 1 && kids.length) refs.lod0Summaries.push(foreign);
        g.append(foreign);
      }
      parentSvg.append(g);
    }

    drawNode(model.rootId, nodesLayer);
    for (const id of model.externals) drawNode(id, nodesLayer);
    for (const id of model.substrates) drawNode(id, nodesLayer);
    fitCardTexts(texts); // now that the cards are in the document and can be measured
    for (const id of failed.keys()) {
      const frame = refs.nodeGroups.get(id).firstChild; // its tooltip may hold cut texts already
      let tip = frame.firstChild;
      if (!tip) frame.append(tip = sEl('title'));
      tip.textContent = [tip.textContent, failedText(id)].filter(Boolean).join('\n');
    }

    // Draw typed wires
    for (const edge of model.edges) {
      const d = ''; // Filled by the single routing/label pass below.
      const sc = STREAM_COLORS[edge.stream] || STREAM_COLORS.data;
      const sw = edge.tier === 0 ? 1.8 : 1.3;
      const baseOp = edge.stream === 'exceptions' ? 0.85 : edge.stream === 'patches' ? 0.78 : 0.45;
      const base = sEl('path', {
        class: 'wire-base', d, stroke: sc.stroke, 'stroke-width': sw, opacity: baseOp,
        'marker-end': `url(#obs-${instId}-arrow-${sc.marker})`,
        ...(edge.stream === 'exceptions' ? { 'stroke-dasharray': '6 4' } : {}),
      });
      const flow = sEl('path', {
        class: 'wire-flow', d, stroke: sc.pulse, 'stroke-width': sw + 0.7, 'stroke-dasharray': '6 42',
      });
      const label = sEl('g', { class: 'wire-label', 'data-edge-id': edge.id });
      const labelColor = sc.labelInk || sc.stroke;
      if (edge.label) label.append(
        sEl('rect', { width: 36, height: 18, rx: 3, fill: 'var(--wire-label-bg)', stroke: labelColor, 'stroke-width': 0.6 }),
        sEl('text', { x: 6, y: 12.5, 'font-size': 10, 'font-family': 'monospace', fill: labelColor }, edge.label),
      );
      base.dataset.edgeId = edge.id;
      wiresLayer.append(base, flow); labelsLayer.append(label);
      refs.wireItems.push({ edge, base, flow, label, baseOpacity: baseOp, strokeWidth: sw });
    }

    rerouteWires();

    // Build minimap
    minimapSvg.setAttribute('viewBox', `0 0 ${model.worldW} ${model.worldH}`);
    minimapSvg.replaceChildren();
    refs.minimapNodes.clear();
    for (const n of model.nodes.values()) {
      if (n.depth > 1) continue;
      // A failure's border is in screen pixels, so it stays visible however large the tree.
      const broken = n.depth === 1 && (isBroken(n.status) || failed.has(n.id));
      const mini = sEl('rect', {
        x: n.x, y: n.y, width: n.w, height: n.h, rx: 14,
        fill: n.depth === 0 ? 'var(--plate-root)' : 'var(--minimap-node)',
        ...(broken ? { stroke: 'var(--card-stroke-err)', 'stroke-width': 3, 'vector-effect': 'non-scaling-stroke' }
          : { stroke: 'var(--minimap-stroke)', 'stroke-width': 8 }),
      });
      refs.minimapNodes.set(n.id, mini); minimapSvg.append(mini);
    }
    minimapRect = sEl('rect', { fill: 'var(--minimap-node-sel)', stroke: 'var(--mint)', 'stroke-width': 12 });
    minimapSvg.append(minimapRect);
    setLoadLens(showLoadBars);
  }

  function setLoadLens(show) {
    showLoadBars = show;
    for (const lb of refs.loadBars) lb.style.display = show ? '' : 'none';
  }

  // Pointer pan, cursor-anchored wheel and pinch zoom, and Shift-drag marquee (0 getBoundingClientRect calls!)
  // Pointer capture is deferred until a 4px drag so clicks/dblclicks/Shift-clicks reach node cards.
  let suppressClick = false;
  /** Zooms to `z`, within the limits, keeping the point under the pointer in place. */
  function zoomAtPointer(e, z) {
    markInteracting();
    const mx = e.clientX - vp.left, my = e.clientY - vp.top;
    const nextZ = clamp(z, 0.14, 5.5);
    const ratio = nextZ / cam.z;
    cam.x = mx - (mx - cam.x) * ratio;
    cam.y = my - (my - cam.y) * ratio;
    cam.z = nextZ;
    scheduleCameraFrame();
  }
  // Camera moves of the keyboard. Each returns false if there is no map to move.
  function keyMove(move) {
    if (!model) return false;
    if (animRafId) { cancelAnimationFrame(animRafId); animRafId = 0; }
    move();
    return true;
  }
  const zoomBy = factor => keyMove(() => zoomAtPointer({ clientX: vp.left + vp.width / 2, clientY: vp.top + vp.height / 2 }, cam.z * factor));
  const panBy = (dx, dy) => keyMove(() => { markInteracting(); cam.x += dx; cam.y += dy; scheduleCameraFrame(); });
  const onWheel = (e) => {
    if (!model) return;
    e.preventDefault();
    if (pinchZ !== null) return; // the gesture already zooms
    zoomAtPointer(e, cam.z * Math.exp(-clamp(e.deltaY, -120, 120) * 0.0022));
  };
  // WebKit on macOS reports a trackpad pinch as gesture events, not as ctrl+wheel.
  // `scale` counts from the start of the gesture.
  const onGesture = (e) => {
    if (!model) return;
    e.preventDefault();
    if (e.type === 'gesturestart') {
      cancelDrag(); // a pan would undo the zoom
      if (animRafId) { cancelAnimationFrame(animRafId); animRafId = 0; }
      pinchZ = cam.z;
    } else if (e.type === 'gestureend') pinchZ = null;
    else if (pinchZ !== null && e.scale > 0) zoomAtPointer(e, pinchZ * e.scale);
  };
  function cancelDrag() {
    if (nodeRaf) { cancelAnimationFrame(nodeRaf); nodeRaf = 0; }
    pendingMove = null;
    pinchZ = null;
    if (drag?.captured && viewport.hasPointerCapture?.(drag.pointerId)) viewport.releasePointerCapture(drag.pointerId);
    drag = null;
    viewport.classList.remove('panning', 'marqueeing');
    marqueeEl.style.display = 'none';
  }
  const onPointerDown = (e) => {
    pinchZ = null; // should a gestureend ever be lost, a press gives the wheel back
    if (e.button !== 0 || !model || drag) return;
    if (animRafId) { cancelAnimationFrame(animRafId); animRafId = 0; }
    const nodeId = e.target.closest?.('.node-box')?.dataset.nodeId;
    drag = {
      mode: e.shiftKey ? 'marquee' : nodeId ? 'node' : 'pan',
      nodeId, appliedX: 0, appliedY: 0,
      pointerId: e.pointerId,
      x0: e.clientX, y0: e.clientY, cx: cam.x, cy: cam.y,
      moved: false, captured: false,
    };
  };
  const onPointerMove = (e) => {
    if (!drag || e.pointerId !== drag.pointerId) return;
    const dx = e.clientX - drag.x0, dy = e.clientY - drag.y0;
    if (!drag.moved) {
      // Released outside before it became a drag, so no pointerup came: no update ends it now.
      if (e.buttons === 0) { cancelDrag(); return; }
      if (Math.hypot(dx, dy) < 4) return;
      drag.moved = true;
      drag.captured = true;
      viewport.setPointerCapture?.(drag.pointerId);
      viewport.classList.add(drag.mode === 'marquee' ? 'marqueeing' : 'panning');
    }
    if (drag.mode === 'node') {
      markInteracting();
      const x = dx / cam.z, y = dy / cam.z;
      pendingMove = { id: drag.nodeId, dx: x - drag.appliedX, dy: y - drag.appliedY };
      if (!nodeRaf) nodeRaf = requestAnimationFrame(() => {
        nodeRaf = 0;
        if (pendingMove && drag) { drag.appliedX += pendingMove.dx; drag.appliedY += pendingMove.dy; }
        flushNodeMove();
      });
    } else if (drag.mode === 'pan') {
      markInteracting();
      cam.x = drag.cx + dx; cam.y = drag.cy + dy;
      scheduleCameraFrame();
    } else {
      const lx = Math.min(drag.x0, e.clientX) - vp.left, ty = Math.min(drag.y0, e.clientY) - vp.top;
      const w = Math.abs(dx), h = Math.abs(dy);
      marqueeEl.style.display = 'block';
      marqueeEl.style.left = `${lx}px`; marqueeEl.style.top = `${ty + 46}px`;
      marqueeEl.style.width = `${w}px`; marqueeEl.style.height = `${h}px`;
    }
  };
  const onPointerUp = (e) => {
    if (!drag || e.pointerId !== drag.pointerId) return;
    if (nodeRaf) { cancelAnimationFrame(nodeRaf); nodeRaf = 0; }
    flushNodeMove();
    const prev = drag; drag = null;
    if (prev.captured) viewport.releasePointerCapture?.(prev.pointerId);
    viewport.classList.remove('panning', 'marqueeing');
    marqueeEl.style.display = 'none';
    if (prev.moved) {
      suppressClick = true;
      setTimeout(() => { suppressClick = false; }, 0);
    }
    if (e.type !== 'pointercancel' && prev.mode === 'marquee' && prev.moved) {
      marqueeEl.style.display = 'none';
      const x0 = (Math.min(prev.x0, e.clientX) - vp.left - cam.x) / cam.z;
      const y0 = (Math.min(prev.y0, e.clientY) - vp.top - cam.y) / cam.z;
      const x1 = (Math.max(prev.x0, e.clientX) - vp.left - cam.x) / cam.z;
      const y1 = (Math.max(prev.y0, e.clientY) - vp.top - cam.y) / cam.z;
      const t1 = insides(cam.z), t2 = smoothstep(1.65, 2.25, cam.z);
      const hits = [];
      for (const n of model.nodes.values()) {
        if (n.depth === 0) continue;
        if (n.depth >= 4 && t2 <= 0.05) continue;
        if (n.depth >= 2 && n.kind !== 'external' && n.kind !== 'substrate' && t1 <= 0.05) continue;
        if (n.x <= x1 && n.x + n.w >= x0 && n.y <= y1 && n.y + n.h >= y0) hits.push(n.id);
      }
      const picked = new Set(hits.filter(id => !hits.some(other => other !== id && belongsTo(model, other, id))));
      if (picked.size) { selectedIds = picked; syncSelection(); }
    } else if (!prev.moved && prev.redrawn && prev.nodeId) {
      // An update replaced the pressed card, so the browser's click reaches no card: select it here.
      if (e.type !== 'pointercancel' && e.target.closest?.('.node-box')?.dataset.nodeId === prev.nodeId) {
        if (e.shiftKey || e.metaKey || e.ctrlKey) toggleMulti(prev.nodeId);
        else selectSingle(prev.nodeId);
      }
    } else if (!prev.moved && (e.target === svg || e.target === viewport)) {
      clearSelection();
    }
    if (prev.fitOwed && showsWhole) fitWholePicture(false);
  };
  viewport.addEventListener('click', (e) => {
    if (suppressClick) { e.stopPropagation(); suppressClick = false; }
  }, true);

  // The small map draws the world `xMidYMid meet` inside the card's border: one scale for both axes,
  // with a margin on two sides where the shapes differ.
  function centerFromMap(e) {
    const r = minimapCard.getBoundingClientRect();
    const width = Math.max(1, minimapCard.clientWidth || r.width);
    const height = Math.max(1, minimapCard.clientHeight || r.height);
    const s = Math.min(width / model.worldW, height / model.worldH);
    const wx = (e.clientX - r.left - (minimapCard.clientLeft || 0) - (width - model.worldW * s) / 2) / s;
    const wy = (e.clientY - r.top - (minimapCard.clientTop || 0) - (height - model.worldH * s) / 2) / s;
    showsWhole = false;
    cam.x = vp.width / 2 - wx * cam.z;
    cam.y = vp.height / 2 - wy * cam.z;
    markInteracting();
    scheduleCameraFrame();
  }
  function endMapDrag() {
    const pointerId = mapPointer;
    mapPointer = null;
    if (pointerId !== null && minimapCard.hasPointerCapture?.(pointerId)) minimapCard.releasePointerCapture(pointerId);
  }
  minimapCard.addEventListener('pointerdown', (e) => {
    if (e.button !== 0 || !model || mapPointer !== null) return;
    e.preventDefault(); // a drag selects no text
    if (animRafId) { cancelAnimationFrame(animRafId); animRafId = 0; }
    mapPointer = e.pointerId;
    minimapCard.setPointerCapture?.(mapPointer);
    centerFromMap(e);
  });
  minimapCard.addEventListener('pointermove', (e) => {
    if (e.pointerId === mapPointer && model) centerFromMap(e);
  });
  for (const type of ['pointerup', 'pointercancel', 'lostpointercapture']) {
    minimapCard.addEventListener(type, (e) => { if (e.pointerId === mapPointer) endMapDrag(); });
  }

  viewport.addEventListener('wheel', onWheel, { passive: false });
  for (const type of ['gesturestart', 'gesturechange', 'gestureend']) viewport.addEventListener(type, onGesture, { passive: false });
  viewport.addEventListener('pointerdown', onPointerDown);
  viewport.addEventListener('pointermove', onPointerMove);
  viewport.addEventListener('pointerup', onPointerUp);
  viewport.addEventListener('pointercancel', onPointerUp);
  viewport.addEventListener('pointerenter', refreshViewportRect);
  window.addEventListener('resize', refreshViewportRect);
  window.addEventListener('scroll', refreshViewportRect, { passive: true, capture: true });
  const ro = typeof ResizeObserver === 'function' ? new ResizeObserver(() => {
    refreshViewportRect();
    if (callbacks.overview && showsWhole) fitWholePicture(false);
  }) : null;
  ro?.observe(viewport);
  refreshViewportRect();

  // Rebuilding the scene drops the focused card. Only report focus the canvas itself holds.
  function focusedNodeId() {
    const active = svg.getRootNode?.().activeElement;
    return active && worldRoot.contains(active) ? active.closest('.node-box')?.dataset.nodeId : undefined;
  }

  function drawModel(nextModel, refit, before = model) {
    const key = drawnKey(nextModel); // before the drag offsets move its nodes
    const unchanged = !refit && key !== null && key === sceneKey;
    const keepFocusId = refit || unchanged ? undefined : focusedNodeId();
    // A gesture goes on over an update of the same scope, unless the card it moves is gone.
    if (refit || (drag?.mode === 'node' && !nextModel.nodes.has(drag.nodeId))) cancelDrag();
    else if (drag && !unchanged) drag.redrawn = true;
    refreshViewportRect();
    defaultPositions = new Map([...nextModel.nodes].map(([id, n]) => [id, { x: n.x, y: n.y }]));
    for (const id of offsets.keys()) if (!nextModel.nodes.has(id)) offsets.delete(id);
    for (const [id, delta] of offsets) {
      const n = nextModel.nodes.get(id); n.x += delta.x; n.y += delta.y;
    }
    resetBtn.hidden = offsets.size === 0;
    const grown = before && (before.worldW !== nextModel.worldW || before.worldH !== nextModel.worldH);
    if (unchanged) holdModel(nextModel);
    else buildScene(nextModel);
    sceneKey = key;
    const outgrown = callbacks.overview && grown && showsWhole;
    // An overview does not move under a gesture: it catches up on release.
    if (refit || (outgrown && !drag?.moved)) fitWholePicture(false);
    else {
      if (outgrown) drag.fitOwed = true;
      applyCamera();
    }
    // A press that has not moved yet pans from where the camera is now.
    if (drag && !drag.moved) { drag.cx = cam.x; drag.cy = cam.y; }
    // After the camera pass, so LOD and culling visibility are already settled.
    if (!keepFocusId) return;
    restoring = true;
    refs.nodeGroups.get(keepFocusId)?.focus({ preventScroll: true });
    restoring = false;
  }

  return {
    setModel(nextModel, isNewScope) {
      if (isNewScope) { offsets.clear(); selectedIds.clear(); }
      else for (const id of [...selectedIds]) if (!nextModel.nodes.has(id)) selectedIds.delete(id);
      if (shown) drawModel(nextModel, isNewScope);
      else {
        undrawn = { refit: isNewScope || !!undrawn?.refit, before: undrawn ? undrawn.before : model };
        model = nextModel;
      }
      syncSelection();
    },
    /** A hidden canvas keeps the selection and draws nothing. */
    setShown(on) {
      if (on === shown) return;
      cancelDrag(); endMapDrag();
      shown = on;
      if (!on || !model) return;
      if (undrawn) drawModel(model, undrawn.refit, undrawn.before);
      undrawn = null;
      syncSelection();
      refreshViewportRect();
      // A zoom asked for right after showing the map (Zoom Inside) glides from where the camera was.
      const before = { ...cam };
      revealSelected();
      cameraAsShown = before;
      queueMicrotask(() => { cameraAsShown = null; });
    },
    toggleStream(stream) {
      if (activeStreams.has(stream)) activeStreams.delete(stream);
      else activeStreams.add(stream);
      applyFlowFilter();
      return activeStreams.has(stream);
    },
    getActiveStreams: () => new Set(activeStreams),
    setLoadLens,
    fitWholePicture,
    zoomBy,
    panBy,
    zoomToNode,
    selectSingle,
    selectOnly(id) { selectedIds = new Set([id]); syncSelection(); },
    toggleMulti,
    clearSelection,
    focusAndSelect(id, maxZ) { selectedIds = new Set([id]); syncSelection(); zoomToNode(id, maxZ); },
    getCamera: () => ({ ...cam }),
    resetLayout,
    clear() {
      cancelDrag(); endMapDrag(); offsets.clear(); resetBtn.hidden = true;
      if (animRafId) { cancelAnimationFrame(animRafId); animRafId = 0; }
      model = null; undrawn = null; sceneKey = null; crumbsKey = '';
      selectedIds.clear();
      worldRoot.replaceChildren();
      minimapSvg.replaceChildren();
      crumbsEl.replaceChildren();
      selPill.hidden = true;
      refs.nodeGroups.clear();
      refs.wireItems = [];
      minimapRect = null;
    },
    destroy() {
      cancelDrag(); endMapDrag();
      if (rafId) cancelAnimationFrame(rafId);
      if (animRafId) cancelAnimationFrame(animRafId);
      if (interactTimer) clearTimeout(interactTimer);
      ro?.disconnect();
      window.removeEventListener('resize', refreshViewportRect);
      window.removeEventListener('scroll', refreshViewportRect, true);
      hudTop.remove(); marqueeEl.remove(); viewport.remove(); minimapCard.remove();
    },
  };
}