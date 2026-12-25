// The resize edge of the console: the panel, the log list and the minimap use it.

const el = (tag, attrs) => {
  const n = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (k === 'class') n.className = v;
    else n.setAttribute(k, String(v));
  }
  return n;
};

/**
 * An edge that is dragged to resize something: also with the arrow keys, and a double click takes the first
 * size back. The size is the CSS variable `name` on the root, in px, so that it outlasts a panel drawn again.
 * @param {object} o `name`, `label`, `initial`, `min`, `max` (a function), `axis` ('x' or 'y') and
 *   `grows` (1 if it gets larger to the right or down, -1 if to the left or up); `size` tells the size on
 *   the page where that can be less, as with a list of few lines
 */
export function resizeEdge(rootEl, { name, label, initial, min, max, axis, grows, size = null }) {
  const key = `coglet-console${name}`;
  const edge = el('div', { class: `obs-edge obs-edge-${axis}`, role: 'separator', tabindex: '0', 'aria-label': label,
    'aria-orientation': axis === 'x' ? 'vertical' : 'horizontal', title: `${label}: drag, or double-click for the first size` });
  const most = () => Math.max(min, Math.round(max()));
  const wanted = () => parseFloat(rootEl.style.getPropertyValue?.(name)) || initial;
  const now = () => Math.min(most(), wanted());
  const shown = () => size?.() || now();
  const tell = (px = shown()) => { edge.setAttribute('aria-valuemin', String(min)); edge.setAttribute('aria-valuemax', String(most())); edge.setAttribute('aria-valuenow', String(px)); };
  const set = (px) => { rootEl.style.setProperty?.(name, `${Math.round(Math.max(min, Math.min(most(), px)))}px`); tell(); };
  const keep = () => { try { localStorage.setItem(key, String(wanted())); } catch { /* the page may keep nothing */ } };
  const reset = () => {
    rootEl.style.removeProperty?.(name); tell();
    try { localStorage.removeItem(key); } catch { /* nothing was kept */ }
  };
  if (!rootEl.style.getPropertyValue?.(name)) {
    let kept = NaN;
    try { kept = parseFloat(localStorage.getItem(key)); } catch { /* the page may keep nothing */ }
    // A small window shows less of it; the size itself is for the next large one.
    if (kept >= min) rootEl.style.setProperty?.(name, `${kept}px`);
  }
  edge.addEventListener('pointerdown', (e) => {
    if (e.button !== 0) return;
    e.preventDefault(); e.stopPropagation();
    edge.focus({ preventScroll: true });
    const at = ev => (axis === 'x' ? ev.clientX : ev.clientY), from = at(e), start = shown();
    let moved = false;
    // On the window, because an update may draw the panel again meanwhile.
    const move = (ev) => {
      if (ev.pointerId !== e.pointerId) return;
      if (ev.buttons === 0 || !rootEl.isConnected) { end(ev); return; }
      if (!moved && Math.abs(at(ev) - from) < 3) return;
      moved = true;
      set(start + (at(ev) - from) * grows);
    };
    const end = (ev) => {
      if (ev.pointerId !== e.pointerId) return;
      window.removeEventListener('pointermove', move);
      window.removeEventListener('pointerup', end);
      window.removeEventListener('pointercancel', end);
      rootEl.classList.remove('resizing-x', 'resizing-y');
      if (moved && rootEl.isConnected) keep();
    };
    window.addEventListener('pointermove', move);
    window.addEventListener('pointerup', end);
    window.addEventListener('pointercancel', end);
    rootEl.classList.add(`resizing-${axis}`);
  });
  edge.addEventListener('dblclick', (e) => { e.stopPropagation(); reset(); });
  edge.addEventListener('focus', () => tell());
  edge.addEventListener('keydown', (e) => {
    const step = { x: { ArrowLeft: -20, ArrowRight: 20 }, y: { ArrowUp: -20, ArrowDown: 20 } }[axis][e.key];
    if (step) set(shown() + step * grows);
    else if (e.key === 'Home') set(min);
    else if (e.key === 'End') set(most());
    else if (e.key === 'Enter') { reset(); e.preventDefault(); return; }
    else return;
    e.preventDefault(); e.stopPropagation(); keep();
  });
  tell(now()); // it is on no page yet
  return edge;
}
