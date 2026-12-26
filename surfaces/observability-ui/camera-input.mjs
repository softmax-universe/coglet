/**
 * How the person moves the map: pointer pan, card drag and Shift-drag marquee, wheel and pinch zoom,
 * keyboard moves and the small map. The canvas owns the camera and draws it; this reads it through `canvas`.
 */

const clamp = (v, lo, hi) => Math.max(lo, Math.min(hi, v));

export function createCameraInput(canvas) {
  const {
    viewport, svg, marqueeEl, minimapCard, model, camera, viewRect,
    markInteracting, scheduleCameraFrame, stopAnimation, moveNode, zoomFloor,
    selectSingle, toggleMulti, clearSelection, pickBox, centered, released,
  } = canvas;
  let nodeRaf = 0, pendingMove = null, drag = null;
  let mapPointer = null; // the pointer that holds the small map
  let pinchZ = null; // the zoom at the start of a running pinch gesture

  function flushNodeMove() {
    if (!pendingMove) return;
    const { id, dx, dy } = pendingMove; pendingMove = null;
    moveNode(id, dx, dy);
  }

  // Pointer pan, cursor-anchored wheel and pinch zoom, and Shift-drag marquee (0 getBoundingClientRect calls!)
  // Pointer capture is deferred until a 4px drag so clicks/dblclicks/Shift-clicks reach node cards.
  let suppressClick = false;
  /** Zooms to `z`, within the limits, keeping the point under the pointer in place. */
  function zoomAtPointer(e, z) {
    markInteracting();
    const vp = viewRect();
    const mx = e.clientX - vp.left, my = e.clientY - vp.top;
    const nextZ = clamp(z, zoomFloor(), 5.5);
    const cam = camera();
    const ratio = nextZ / cam.z;
    cam.x = mx - (mx - cam.x) * ratio;
    cam.y = my - (my - cam.y) * ratio;
    cam.z = nextZ;
    scheduleCameraFrame();
  }
  // Camera moves of the keyboard. Each returns false if there is no map to move.
  function keyMove(move) {
    if (!model()) return false;
    stopAnimation();
    move();
    return true;
  }
  const zoomBy = factor => keyMove(() => {
    const vp = viewRect();
    zoomAtPointer({ clientX: vp.left + vp.width / 2, clientY: vp.top + vp.height / 2 }, camera().z * factor);
  });
  const panBy = (dx, dy) => keyMove(() => { markInteracting(); const cam = camera(); cam.x += dx; cam.y += dy; scheduleCameraFrame(); });
  const onWheel = (e) => {
    if (!model()) return;
    e.preventDefault();
    if (pinchZ !== null) return; // the gesture already zooms
    zoomAtPointer(e, camera().z * Math.exp(-clamp(e.deltaY, -120, 120) * 0.0022));
  };
  // WebKit on macOS reports a trackpad pinch as gesture events, not as ctrl+wheel.
  // `scale` counts from the start of the gesture.
  const onGesture = (e) => {
    if (!model()) return;
    e.preventDefault();
    if (e.type === 'gesturestart') {
      cancelDrag(); // a pan would undo the zoom
      stopAnimation();
      pinchZ = camera().z;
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
    if (e.button !== 0 || !model() || drag) return;
    stopAnimation();
    const nodeId = e.target.closest?.('.node-box')?.dataset.nodeId;
    drag = {
      mode: e.shiftKey ? 'marquee' : nodeId ? 'node' : 'pan',
      nodeId, appliedX: 0, appliedY: 0,
      pointerId: e.pointerId,
      x0: e.clientX, y0: e.clientY, cx: camera().x, cy: camera().y,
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
      const x = dx / camera().z, y = dy / camera().z;
      pendingMove = { id: drag.nodeId, dx: x - drag.appliedX, dy: y - drag.appliedY };
      if (!nodeRaf) nodeRaf = requestAnimationFrame(() => {
        nodeRaf = 0;
        if (pendingMove && drag) { drag.appliedX += pendingMove.dx; drag.appliedY += pendingMove.dy; }
        flushNodeMove();
      });
    } else if (drag.mode === 'pan') {
      markInteracting();
      const cam = camera();
      cam.x = drag.cx + dx; cam.y = drag.cy + dy;
      scheduleCameraFrame();
    } else {
      const vp = viewRect();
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
      const vp = viewRect(), cam = camera();
      const x0 = (Math.min(prev.x0, e.clientX) - vp.left - cam.x) / cam.z;
      const y0 = (Math.min(prev.y0, e.clientY) - vp.top - cam.y) / cam.z;
      const x1 = (Math.max(prev.x0, e.clientX) - vp.left - cam.x) / cam.z;
      const y1 = (Math.max(prev.y0, e.clientY) - vp.top - cam.y) / cam.z;
      pickBox({ x0, y0, x1, y1 });
    } else if (!prev.moved && prev.redrawn && prev.nodeId) {
      // An update replaced the pressed card, so the browser's click reaches no card: select it here.
      if (e.type !== 'pointercancel' && e.target.closest?.('.node-box')?.dataset.nodeId === prev.nodeId) {
        if (e.shiftKey || e.metaKey || e.ctrlKey) toggleMulti(prev.nodeId);
        else selectSingle(prev.nodeId);
      }
    } else if (!prev.moved && (e.target === svg || e.target === viewport)) {
      clearSelection();
    }
    released(prev.fitOwed);
  };
  viewport.addEventListener('click', (e) => {
    if (suppressClick) { e.stopPropagation(); suppressClick = false; }
  }, true);

  // The small map draws the world `xMidYMid meet` inside the card's border: one scale for both axes,
  // with a margin on two sides where the shapes differ.
  function centerFromMap(e) {
    const { worldW, worldH } = model();
    const r = minimapCard.getBoundingClientRect();
    const width = Math.max(1, minimapCard.clientWidth || r.width);
    const height = Math.max(1, minimapCard.clientHeight || r.height);
    const s = Math.min(width / worldW, height / worldH);
    const wx = (e.clientX - r.left - (minimapCard.clientLeft || 0) - (width - worldW * s) / 2) / s;
    const wy = (e.clientY - r.top - (minimapCard.clientTop || 0) - (height - worldH * s) / 2) / s;
    centered();
    const vp = viewRect(), cam = camera();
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
    if (e.button !== 0 || !model() || mapPointer !== null) return;
    e.preventDefault(); // a drag selects no text
    stopAnimation();
    mapPointer = e.pointerId;
    minimapCard.setPointerCapture?.(mapPointer);
    centerFromMap(e);
  });
  minimapCard.addEventListener('pointermove', (e) => {
    if (e.pointerId === mapPointer && model()) centerFromMap(e);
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

  return { zoomBy, panBy, cancelDrag, endMapDrag, drag: () => drag };
}
