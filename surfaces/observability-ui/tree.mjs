/**
 * Flush-left, full-width hierarchy navigator. Data is always rendered as text.
 *
 * Keyboard (WAI-ARIA tree pattern, roving tabindex):
 *   ArrowDown / ArrowUp  move to the next / previous visible row
 *   ArrowRight           expand a collapsed branch, or move to its first child
 *   ArrowLeft            collapse an expanded branch, or move to its parent
 *   Home / End           first / last visible row
 *   Enter / Space        select (native button click)
 */
export function createTree(rootEl, onSelect, { subtitles = false } = {}) {
  const pane = document.createElement('section');
  pane.className = 'obs-tree';
  pane.setAttribute('aria-label', 'Tree View');
  pane.hidden = true;
  rootEl.append(pane);

  // Guarded so headless/stub DOMs without querySelectorAll still render (no keyboard nav there).
  const rows = () => (typeof pane.querySelectorAll === 'function' ? [...pane.querySelectorAll('.obs-tree-row')] : []);
  const branchOf = (row) => row.parentElement ?? row.parentNode ?? null;
  const childrenOf = (row) => {
    const branch = branchOf(row);
    if (!branch || !branch.children) return null;
    return [...branch.children].find(c => c.classList && c.classList.contains('obs-tree-children')) || null;
  };
  const isExpandable = (row) => !!childrenOf(row);
  const isExpanded = (row) => row.getAttribute('aria-expanded') === 'true';
  const isVisible = (row) => {
    for (let el = branchOf(row)?.parentElement; el && el !== pane; el = el.parentElement) {
      if (el.classList?.contains('obs-tree-children') && el.hidden) return false;
    }
    return true;
  };
  const visibleRows = () => rows().filter(isVisible);

  function setExpanded(row, expanded) {
    const kids = childrenOf(row);
    if (!kids) return;
    kids.hidden = !expanded;
    row.setAttribute('aria-expanded', String(expanded));
  }

  function focusRow(row) {
    if (!row) return;
    for (const r of rows()) r.tabIndex = r === row ? 0 : -1;
    row.focus();
  }

  function parentRow(row) {
    const container = branchOf(row).parentElement;
    if (!container || container === pane) return null;
    return container.parentElement.querySelector(':scope > .obs-tree-row');
  }

  pane.addEventListener('keydown', (e) => {
    const row = e.target instanceof Element ? e.target.closest('.obs-tree-row') : null;
    if (!row || e.altKey || e.ctrlKey || e.metaKey) return;
    const list = visibleRows();
    const i = list.indexOf(row);
    let handled = true;
    switch (e.key) {
      case 'ArrowDown': focusRow(list[Math.min(list.length - 1, i + 1)]); break;
      case 'ArrowUp': focusRow(list[Math.max(0, i - 1)]); break;
      case 'Home': focusRow(list[0]); break;
      case 'End': focusRow(list[list.length - 1]); break;
      case 'ArrowRight':
        if (isExpandable(row) && !isExpanded(row)) setExpanded(row, true);
        else if (isExpandable(row)) focusRow(childrenOf(row).querySelector('.obs-tree-row'));
        break;
      case 'ArrowLeft':
        if (isExpandable(row) && isExpanded(row)) setExpanded(row, false);
        else focusRow(parentRow(row));
        break;
      default: handled = false;
    }
    if (handled) { e.preventDefault(); e.stopPropagation(); }
  });

  return {
    element: pane,
    render(model) {
      // Preserve which node had focus / which branches were collapsed across same-scope updates.
      const active = document.activeElement;
      const hadFocus = active && typeof pane.contains === 'function' && pane.contains(active) && active.dataset
        ? active.dataset.nodeId : null;
      const collapsed = new Set(rows().filter(r => isExpandable(r) && !isExpanded(r)).map(r => r.dataset.nodeId));
      pane.replaceChildren();
      if (!model) return;
      pane.setAttribute('role', 'tree');
      function branch(id, parent, level) {
        const n = model.nodes.get(id), kids = model.childrenMap.get(id) || [];
        const row = document.createElement('div');
        row.className = 'obs-tree-branch';
        row.setAttribute('role', 'none');
        const button = document.createElement('button');
        button.type = 'button'; button.className = 'obs-tree-row';
        button.setAttribute('role', 'treeitem');
        button.setAttribute('aria-level', String(level));
        button.tabIndex = -1;
        button.dataset.nodeId = id;
        const status = n.status || 'unknown';
        // A subtitle often begins with the status: say it once.
        button.textContent = (!subtitles ? [n.label, n.kind, status]
          : [n.label, n.subtitle.startsWith(status) ? '' : status, n.subtitle]).filter(Boolean).join(' · ');
        button.title = n.address;
        button.addEventListener('click', e => onSelect(id, e.shiftKey || e.metaKey || e.ctrlKey));
        row.append(button);
        if (kids.length) {
          const children = document.createElement('div');
          children.className = 'obs-tree-children';
          children.setAttribute('role', 'group');
          for (const k of kids) branch(k, children, level + 1);
          row.append(children);
          button.setAttribute('aria-expanded', 'true');
        }
        parent.append(row);
      }
      for (const id of [model.rootId, ...model.externals, ...model.substrates]) branch(id, pane, 1);
      for (const r of rows()) if (collapsed.has(r.dataset.nodeId)) setExpanded(r, false);
      const all = rows();
      const target = (hadFocus && all.find(r => r.dataset.nodeId === hadFocus && isVisible(r))) || all[0];
      if (target) target.tabIndex = 0;
      if (hadFocus && target && target.dataset.nodeId === hadFocus) target.focus();
    },
    destroy() { pane.remove(); },
  };
}
